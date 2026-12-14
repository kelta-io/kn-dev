/**
 * P9.03 — what a non-root binding reaches, and the collection's tree settings (spec:
 * kn-dev/specs/p9/03-data-plane-enforcement.md → Collections, The surface: R13, R17, R34, R36).
 * Kelta Next suite, black-box.
 * Environment: support/org-tree.ts and support/sign-in.ts (OIDC_ISSUER, OIDC_CLIENT_ID and
 * OIDC_REDIRECT_URI required).
 */
import { test, expect } from '@playwright/test';

import { admin, call, checkHeadroom, expectError, expectStatus, isRecord, resourceOf } from '../support/org-tree';
import { buildWorld, recordAt, tearDown, type World } from '../support/reach';
import { issuer, oidcClient, SIGN_IN_WAIT } from '../support/sign-in';
import { forSlice, sliceBuilt } from '../support/slices';

test.describe('P9.03 surface', forSlice('p9/03'), () => {
  test.skip(issuer === null || oidcClient === null, SIGN_IN_WAIT);

  let world: World | undefined;

  test.beforeAll(async ({ playwright, request }) => {
    test.setTimeout(240_000);
    await checkHeadroom(request);
    world = await buildWorld(playwright, request, 'sf');
  });

  test.afterAll(async ({ request }) => {
    await tearDown(request, world);
  });

  function w(): World {
    return world as World;
  }

  test('root collections are refused off the root', async ({ request }) => {
    // R36: system collections are treeScope root in this slice. Spec p9/07 R10, R16 open the
    // directory and the subtree to a node admin (the person at A holds System Administrator there)
    const nodeAdmin = ['/api/users', '/api/org-nodes', `/api/org-nodes/${w().tree.a}`];
    const refused = sliceBuilt('p9/07') ? ['/api/profiles'] : [...nodeAdmin, '/api/profiles'];
    for (const path of refused) {
      expectError(await call(request, w().atA, 'GET', path), 403, 'ORG_NODE_NOT_ENFORCED');
    }
    if (sliceBuilt('p9/07')) {
      for (const path of nodeAdmin) {
        expectStatus(await call(request, w().atA, 'GET', path), 200);
      }
    }
    // R35: core's own refusal answers a route that matches R34's shape `GET /api/*/*` but is not a
    // record route
    // until spec p9/05 R23 makes the definitions `self` (p9/05 C7)
    if (!sliceBuilt('p9/05')) {
      expectError(await call(request, w().atA, 'GET', `/api/collection-definitions/${w().nodeCol.name}`), 403, 'ORG_NODE_NOT_ENFORCED');
    }
    // the root binding is unchanged (R37)
    expectStatus(await call(request, admin, 'GET', '/api/users?page[size]=1'), 200);
  });

  test('_aggregate is refused off the root', async ({ request }) => {
    // R34, R36: an underscore subresource stays closed until slice 05; spec p9/05 C7 opens
    // `_aggregate` (its cases are read-surfaces.spec.ts), and `/api/{collection}/_search` is no route
    const subs = sliceBuilt('p9/05') ? ['_search'] : ['_aggregate', '_search'];
    for (const sub of subs) {
      const result = await call(request, w().atA, 'GET', `/api/${w().nodeCol.name}/${sub}`);
      expectError(result, 403, 'ORG_NODE_NOT_ENFORCED');
    }
  });

  test('a collection\'s tree settings default to node and down', async ({ request }) => {
    // R13, R14: the defaults, and root is not a user collection's
    const row = resourceOf(await call(request, admin, 'GET', `/api/collections/${w().nodeCol.id}`));
    expect(row.attributes.treeScope).toBe('node');
    expect(row.attributes.treeReads).toBe('down');
    const root = await call(request, admin, 'PATCH', `/api/collections/${w().nodeCol.id}`, {
      data: { type: 'collections', id: w().nodeCol.id, attributes: { treeScope: 'root' } },
    });
    expectError(root, 400, 'enum', '/data/attributes/treeScope');
    const reads = await call(request, admin, 'PATCH', `/api/collections/${w().sharedCol.id}`, {
      data: { type: 'collections', id: w().sharedCol.id, attributes: { treeReads: 'down-and-up' } },
    });
    expectError(reads, 400, 'notApplicable', '/data/attributes/treeReads');
  });

  test('treeScope node to tenant is refused while records sit off the root', async ({ request }) => {
    // R17 (§5 Q3 as recommended): refused with the count; allowed once the records are at the root
    const id = await recordAt(request, w().upCol, 'off-root', w().tree.a1);
    const toTenant = () =>
      call(request, admin, 'PATCH', `/api/collections/${w().upCol.id}`, {
        data: { type: 'collections', id: w().upCol.id, attributes: { treeScope: 'tenant', treeReads: null } },
      });
    const refused = await toTenant();
    const error = expectError(refused, 409, 'TREE_SCOPE_IN_USE');
    expect(isRecord(error.meta) ? error.meta.records : undefined).toBe(1);
    expectStatus(await call(request, admin, 'DELETE', `/api/${w().upCol.name}/${id}`), 204);
    expectStatus(await toTenant(), 200);
  });
});
