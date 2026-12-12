/**
 * P9.01 — the tree's quotas (spec: kn-dev/specs/p9/01-org-tree-model.md → R15, R16, R23, C8;
 * spec p2/06). Kelta Next suite, black-box, HTTP only. Environment: support/org-tree.ts.
 *
 * The limit cases need PLATFORM_TOKEN (the quotas are protected: only a platform admin sets a
 * tenant's value) and ALLOW_MUTATION=1; each puts tenant A's value back.
 */
import { test, expect } from '@playwright/test';

import {
  ALLOW_MUTATION,
  MAX_DEPTH,
  MAX_NODES,
  RUN,
  adminSetting,
  admin,
  call,
  cleanUp,
  createNode,
  createShapeTypes,
  expectError,
  moveNode,
  ownTenantId,
  platform,
  postNode,
  resourcesOf,
  restoreTenantValue,
  setTenantValue,
  shapeTypeNames,
  shapeTypes,
  tenantValue,
} from '../support/org-tree';
import { forSlice } from '../support/slices';

test.describe('P9.01 tree quotas', forSlice('p9/01'), () => {
  test('both quotas are protected core settings', async ({ request }) => {
    // R23, C8: category quota, protected, admin exposure, scopes P T N; the node count has a
    // counter and meta.usage (the root counts), the depth has neither
    const list = resourcesOf(await call(request, admin, 'GET', '/api/admin/settings?filter[category][eq]=quota')).map((row) => row.id);
    expect(list).toEqual(expect.arrayContaining([MAX_NODES, MAX_DEPTH]));
    const nodes = await adminSetting(request, admin, MAX_NODES);
    expect(nodes.resource.attributes.definition).toMatchObject({
      category: 'quota',
      exposure: 'admin',
      protected: true,
      owner: 'core',
      quota: { counter: 'count', collection: 'org-nodes' },
    });
    const usage = nodes.meta.usage as { counter?: string; used?: number } | undefined;
    expect(usage?.counter).toBe('count');
    expect(usage?.used ?? 0, 'the root counts').toBeGreaterThanOrEqual(1);
    const depth = await adminSetting(request, admin, MAX_DEPTH);
    const definition = depth.resource.attributes.definition as Record<string, unknown>;
    expect(definition).toMatchObject({ category: 'quota', exposure: 'admin', protected: true, owner: 'core' });
    expect(definition.quota ?? null, 'the depth has no counter').toBeNull();
    expect(definition.schema).toMatchObject({ type: 'integer', minimum: 1, maximum: 12 });
    expect(depth.meta.usage, 'no usage without a counter').toBeUndefined();
    for (const key of [MAX_NODES, MAX_DEPTH]) {
      const scopes = [...((await adminSetting(request, admin, key)).resource.attributes.definition as { allowedScopes: string[] }).allowedScopes].sort();
      expect(scopes, key).toEqual(['platform', 'tenant', 'tier']);
    }
  });

  test('quota.max-org-nodes refuses a create at the limit', async ({ request }) => {
    // R15: at the limit a create is 409 QUOTA_EXCEEDED; lowering below the count removes nothing
    test.skip(platform === null || !ALLOW_MUTATION, 'needs PLATFORM_TOKEN and ALLOW_MUTATION=1');
    const operator = platform!;
    const tenant = await ownTenantId(request, admin);
    const saved = await tenantValue(request, operator, tenant, MAX_NODES);
    const types = shapeTypes('count');
    const nodes: string[] = [];
    try {
      await createShapeTypes(request, admin, types);
      nodes.push(await createNode(request, admin, `reseller ${RUN}`, types.reseller, tenant));
      const used = ((await adminSetting(request, admin, MAX_NODES)).meta.usage as { used: number }).used;
      await setTenantValue(request, operator, tenant, MAX_NODES, used);
      const refused = expectError(await postNode(request, admin, `one too many ${RUN}`, types.reseller, tenant), 409, 'QUOTA_EXCEEDED');
      expect(refused.meta).toMatchObject({ quota: MAX_NODES, limit: used, used });
      await setTenantValue(request, operator, tenant, MAX_NODES, used - 1);
      const after = ((await adminSetting(request, admin, MAX_NODES)).meta.usage as { used: number }).used;
      expect(after, 'a lowered limit removes nothing').toBe(used);
    } finally {
      await restoreTenantValue(request, operator, tenant, MAX_NODES, saved);
      await cleanUp(request, admin, nodes, shapeTypeNames(types));
    }
  });

  test('quota.max-tree-depth refuses a create or a move that goes deeper', async ({ request }) => {
    // R16: the root is depth 0; with a limit of 2, a node at depth 3 is refused on create, and a
    // move that would put a subtree's deepest node at depth 3 is refused too
    test.skip(platform === null || !ALLOW_MUTATION, 'needs PLATFORM_TOKEN and ALLOW_MUTATION=1');
    const operator = platform!;
    const tenant = await ownTenantId(request, admin);
    const saved = await tenantValue(request, operator, tenant, MAX_DEPTH);
    const types = shapeTypes('depth');
    const nodes: string[] = [];
    try {
      await createShapeTypes(request, admin, types);
      const a = await createNode(request, admin, `reseller A ${RUN}`, types.reseller, tenant); // depth 1
      const b = await createNode(request, admin, `reseller B ${RUN}`, types.reseller, tenant); // depth 1
      const customer = await createNode(request, admin, `customer ${RUN}`, types.customer, a); // depth 2
      const lone = await createNode(request, admin, `customer B ${RUN}`, types.customer, b); // depth 2
      const department = await createNode(request, admin, `department ${RUN}`, types.department, lone); // depth 3
      nodes.push(department, customer, lone, a, b);
      await setTenantValue(request, operator, tenant, MAX_DEPTH, 2);
      const create = expectError(await postNode(request, admin, `too deep ${RUN}`, types.department, customer), 409, 'QUOTA_EXCEEDED');
      expect(create.meta).toMatchObject({ quota: MAX_DEPTH, limit: 2, used: 3 });
      // department (depth 3) already exists: a lowered limit moves nothing, but a move that would
      // put it at depth 3 again under another depth-2 node is refused
      const move = expectError(await moveNode(request, admin, department, customer), 409, 'QUOTA_EXCEEDED');
      expect(move.meta).toMatchObject({ quota: MAX_DEPTH, limit: 2, used: 3 });
      // a move that keeps every node of its subtree within the limit passes (customer stays at
      // depth 2 under b)
      const ok = await moveNode(request, admin, customer, b);
      expect(ok.status, JSON.stringify(ok.body)).toBe(200);
    } finally {
      await restoreTenantValue(request, operator, tenant, MAX_DEPTH, saved);
      await cleanUp(request, admin, nodes, shapeTypeNames(types));
    }
  });
});
