/**
 * P9.03 — reading by reach (spec: kn-dev/specs/p9/03-data-plane-enforcement.md → Reading: R16,
 * R19, R23, R27, R37). Kelta Next suite, black-box: a person holding System Administrator at A and
 * at A1 (support/reach.ts) reads what tenant A's admin (a root binding) placed at every node.
 * Environment: support/org-tree.ts and support/sign-in.ts (OIDC_ISSUER, OIDC_CLIENT_ID and
 * OIDC_REDIRECT_URI required).
 */
import { test, expect } from '@playwright/test';

import { admin, call, checkHeadroom, expectError, expectStatus, resourceOf, resourcesOf, RUN } from '../support/org-tree';
import { buildWorld, countSeen, namesSeen, nodeOf, patchRecord, postRecord, recordAt, tearDown, toRecord, type World } from '../support/reach';
import { issuer, oidcClient, SIGN_IN_WAIT } from '../support/sign-in';
import { forSlice } from '../support/slices';

test.describe('P9.03 reading by reach', forSlice('p9/03'), () => {
  test.skip(issuer === null || oidcClient === null, SIGN_IN_WAIT);

  let world: World | undefined;
  const ids: Record<string, string> = {};

  test.beforeAll(async ({ playwright, request }) => {
    test.setTimeout(240_000);
    await checkHeadroom(request);
    world = await buildWorld(playwright, request, 'rd');
    const { tree, nodeCol, upCol } = world;
    for (const [name, node] of [['at-root', tree.root], ['at-a', tree.a], ['at-a1', tree.a1], ['at-a2', tree.a2], ['at-b', tree.b]] as const) {
      ids[name] = await recordAt(request, nodeCol, name, node);
    }
    ids['up-at-a'] = await recordAt(request, upCol, 'up-at-a', tree.a);
    ids['up-at-root'] = await recordAt(request, upCol, 'up-at-root', tree.root);
    ids['up-at-b'] = await recordAt(request, upCol, 'up-at-b', tree.b);
  });

  test.afterAll(async ({ request }) => {
    await tearDown(request, world);
  });

  function w(): World {
    return world as World;
  }

  test('a node reads its subtree', async ({ request }) => {
    // R19: A sees A, A1 and A2; not B and not the root; the count agrees
    expect(await namesSeen(request, w().atA, w().nodeCol)).toEqual(['at-a', 'at-a1', 'at-a2']);
    expect(await countSeen(request, w().atA, w().nodeCol)).toBe(3);
  });

  test('a sibling subtree is invisible', async ({ request }) => {
    // R19: A1 does not see its sibling A2, nor B; a filter on B's node finds nothing
    expect(await namesSeen(request, w().atA1, w().nodeCol)).toEqual(['at-a1']);
    expect(await namesSeen(request, w().atA, w().nodeCol, `&filter[orgNode][eq]=${w().tree.b}`)).toEqual([]);
  });

  test('a descendant does not read its ancestor', async ({ request }) => {
    // R19: with treeReads down (the default), A1 does not see A's record
    const got = await call(request, w().atA1, 'GET', `/api/${w().nodeCol.name}/${ids['at-a']}`);
    expectError(got, 404, 'NOT_FOUND');
  });

  test('a get by id outside reach is 404', async ({ request }) => {
    // R19: B's and the root's records answer as missing, not 403
    for (const name of ['at-b', 'at-root']) {
      expectError(await call(request, w().atA, 'GET', `/api/${w().nodeCol.name}/${ids[name]}`), 404, 'NOT_FOUND');
    }
    expectStatus(await call(request, w().atA, 'GET', `/api/${w().nodeCol.name}/${ids['at-a1']}`), 200);
  });

  test('down-and-up reads the ancestor\'s record, read-only', async ({ request }) => {
    // R9, R27: A1 sees A's and the root's records of a down-and-up collection, not B's; it cannot
    // change or delete them
    expect(await namesSeen(request, w().atA1, w().upCol)).toEqual(['up-at-a', 'up-at-root']);
    const changed = await patchRecord(request, w().atA1, w().upCol, ids['up-at-a'], { name: 'changed' });
    expectError(changed, 403, 'ORG_NODE_READ_ONLY');
    const deleted = await call(request, w().atA1, 'DELETE', `/api/${w().upCol.name}/${ids['up-at-a']}`);
    expectError(deleted, 403, 'ORG_NODE_READ_ONLY');
    expectError(await call(request, w().atA1, 'GET', `/api/${w().upCol.name}/${ids['up-at-b']}`), 404, 'NOT_FOUND');
  });

  test('a tenant collection is read by every node and written only at the root', async ({ request }) => {
    // R10, R24, R27: shared reference data sits at the root
    const created = await postRecord(request, admin, w().sharedCol, `shared ${RUN}`);
    expectStatus(created, 201);
    const row = resourceOf(created);
    expect(nodeOf(row), 'placed at the root').toBe(w().tree.root);
    expect(await namesSeen(request, w().atA1, w().sharedCol)).toEqual([`shared ${RUN}`]);
    expectError(await postRecord(request, w().atA, w().sharedCol, 'from A'), 403, 'ORG_NODE_READ_ONLY');
    expectError(await patchRecord(request, w().atA, w().sharedCol, row.id, { name: 'x' }), 403, 'ORG_NODE_READ_ONLY');
  });

  test('an include leaves out-of-reach records out', async ({ request }) => {
    // R23: A's down-and-up record references A2's record (A sees both). A1 reads A's record, not
    // A2's: the include leaves it out and the relationship keeps its id
    const target = await recordAt(request, w().upCol, 'up-at-a2', w().tree.a2);
    const pointing = await postRecord(request, w().atA, w().upCol, 'up-a-to-a2', toRecord(w().upCol, target));
    expectStatus(pointing, 201);
    const id = resourceOf(pointing).id;
    const fromA1 = await call(request, w().atA1, 'GET', `/api/${w().upCol.name}/${id}?include=ref`);
    expectStatus(fromA1, 200);
    expect(resourceOf(fromA1).relationships?.ref?.data?.id, 'the id stays').toBe(target);
    const included = Array.isArray(fromA1.body.included) ? fromA1.body.included : [];
    expect(included, 'A2\'s record is not included for A1').toEqual([]);
    const fromA = await call(request, w().atA, 'GET', `/api/${w().upCol.name}/${id}?include=ref`);
    expectStatus(fromA, 200);
    expect(Array.isArray(fromA.body.included) ? fromA.body.included.length : 0, 'A includes it').toBe(1);
  });

  test('the root sees each record\'s orgNode', async ({ request }) => {
    // R16, R37: the relationship is served; the filter operators work
    const listed = await call(request, admin, 'GET', `/api/${w().nodeCol.name}?filter[orgNode][in]=${w().tree.a1},${w().tree.b}&page[size]=200`);
    expectStatus(listed, 200);
    const byName = Object.fromEntries(resourcesOf(listed).map((row) => [row.attributes.name, nodeOf(row)]));
    expect(byName).toEqual({ 'at-a1': w().tree.a1, 'at-b': w().tree.b });
    expectError(await call(request, admin, 'GET', `/api/${w().nodeCol.name}?sort=orgNode`), 400, 'INVALID_QUERY');
    expectError(await call(request, admin, 'GET', `/api/${w().nodeCol.name}?include=orgNode`), 400, 'INVALID_QUERY');
  });
});
