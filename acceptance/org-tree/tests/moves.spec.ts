/**
 * P9.01 — node moves and retypes (spec: kn-dev/specs/p9/01-org-tree-model.md → The nodes; R11,
 * R12, C7, C11). Kelta Next suite, black-box, HTTP only. Environment: support/org-tree.ts.
 *
 * What a move does to the closure table is not visible black-box until slice p9/03 confines reads
 * by it; kn-core's DB tests check the closure (spec §6, R11, R18, R19). These cases check what a
 * client sees: the parent, the subtree that comes along, and the refusals.
 */
import { test, expect } from '@playwright/test';

import {
  NODES,
  RUN,
  admin,
  call,
  cleanUp,
  createNode,
  createShapeTypes,
  createType,
  expectError,
  getNode,
  moveNode,
  ownRootNodeId,
  parentOf,
  patchNode,
  resourceOf,
  resourcesOf,
  shapeTypeNames,
  shapeTypes,
  checkHeadroom,
} from '../support/org-tree';
import { forSlice } from '../support/slices';

test.describe('P9.01 node moves', forSlice('p9/01'), () => {
  test.beforeAll(async ({ request }) => {
    await checkHeadroom(request);
  });

  test('a node moves with its subtree', async ({ request }) => {
    // R11: a customer with a department moves from reseller A to reseller B; the department
    // keeps its parent and now lies under B
    const types = shapeTypes('move');
    const nodes: string[] = [];
    const rootId = await ownRootNodeId(request, admin);
    try {
      await createShapeTypes(request, admin, types);
      const a = await createNode(request, admin, `reseller A ${RUN}`, types.reseller, rootId);
      const b = await createNode(request, admin, `reseller B ${RUN}`, types.reseller, rootId);
      const customer = await createNode(request, admin, `customer ${RUN}`, types.customer, a);
      const department = await createNode(request, admin, `department ${RUN}`, types.department, customer);
      nodes.push(department, customer, a, b);
      const moved = await moveNode(request, admin, customer, b);
      expect(moved.status, JSON.stringify(moved.body)).toBe(200);
      expect(parentOf(resourceOf(moved))).toBe(b);
      expect(parentOf(resourceOf(await getNode(request, admin, department))), 'a descendant keeps its parent').toBe(customer);
      const underB = resourcesOf(await call(request, admin, 'GET', `/api/${NODES}?filter[parent][descendantOf]=${b}`)).map((node) => node.id);
      expect(underB).toEqual(expect.arrayContaining([customer, department]));
      const underA = resourcesOf(await call(request, admin, 'GET', `/api/${NODES}?filter[parent][descendantOf]=${a}`)).map((node) => node.id);
      expect(underA).not.toContain(customer);
      expect(underA).not.toContain(department);
    } finally {
      await cleanUp(request, admin, nodes, shapeTypeNames(types));
    }
  });

  test('a move into its own subtree is a cycle', async ({ request }) => {
    // R11, C11: under itself or a descendant is 422 HIERARCHY_CYCLE; nothing changes
    const types = shapeTypes('cycle');
    const nodes: string[] = [];
    const rootId = await ownRootNodeId(request, admin);
    try {
      await createShapeTypes(request, admin, types);
      const reseller = await createNode(request, admin, `reseller ${RUN}`, types.reseller, rootId);
      const customer = await createNode(request, admin, `customer ${RUN}`, types.customer, reseller);
      const outer = await createNode(request, admin, `department 1 ${RUN}`, types.department, customer);
      const inner = await createNode(request, admin, `department 2 ${RUN}`, types.department, outer);
      nodes.push(inner, outer, customer, reseller);
      expectError(await moveNode(request, admin, outer, outer), 422, 'HIERARCHY_CYCLE', '/data/relationships/parent');
      expectError(await moveNode(request, admin, outer, inner), 422, 'HIERARCHY_CYCLE', '/data/relationships/parent');
      expect(parentOf(resourceOf(await getNode(request, admin, outer)))).toBe(customer);
      expect(parentOf(resourceOf(await getNode(request, admin, inner)))).toBe(outer);
    } finally {
      await cleanUp(request, admin, nodes, shapeTypeNames(types));
    }
  });

  test('a move is refused under a parent its type does not allow', async ({ request }) => {
    // R11: a customer cannot move directly under the root (its type lists only the reseller type)
    const types = shapeTypes('move-type');
    const nodes: string[] = [];
    const rootId = await ownRootNodeId(request, admin);
    try {
      await createShapeTypes(request, admin, types);
      const reseller = await createNode(request, admin, `reseller ${RUN}`, types.reseller, rootId);
      const customer = await createNode(request, admin, `customer ${RUN}`, types.customer, reseller);
      nodes.push(customer, reseller);
      expectError(await moveNode(request, admin, customer, rootId), 400, 'parentTypeNotAllowed', '/data/relationships/parent');
      expect(parentOf(resourceOf(await getNode(request, admin, customer)))).toBe(reseller);
    } finally {
      await cleanUp(request, admin, nodes, shapeTypeNames(types));
    }
  });

  test('a retype is checked against the parent and the children', async ({ request }) => {
    // R12: the new type must allow the parent's type, and every child's type must allow the new
    // type; a move and a retype in one PATCH are judged together on the new parent
    const types = shapeTypes('retype');
    const flat = `flat-retype-${RUN}`;
    const nodes: string[] = [];
    const rootId = await ownRootNodeId(request, admin);
    try {
      await createShapeTypes(request, admin, types);
      await createType(request, admin, flat, ['root']);
      const reseller = await createNode(request, admin, `reseller ${RUN}`, types.reseller, rootId);
      const customer = await createNode(request, admin, `customer ${RUN}`, types.customer, reseller);
      const department = await createNode(request, admin, `department ${RUN}`, types.department, customer);
      nodes.push(department, customer, reseller);
      // `flat` sits under the root only: not under a reseller
      expectError(await patchNode(request, admin, customer, { nodeType: flat }), 400, 'parentTypeNotAllowed');
      // moved to the root and retyped in one PATCH: the parent passes, but the department's type
      // does not list `flat`
      const child = expectError(await patchNode(request, admin, customer, { nodeType: flat }, rootId), 400, 'childTypeNotAllowed', '/data/attributes/nodeType');
      expect(child.meta?.child).toBe(department);
      // without the child, the same PATCH passes
      const gone = await call(request, admin, 'DELETE', `/api/${NODES}/${department}`);
      expect(gone.status, JSON.stringify(gone.body)).toBe(204);
      nodes.shift();
      const both = await patchNode(request, admin, customer, { nodeType: flat }, rootId);
      expect(both.status, JSON.stringify(both.body)).toBe(200);
      expect(resourceOf(both).attributes.nodeType).toBe(flat);
      expect(parentOf(resourceOf(both))).toBe(rootId);
    } finally {
      await cleanUp(request, admin, nodes, [flat, ...shapeTypeNames(types)]);
    }
  });
});
