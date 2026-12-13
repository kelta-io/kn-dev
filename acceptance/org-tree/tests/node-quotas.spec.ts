/**
 * P9.11 — node quotas: caps that roll up the tree, overrides, and their refusals (spec:
 * kn-dev/specs/p9/11-node-quotas-and-metering.md → R1–R8, R11, R13, R14). Kelta Next suite,
 * black-box. p9/03's fixture (support/reach.ts): root → A (reseller) → {A1, A2} (customer), and B;
 * a person holding System Administrator at A and at A1. Each case makes its own node quota and
 * records, and deletes them.
 * Environment: support/org-tree.ts and support/sign-in.ts (OIDC_ISSUER, OIDC_CLIENT_ID and
 * OIDC_REDIRECT_URI required).
 */
import { test, expect } from '@playwright/test';

import { admin, call, checkHeadroom, cleanUp, createNode, expectError, expectStatus, moveNode, postNode, resourceOf, RUN, shapeTypes } from '../support/org-tree';
import { ADMIN_PROFILE, buildWorld, patchRecord, postRecord, tearDown, toNode, type World } from '../support/reach';
import {
  clearOverrides,
  createQuota,
  dropQuotas,
  dropRecords,
  fill,
  metaOf,
  NODE_ENTITLEMENTS,
  NODE_QUOTAS,
  patchQuota,
  postQuota,
  quotaName,
  setOverrides,
} from '../support/node-quotas';
import { issuer, oidcClient, postAssignment, profileIdOf, SIGN_IN_WAIT } from '../support/sign-in';
import { forSlice } from '../support/slices';

test.describe('P9.11 node quotas', forSlice('p9/11'), () => {
  test.skip(issuer === null || oidcClient === null, SIGN_IN_WAIT);

  let world: World | undefined;

  test.beforeAll(async ({ playwright, request }) => {
    test.setTimeout(240_000);
    await checkHeadroom(request);
    world = await buildWorld(playwright, request, 'nq');
  });

  test.afterAll(async ({ request }) => {
    await tearDown(request, world);
  });

  function w(): World {
    return world as World;
  }
  // buildTree's types: shapeTypes('nq'), so the reseller and customer names are known here.
  const shape = shapeTypes('nq');

  test('node-quotas checks its rows', async ({ request }) => {
    // R1: collection and where only for records, a valid collection, no root type, meter immutable
    const base = { meter: 'records' as const, nodeTypes: [shape.customer], entitlement: 'acc.records', default: 5 };
    expectError(await postQuota(request, { ...base, name: quotaName('v1') }), 400, 'required', '/data/attributes/collection');
    expectError(
      await postQuota(request, { ...base, name: quotaName('v2'), collection: 'users' }),
      422,
      'NODE_QUOTA_COLLECTION_INVALID',
      '/data/attributes/collection',
    );
    expectError(
      await postQuota(request, { ...base, name: quotaName('v3'), meter: 'seats', collection: w().nodeCol.name }),
      400,
      'notApplicable',
      '/data/attributes/collection',
    );
    expectError(
      await postQuota(request, { ...base, name: quotaName('v4'), collection: w().nodeCol.name, nodeTypes: ['root'] }),
      400,
      'rootTypeNotAllowed',
      '/data/attributes/nodeTypes/0',
    );
    expectError(
      await postQuota(request, { ...base, name: quotaName('v6'), meter: 'seats', where: { name: { eq: 'x' } } }),
      400,
      'notApplicable',
      '/data/attributes/where',
    );
    const id = await createQuota(request, { ...base, name: quotaName('v5'), collection: w().nodeCol.name });
    try {
      expectError(await patchQuota(request, id, { meter: 'nodes' }), 400, 'immutable', '/data/attributes/meter');
    } finally {
      await dropQuotas(request, [id]);
    }
  });

  test('a records cap at a customer refuses the create past it', async ({ request }) => {
    // R2–R5, R7: a cap of 2 at each customer; A1's third is refused with its numbers, A2 is apart;
    // a delete frees a place
    const name = quotaName('c1');
    const quota = await createQuota(request, {
      name,
      meter: 'records',
      collection: w().nodeCol.name,
      nodeTypes: [shape.customer],
      entitlement: 'acc.c1',
      default: 2,
    });
    const made: string[] = [];
    try {
      made.push(...(await fill(request, w().nodeCol, 'c1-a1', w().tree.a1, 2)));
      const third = await postRecord(request, admin, w().nodeCol, 'c1-a1 over', toNode(w().tree.a1));
      expectError(third, 409, 'QUOTA_EXCEEDED');
      expect(metaOf(third)).toMatchObject({ kind: 'node', quota: name, entitlement: 'acc.c1', orgNode: w().tree.a1, limit: 2, used: 2 });
      made.push(...(await fill(request, w().nodeCol, 'c1-a2', w().tree.a2, 2)));
      await dropRecords(request, w().nodeCol, [made[0]]);
      made.push(...(await fill(request, w().nodeCol, 'c1-a1 again', w().tree.a1, 1)));
    } finally {
      await dropRecords(request, w().nodeCol, made);
      await dropQuotas(request, [quota]);
    }
  });

  test("a reseller's cap covers its customers", async ({ request }) => {
    // R2, R5, R11: a cap of 3 at the reseller A counts A1's and A2's records together
    const quota = await createQuota(request, {
      name: quotaName('r1'),
      meter: 'records',
      collection: w().nodeCol.name,
      nodeTypes: [shape.reseller],
      entitlement: 'acc.r1',
      default: 3,
    });
    const made: string[] = [];
    try {
      made.push(...(await fill(request, w().nodeCol, 'r1-a1', w().tree.a1, 2)));
      made.push(...(await fill(request, w().nodeCol, 'r1-a2', w().tree.a2, 1)));
      const over = await postRecord(request, admin, w().nodeCol, 'r1-a2 over', toNode(w().tree.a2));
      expectError(over, 409, 'QUOTA_EXCEEDED');
      expect(metaOf(over)).toMatchObject({ kind: 'node', orgNode: w().tree.a, limit: 3, used: 3 });
      // B is a reseller with its own cap, apart from A's
      made.push(...(await fill(request, w().nodeCol, 'r1-b', w().tree.b, 1)));
    } finally {
      await dropRecords(request, w().nodeCol, made);
      await dropQuotas(request, [quota]);
    }
  });

  test("a refusal above the caller's reach names no node or numbers", async ({ request }) => {
    // R5, R7, R11: A's cap is used up by a record at A2; the person bound at A1 cannot read A2's
    // row, yet is refused by A's cap, with meta.scope ancestor and no node, limit or used. Bound
    // at A, the same refusal carries them.
    const quota = await createQuota(request, {
      name: quotaName('r2'),
      meter: 'records',
      collection: w().nodeCol.name,
      nodeTypes: [shape.reseller],
      entitlement: 'acc.r2',
      default: 1,
      message: 'Your reseller has no room left',
    });
    const made: string[] = [];
    try {
      made.push(...(await fill(request, w().nodeCol, 'r2-a2', w().tree.a2, 1)));
      const fromA1 = await postRecord(request, w().atA1, w().nodeCol, 'r2-a1', toNode(w().tree.a1));
      const error = expectError(fromA1, 409, 'QUOTA_EXCEEDED');
      expect(error.detail).toBe('Your reseller has no room left');
      const meta = metaOf(fromA1);
      expect(meta).toMatchObject({ kind: 'node', scope: 'ancestor', entitlement: 'acc.r2' });
      expect(meta).not.toHaveProperty('orgNode');
      expect(meta).not.toHaveProperty('limit');
      expect(meta).not.toHaveProperty('used');
      const fromA = await postRecord(request, w().atA, w().nodeCol, 'r2-a', toNode(w().tree.a1));
      expectError(fromA, 409, 'QUOTA_EXCEEDED');
      expect(metaOf(fromA)).toMatchObject({ kind: 'node', orgNode: w().tree.a, limit: 1, used: 1 });
    } finally {
      await dropRecords(request, w().nodeCol, made);
      await dropQuotas(request, [quota]);
    }
  });

  test('a record moved into a capped subtree is checked', async ({ request }) => {
    // R5 step 1: a record at B moved to A1 adds to A1's cap; a change of name only does not
    const quota = await createQuota(request, {
      name: quotaName('m1'),
      meter: 'records',
      collection: w().nodeCol.name,
      nodeTypes: [shape.customer],
      entitlement: 'acc.m1',
      default: 1,
    });
    const made: string[] = [];
    try {
      made.push(...(await fill(request, w().nodeCol, 'm1-a1', w().tree.a1, 1)));
      made.push(...(await fill(request, w().nodeCol, 'm1-b', w().tree.b, 1)));
      expectError(await patchRecord(request, admin, w().nodeCol, made[1], {}, toNode(w().tree.a1)), 409, 'QUOTA_EXCEEDED');
      expectStatus(await patchRecord(request, admin, w().nodeCol, made[0], { name: 'm1-a1 renamed' }), 200);
    } finally {
      await dropRecords(request, w().nodeCol, made);
      await dropQuotas(request, [quota]);
    }
  });

  test('an override beats the default, and null lifts the cap', async ({ request }) => {
    // R3, R13 (§5 Q5): default 1; A1's override 2 holds; an override of null lifts the cap
    const entitlement = `acc.o1-${RUN}`.toLowerCase();
    const quota = await createQuota(request, {
      name: quotaName('o1'),
      meter: 'records',
      collection: w().nodeCol.name,
      nodeTypes: [shape.customer],
      entitlement,
      default: 1,
    });
    const made: string[] = [];
    try {
      expectStatus(await setOverrides(request, admin, w().tree.a1, { [entitlement]: 2 }), 200);
      made.push(...(await fill(request, w().nodeCol, 'o1-a1', w().tree.a1, 2)));
      const over = await postRecord(request, admin, w().nodeCol, 'o1-a1 over', toNode(w().tree.a1));
      expectError(over, 409, 'QUOTA_EXCEEDED');
      expect(metaOf(over)).toMatchObject({ limit: 2 });
      expectStatus(await setOverrides(request, admin, w().tree.a1, { [entitlement]: null }), 200);
      made.push(...(await fill(request, w().nodeCol, 'o1-a1 lifted', w().tree.a1, 1)));
    } finally {
      await clearOverrides(request, [w().tree.a1]);
      await dropRecords(request, w().nodeCol, made);
      await dropQuotas(request, [quota]);
    }
  });

  test('lowering a cap removes nothing', async ({ request }) => {
    // R8: two records under a cap of 3; the cap drops to 1; both stay, the next is refused
    const quota = await createQuota(request, {
      name: quotaName('l1'),
      meter: 'records',
      collection: w().nodeCol.name,
      nodeTypes: [shape.customer],
      entitlement: 'acc.l1',
      default: 3,
    });
    const made: string[] = [];
    try {
      made.push(...(await fill(request, w().nodeCol, 'l1-a1', w().tree.a1, 2)));
      expectStatus(await patchQuota(request, quota, { default: 1 }), 200);
      for (const id of made) {
        expectStatus(await call(request, admin, 'GET', `/api/${w().nodeCol.name}/${id}`), 200);
      }
      const over = await postRecord(request, admin, w().nodeCol, 'l1-a1 over', toNode(w().tree.a1));
      expectError(over, 409, 'QUOTA_EXCEEDED');
      expect(metaOf(over)).toMatchObject({ limit: 1, used: 2 });
    } finally {
      await dropRecords(request, w().nodeCol, made);
      await dropQuotas(request, [quota]);
    }
  });

  test('a node move past a cap is refused', async ({ request }) => {
    // R2 (nodes), R4, R6: A may hold 2 child nodes; it has A1 and A2. A third child is refused,
    // and so is a move of a customer from B into A
    const quota = await createQuota(request, {
      name: quotaName('n1'),
      meter: 'nodes',
      nodeTypes: [shape.reseller],
      entitlement: 'acc.n1',
      default: 2,
    });
    const nodes: string[] = [];
    try {
      const third = await postNode(request, admin, `A3 nq ${RUN}`, shape.customer, w().tree.a);
      if (third.status === 201) nodes.push(resourceOf(third).id);
      expectError(third, 409, 'QUOTA_EXCEEDED');
      expect(metaOf(third)).toMatchObject({ kind: 'node', orgNode: w().tree.a, limit: 2, used: 2 });
      const atB = await createNode(request, admin, `B1 nq ${RUN}`, shape.customer, w().tree.b);
      nodes.push(atB);
      expectError(await moveNode(request, admin, atB, w().tree.a), 409, 'QUOTA_EXCEEDED');
    } finally {
      await cleanUp(request, admin, nodes, []);
      await dropQuotas(request, [quota]);
    }
  });

  test('seats count active assignments at the node and below', async ({ request }) => {
    // R2 (§5 Q1): the person's assignments at A and at A1 are two of A's seats; a third
    // assignment under A, at A2, is refused
    const quota = await createQuota(request, {
      name: quotaName('s1'),
      meter: 'seats',
      nodeTypes: [shape.reseller],
      entitlement: 'acc.s1',
      default: 2,
    });
    try {
      const profile = await profileIdOf(request, ADMIN_PROFILE);
      const third = await postAssignment(request, admin, w().person.id, w().tree.a2, profile);
      if (third.status === 201) {
        const id = resourceOf(third).id;
        await call(request, admin, 'DELETE', `/api/org-assignments/${id}`);
      }
      expectError(third, 409, 'QUOTA_EXCEEDED');
      expect(metaOf(third)).toMatchObject({ kind: 'node', orgNode: w().tree.a, limit: 2, used: 2 });
    } finally {
      await dropQuotas(request, [quota]);
    }
  });

  test('node-entitlements is written only by modules', async ({ request }) => {
    // R14: a module-only collection; the tenant's admin is refused
    const result = await call(request, admin, 'POST', `/api/${NODE_ENTITLEMENTS}`, {
      data: {
        type: NODE_ENTITLEMENTS,
        attributes: { values: { 'acc.any': 3 }, computedAt: new Date().toISOString() },
        relationships: { node: { data: { type: 'org-nodes', id: w().tree.a1 } } },
      },
    });
    expectError(result, 403, 'FORBIDDEN');
    expectStatus(await call(request, admin, 'GET', `/api/${NODE_ENTITLEMENTS}`), 200);
  });

  test('node quotas and node entitlements are root-only', async ({ request }) => {
    // R1, R14, R29: a caller bound below the root is refused both
    for (const path of [`/api/${NODE_QUOTAS}`, `/api/${NODE_ENTITLEMENTS}`]) {
      expectError(await call(request, w().atA1, 'GET', path), 403, 'ORG_NODE_NOT_ENFORCED');
    }
  });

  test('a node admin cannot raise an override', async ({ request }) => {
    // R13: bound at A, the person may lower A1's cap under the quota's default of 2, not raise
    // it or lift it with null
    const entitlement = `acc.b1-${RUN}`.toLowerCase();
    const quota = await createQuota(request, {
      name: quotaName('b1'),
      meter: 'records',
      collection: w().nodeCol.name,
      nodeTypes: [shape.customer],
      entitlement,
      default: 2,
    });
    try {
      const pointer = `/data/attributes/entitlementOverrides/${entitlement}`;
      expectError(await setOverrides(request, w().atA, w().tree.a1, { [entitlement]: 5 }), 403, 'ORG_NODE_OVERRIDE_EXCEEDS', pointer);
      expectError(await setOverrides(request, w().atA, w().tree.a1, { [entitlement]: null }), 403, 'ORG_NODE_OVERRIDE_EXCEEDS', pointer);
      expectStatus(await setOverrides(request, w().atA, w().tree.a1, { [entitlement]: 1 }), 200);
    } finally {
      await clearOverrides(request, [w().tree.a1]);
      await dropQuotas(request, [quota]);
    }
  });

  test("an override is written only below the writer's node", async ({ request }) => {
    // R13 (§5 Q2): bound at A, the person sets A1's overrides, not A's own
    try {
      const below = await setOverrides(request, w().atA, w().tree.a1, { 'acc.any': 4 });
      expectStatus(below, 200);
      expect(resourceOf(below).attributes.entitlementOverrides).toEqual({ 'acc.any': 4 });
      expectError(await setOverrides(request, w().atA, w().tree.a, { 'acc.any': 9 }), 403, 'ORG_NODE_NOT_BELOW');
    } finally {
      await clearOverrides(request, [w().tree.a1]);
    }
  });
});
