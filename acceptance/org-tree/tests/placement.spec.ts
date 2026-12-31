/**
 * P9.03 — placing, moving and referencing records (spec:
 * kn-dev/specs/p9/03-data-plane-enforcement.md → Writing: R24–R26, R28, R30, R31). Kelta Next
 * suite, black-box: the person of support/reach.ts writes at A and at A1.
 * Environment: support/org-tree.ts and support/sign-in.ts (OIDC_ISSUER, OIDC_CLIENT_ID and
 * OIDC_REDIRECT_URI required).
 */
import { test, expect } from '@playwright/test';

import { admin, call, checkHeadroom, createNode, deleteNode, expectError, expectStatus, isRecord, resourceOf, RUN, type Client } from '../support/org-tree';
import { buildWorld, nodeOf, patchRecord, postRecord, recordAt, tearDown, toNode, toRecord, type World } from '../support/reach';
import { issuer, oidcClient, SIGN_IN_WAIT } from '../support/sign-in';
import { forSlice } from '../support/slices';
import { wire } from '../../support/wire';

test.describe('P9.03 placement', forSlice('p9/03'), () => {
  test.skip(issuer === null || oidcClient === null, SIGN_IN_WAIT);

  let world: World | undefined;

  test.beforeAll(async ({ playwright, request }) => {
    test.setTimeout(240_000);
    await checkHeadroom(request);
    world = await buildWorld(playwright, request, 'pl');
  });

  test.afterAll(async ({ request }) => {
    await tearDown(request, world);
  });

  function w(): World {
    return world as World;
  }

  test('a create is stamped with the active node', async ({ request }) => {
    // R24: no orgNode → the bound node
    const created = await postRecord(request, w().atA, w().nodeCol, `stamped ${RUN}`);
    expectStatus(created, 201);
    expect(nodeOf(resourceOf(created))).toBe(w().tree.a);
  });

  test('a create below the active node', async ({ request }) => {
    // R24: A places a record at A1, inside its reach
    const created = await postRecord(request, w().atA, w().nodeCol, `below ${RUN}`, toNode(w().tree.a1));
    expectStatus(created, 201);
    expect(nodeOf(resourceOf(created))).toBe(w().tree.a1);
  });

  test('a create outside reach is refused', async ({ request }) => {
    // R24: B (a sibling of A), the root (A's ancestor) and an id that is no node all answer the same
    for (const node of [w().tree.b, w().tree.root, wire('org', '01900000-0000-7000-8000-000000000000')]) {
      const created = await postRecord(request, w().atA, w().nodeCol, `outside ${RUN}`, toNode(node));
      expectError(created, 400, 'orgNodeNotInReach', '/data/relationships/orgNode');
    }
    // down only, even where the collection reads up (R24)
    const up = await postRecord(request, w().atA1, w().upCol, `up ${RUN}`, toNode(w().tree.a));
    expectError(up, 400, 'orgNodeNotInReach', '/data/relationships/orgNode');
  });

  test('a move within reach', async ({ request }) => {
    // R26: A moves a record from A1 to A2
    const id = await recordAt(request, w().nodeCol, `mover ${RUN}`, w().tree.a1);
    const moved = await patchRecord(request, w().atA, w().nodeCol, id, {}, toNode(w().tree.a2));
    expectStatus(moved, 200);
    expect(nodeOf(resourceOf(moved))).toBe(w().tree.a2);
  });

  test('a move out of reach is refused', async ({ request }) => {
    // R26: to B, or up to the root; the record stays where it was
    const id = await recordAt(request, w().nodeCol, `stayer ${RUN}`, w().tree.a1);
    for (const node of [w().tree.b, w().tree.root]) {
      expectError(await patchRecord(request, w().atA, w().nodeCol, id, {}, toNode(node)), 400, 'orgNodeNotInReach', '/data/relationships/orgNode');
    }
    // A1 cannot move it up to A either
    expectError(await patchRecord(request, w().atA1, w().nodeCol, id, {}, toNode(w().tree.a)), 400, 'orgNodeNotInReach');
    const read = await call(request, admin, 'GET', `/api/${w().nodeCol.name}/${id}`);
    expect(nodeOf(resourceOf(read))).toBe(w().tree.a1);
  });

  test('a sibling\'s record cannot be changed or deleted', async ({ request }) => {
    // R26: B's record answers as missing to PATCH and DELETE; it is unchanged
    const id = await recordAt(request, w().nodeCol, `b-owned ${RUN}`, w().tree.b);
    expectError(await patchRecord(request, w().atA, w().nodeCol, id, { name: 'taken' }), 404, 'NOT_FOUND');
    expectError(await call(request, w().atA, 'DELETE', `/api/${w().nodeCol.name}/${id}`), 404, 'NOT_FOUND');
    const read = await call(request, admin, 'GET', `/api/${w().nodeCol.name}/${id}`);
    expect(resourceOf(read).attributes.name).toBe(`b-owned ${RUN}`);
  });

  test('a sibling\'s record cannot be pulled into reach', async ({ request }) => {
    // R26: moving B's record to A1 needs the record in reach first: 404, and it stays at B
    const id = await recordAt(request, w().nodeCol, `b-pulled ${RUN}`, w().tree.b);
    expectError(await patchRecord(request, w().atA, w().nodeCol, id, {}, toNode(w().tree.a1)), 404, 'NOT_FOUND');
    const read = await call(request, admin, 'GET', `/api/${w().nodeCol.name}/${id}`);
    expect(nodeOf(resourceOf(read))).toBe(w().tree.b);
  });

  test('a reference to an ancestor\'s record', async ({ request }) => {
    // R28: a down record at A1 may not point at A's down record (A1 cannot read it); a down-and-up
    // record at A1 may point at A's down-and-up record (every reader of the one reads the other)
    const down = await recordAt(request, w().nodeCol, `a-down ${RUN}`, w().tree.a);
    expectError(await postRecord(request, w().atA1, w().nodeCol, `a1-to-a ${RUN}`, toRecord(w().nodeCol, down)), 400, 'reference', '/data/relationships/ref');
    const up = await recordAt(request, w().upCol, `a-up ${RUN}`, w().tree.a);
    expectStatus(await postRecord(request, w().atA1, w().upCol, `a1-to-a-up ${RUN}`, toRecord(w().upCol, up)), 201);
  });

  test('a reference outside the writer\'s reach is a missing record', async ({ request }) => {
    // R28: A1 references A2's record: the answer is the one for a record that does not exist
    const target = await recordAt(request, w().nodeCol, `a2-target ${RUN}`, w().tree.a2);
    const created = await postRecord(request, w().atA1, w().nodeCol, `a1-ref ${RUN}`, toRecord(w().nodeCol, target));
    const error = expectError(created, 400, 'reference', '/data/relationships/ref');
    // an unknown record of the same collection: another prefix is 400 INVALID_ID before the lookup
    const unknown = wire(target.slice(0, 3), '01900000-0000-7000-8000-000000000001');
    const missing = await postRecord(request, w().atA1, w().nodeCol, `a1-ref2 ${RUN}`, toRecord(w().nodeCol, unknown));
    const missingError = expectError(missing, 400, 'reference', '/data/relationships/ref');
    expect(error.detail?.replace(target, '<id>')).toBe(missingError.detail?.replace(unknown, '<id>'));
  });

  test('a reference the record\'s node cannot see is refused', async ({ request }) => {
    // R28: A sees both A1 and A2, but a record placed at A1 may not reference A2's record; at A it may
    const target = await recordAt(request, w().nodeCol, `a2-seen ${RUN}`, w().tree.a2);
    const atA1 = await postRecord(request, w().atA, w().nodeCol, `placed-a1 ${RUN}`, { ...toNode(w().tree.a1), ...toRecord(w().nodeCol, target) });
    const error = expectError(atA1, 400, 'referenceNotInReach', '/data/relationships/ref');
    expect(isRecord(error.meta) ? error.meta.field : undefined).toBe('ref');
    const atA = await postRecord(request, w().atA, w().nodeCol, `placed-a ${RUN}`, { ...toNode(w().tree.a), ...toRecord(w().nodeCol, target) });
    expectStatus(atA, 201);
    // and a move to A1 re-checks the outgoing reference
    expectError(await patchRecord(request, w().atA, w().nodeCol, resourceOf(atA).id, {}, toNode(w().tree.a1)), 400, 'referenceNotInReach');
  });

  test('unique per node', async ({ request }) => {
    // R31 (§5 Q1 as recommended): a field's unique key is per node. The validator answers a
    // duplicate it sees (400 unique), for the root and for a non-root writer; a move into a node
    // that holds the value is refused the same way
    const field = await call(request, admin, 'POST', '/api/fields', {
      data: {
        type: 'fields',
        attributes: { name: 'code', displayName: 'code', fieldType: 'STRING', uniqueConstraint: true },
        relationships: { collectionId: { data: { type: 'collections', id: w().nodeCol.id } } },
      },
    });
    expectStatus(field, 201);
    const at = async (client: Client, node: string, code: string) =>
      call(request, client, 'POST', `/api/${w().nodeCol.name}`, {
        data: { type: w().nodeCol.name, attributes: { name: `u ${code} ${node}`, code }, relationships: toNode(node) },
      });
    expectStatus(await at(admin, w().tree.a1, 'U-1'), 201);
    const other = await at(admin, w().tree.a2, 'U-1');
    expectStatus(other, 201);
    expectError(await at(admin, w().tree.a1, 'U-1'), 400, 'unique', '/data/attributes/code');
    expectError(await at(w().atA1, w().tree.a1, 'U-1'), 400, 'unique', '/data/attributes/code');
    // per node: A holds no U-1, so A writes one though A1 and A2 each hold it
    expectStatus(await at(w().atA, w().tree.a, 'U-1'), 201);
    const moved = await patchRecord(request, admin, w().nodeCol, resourceOf(other).id, {}, toNode(w().tree.a1));
    expectError(moved, 400, 'unique', '/data/attributes/code');
  });

  test('a node holding records cannot be deleted', async ({ request }) => {
    // R30: a leaf with one record answers 409 IN_USE naming the collection; empty, it deletes
    const leaf = await createNode(request, admin, `leaf pl ${RUN}`, w().tree.types[1], w().tree.a);
    const id = await recordAt(request, w().nodeCol, `on-leaf ${RUN}`, leaf);
    const refused = await deleteNode(request, admin, leaf);
    const error = expectError(refused, 409, 'IN_USE');
    const dependants = isRecord(error.meta) && Array.isArray(error.meta.dependants) ? error.meta.dependants : [];
    expect(dependants).toContainEqual({ type: w().nodeCol.name, key: id, path: '/orgNode' });
    expectStatus(await call(request, admin, 'DELETE', `/api/${w().nodeCol.name}/${id}`), 204);
    expectStatus(await deleteNode(request, admin, leaf), 204);
  });
});
