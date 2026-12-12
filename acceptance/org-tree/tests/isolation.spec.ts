/**
 * P9.01 — tenant isolation of the tree (spec: kn-dev/specs/p9/01-org-tree-model.md → R6, R21;
 * CLAUDE.md rule 4). Kelta Next suite, black-box, HTTP only. Environment: support/org-tree.ts;
 * every case needs TENANT_B_BASE_URL and TENANT_B_TOKEN.
 */
import { test, expect } from '@playwright/test';

import {
  ROOT_TYPE,
  RUN,
  admin,
  cleanUp,
  createType,
  getNode,
  ownTenantId,
  parentOf,
  postNode,
  resourceOf,
  tenantB,
} from '../support/org-tree';
import { forSlice } from '../support/slices';

test.describe('P9.01 tree isolation', forSlice('p9/01'), () => {
  test.skip(tenantB === null, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN');

  test("another tenant's node is not found", async ({ request }) => {
    // R6: tenant B has its own root, whose id is B's id; R21: A's root is 404 to B, and B's to A
    const other = tenantB!;
    const a = await ownTenantId(request, admin);
    const b = await ownTenantId(request, other);
    const rootB = await getNode(request, other, b);
    expect(rootB.status, JSON.stringify(rootB.body)).toBe(200);
    expect(resourceOf(rootB).attributes.nodeType).toBe(ROOT_TYPE);
    expect(parentOf(resourceOf(rootB))).toBeNull();
    expect((await getNode(request, other, a)).status).toBe(404);
    expect((await getNode(request, admin, b)).status).toBe(404);
  });

  test("another tenant's node is not a parent", async ({ request }) => {
    // R21, R10: a create in A naming B's root as its parent is refused as an unknown reference
    const other = tenantB!;
    const b = await ownTenantId(request, other);
    const type = `isolated-${RUN}`;
    try {
      await createType(request, admin, type, [ROOT_TYPE]);
      const result = await postNode(request, admin, `cross ${RUN}`, type, b);
      expect(result.status, JSON.stringify(result.body)).toBe(400);
      const codes = ((result.body.errors as { code?: string; source?: { pointer?: string } }[] | undefined) ?? []).map(
        (error) => [error.code, error.source?.pointer],
      );
      expect(codes).toContainEqual(['reference', '/data/relationships/parent']);
    } finally {
      await cleanUp(request, admin, [], [type]);
    }
  });
});
