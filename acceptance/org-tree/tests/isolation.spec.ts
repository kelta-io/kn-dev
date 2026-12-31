/**
 * P9.01 — tenant isolation of the tree (spec: kn-dev/specs/p9/01-org-tree-model.md → R6, R10, R11, R21;
 * CLAUDE.md rule 4). Kelta Next suite, black-box, HTTP only. Environment: support/org-tree.ts;
 * every case needs TENANT_B_BASE_URL and TENANT_B_TOKEN.
 */
import { test, expect } from '@playwright/test';

import {
  ROOT_TYPE,
  RUN,
  admin,
  cleanUp,
  createNode,
  createType,
  deleteNode,
  expectError,
  getNode,
  moveNode,
  ownRootNodeId,
  parentOf,
  patchNode,
  postNode,
  resourceOf,
  tenantB,
  checkHeadroom,
} from '../support/org-tree';
import { forSlice } from '../support/slices';

test.describe('P9.01 tree isolation', forSlice('p9/01'), () => {
  test.beforeAll(async ({ request }) => {
    await checkHeadroom(request);
  });

  test.skip(tenantB === null, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN');

  test("another tenant's node is not found", async ({ request }) => {
    // R6: tenant B has its own root, whose id is B's id; R21: A's root is 404 to B, and B's to A
    const other = tenantB!;
    const a = await ownRootNodeId(request, admin);
    const b = await ownRootNodeId(request, other);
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
    const b = await ownRootNodeId(request, other);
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

  test("another tenant's node is not a new parent", async ({ request }) => {
    // R21, R11: moving one of A's nodes under B's root is an unknown reference; the node stays
    const other = tenantB!;
    const a = await ownRootNodeId(request, admin);
    const b = await ownRootNodeId(request, other);
    const type = `isolated-move-${RUN}`;
    const nodes: string[] = [];
    try {
      await createType(request, admin, type, [ROOT_TYPE]);
      const node = await createNode(request, admin, `mover ${RUN}`, type, a);
      nodes.push(node);
      expectError(await moveNode(request, admin, node, b), 400, 'reference', '/data/relationships/parent');
      expect(parentOf(resourceOf(await getNode(request, admin, node)))).toBe(a);
    } finally {
      await cleanUp(request, admin, nodes, [type]);
    }
  });

  test("another tenant's node cannot be changed or deleted", async ({ request }) => {
    // R21: A's PATCH and DELETE of B's root are 404, and B's root is unchanged
    const other = tenantB!;
    const b = await ownRootNodeId(request, other);
    const before = resourceOf(await getNode(request, other, b));
    expect((await patchNode(request, admin, b, { name: `taken ${RUN}` })).status).toBe(404);
    expect((await deleteNode(request, admin, b)).status).toBe(404);
    const after = resourceOf(await getNode(request, other, b));
    expect(after.attributes.name).toBe(before.attributes.name);
    expect(after.attributes.nodeType).toBe(ROOT_TYPE);
  });
});
