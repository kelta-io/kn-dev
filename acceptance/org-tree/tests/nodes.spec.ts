/**
 * P9.01 — the `org-nodes` collection: the root, creates, deletes and status (spec:
 * kn-dev/specs/p9/01-org-tree-model.md → The nodes; R6, R9, R10, R11, R13, R14, C2, C11, C12).
 * Kelta Next suite, black-box, HTTP only. Environment: support/org-tree.ts.
 */
import { test, expect } from '@playwright/test';

import {
  NODES,
  ROOT_TYPE,
  RUN,
  admin,
  call,
  cleanUp,
  createNode,
  createShapeTypes,
  deleteNode,
  expectError,
  getNode,
  ownRootNodeId,
  ownTenantId,
  parentOf,
  patchNode,
  postNode,
  resourceOf,
  resourcesOf,
  shapeTypeNames,
  shapeTypes,
  checkHeadroom,
} from '../support/org-tree';
import { storedId, wire } from '../../support/wire';
import { forSlice } from '../support/slices';

test.describe('P9.01 org nodes', forSlice('p9/01'), () => {
  test.beforeAll(async ({ request }) => {
    await checkHeadroom(request);
  });

  test('every tenant has one root whose id is the tenant id', async ({ request }) => {
    // R6, C2: the root's id is the tenant's, no parent, type root, ACTIVE
    // (spec p10/09 R13: one UUID, `tnt_…` as the tenant and `org_…` as the node)
    const rootId = wire('org', storedId('tnt', await ownTenantId(request, admin)));
    const result = await getNode(request, admin, rootId);
    expect(result.status, JSON.stringify(result.body)).toBe(200);
    const root = resourceOf(result);
    expect(root.type).toBe(NODES);
    expect(root.attributes).toMatchObject({ nodeType: ROOT_TYPE, status: 'ACTIVE' });
    expect(parentOf(root)).toBeNull();
    const parentless = resourcesOf(await call(request, admin, 'GET', `/api/${NODES}?filter[parent][isnull]=true`));
    expect(parentless.map((node) => node.id), 'exactly one node has no parent').toEqual([rootId]);
  });

  test('the root cannot be moved, retyped, suspended or deleted', async ({ request }) => {
    // R9: 409 ORG_NODE_ROOT for each, and its name may change
    const types = shapeTypes('root');
    const nodes: string[] = [];
    const rootId = await ownRootNodeId(request, admin);
    const before = resourceOf(await getNode(request, admin, rootId));
    try {
      await createShapeTypes(request, admin, types);
      nodes.push(await createNode(request, admin, `reseller ${RUN}`, types.reseller, rootId));
      expectError(await patchNode(request, admin, rootId, {}, nodes[0]), 409, 'ORG_NODE_ROOT');
      expectError(await patchNode(request, admin, rootId, { nodeType: types.reseller }), 409, 'ORG_NODE_ROOT');
      expectError(await patchNode(request, admin, rootId, { status: 'SUSPENDED' }), 409, 'ORG_NODE_ROOT');
      expectError(await deleteNode(request, admin, rootId), 409, 'ORG_NODE_ROOT');
      const renamed = await patchNode(request, admin, rootId, { name: `root ${RUN}` });
      expect(renamed.status, JSON.stringify(renamed.body)).toBe(200);
      expect(resourceOf(renamed).attributes.name).toBe(`root ${RUN}`);
    } finally {
      await patchNode(request, admin, rootId, { name: before.attributes.name });
      await cleanUp(request, admin, nodes, shapeTypeNames(types));
    }
  });

  test('a node is created under an allowed parent', async ({ request }) => {
    // R10, C12: the parent's type is allowed; the answer carries the parent; externalKey is unique
    const types = shapeTypes('create');
    const nodes: string[] = [];
    const rootId = await ownRootNodeId(request, admin);
    try {
      await createShapeTypes(request, admin, types);
      const reseller = await createNode(request, admin, `reseller ${RUN}`, types.reseller, rootId);
      nodes.push(reseller);
      const created = await call(request, admin, 'POST', `/api/${NODES}`, {
        data: {
          type: NODES,
          attributes: { name: `customer ${RUN}`, nodeType: types.customer, externalKey: `crm-${RUN}` },
          relationships: { parent: { data: { type: NODES, id: reseller } } },
        },
      });
      expect(created.status, JSON.stringify(created.body)).toBe(201);
      const customer = resourceOf(created);
      nodes.unshift(customer.id);
      expect(customer.attributes).toMatchObject({ nodeType: types.customer, status: 'ACTIVE', externalKey: `crm-${RUN}` });
      expect(parentOf(customer)).toBe(reseller);
      const duplicate = await call(request, admin, 'POST', `/api/${NODES}`, {
        data: {
          type: NODES,
          attributes: { name: `other ${RUN}`, nodeType: types.customer, externalKey: `crm-${RUN}` },
          relationships: { parent: { data: { type: NODES, id: reseller } } },
        },
      });
      expectError(duplicate, 400, 'unique', '/data/attributes/externalKey');
      const found = resourcesOf(await call(request, admin, 'GET', `/api/${NODES}?filter[externalKey][eq]=crm-${RUN}`));
      expect(found.map((node) => node.id)).toEqual([customer.id]);
      // C11: the hierarchical operators list a subtree
      const subtree = resourcesOf(await call(request, admin, 'GET', `/api/${NODES}?filter[parent][descendantOf]=${reseller}`));
      expect(subtree.map((node) => node.id)).toContain(customer.id);
    } finally {
      await cleanUp(request, admin, nodes, shapeTypeNames(types));
    }
  });

  test('a create is refused under a parent its type does not allow', async ({ request }) => {
    // R10: parent required; the parent's type must be listed; nothing is written
    const types = shapeTypes('refuse');
    const nodes: string[] = [];
    const rootId = await ownRootNodeId(request, admin);
    try {
      await createShapeTypes(request, admin, types);
      expectError(await postNode(request, admin, `orphan ${RUN}`, types.reseller, null), 400, 'required', '/data/relationships/parent');
      const wrong = await postNode(request, admin, `customer ${RUN}`, types.customer, rootId);
      const error = expectError(wrong, 400, 'parentTypeNotAllowed', '/data/relationships/parent');
      expect(error.meta?.parentType).toBe(ROOT_TYPE);
      const none = resourcesOf(await call(request, admin, 'GET', `/api/${NODES}?filter[nodeType][eq]=${types.customer}`));
      expect(none).toEqual([]);
    } finally {
      await cleanUp(request, admin, nodes, shapeTypeNames(types));
    }
  });

  test('no node but the root takes the root type', async ({ request }) => {
    // R10, C1: rootTypeReserved on a create
    const rootId = await ownRootNodeId(request, admin);
    expectError(await postNode(request, admin, `second root ${RUN}`, ROOT_TYPE, rootId), 400, 'rootTypeReserved', '/data/attributes/nodeType');
  });

  test("a node's parent cannot be removed", async ({ request }) => {
    // R11: a PATCH that sets parent to null on a node that is not the root is 400 required at
    // the relationship, and the node stays where it was
    const types = shapeTypes('orphan');
    const nodes: string[] = [];
    const rootId = await ownRootNodeId(request, admin);
    try {
      await createShapeTypes(request, admin, types);
      const reseller = await createNode(request, admin, `reseller ${RUN}`, types.reseller, rootId);
      nodes.push(reseller);
      expectError(await patchNode(request, admin, reseller, {}, null), 400, 'required', '/data/relationships/parent');
      expect(parentOf(resourceOf(await getNode(request, admin, reseller)))).toBe(rootId);
    } finally {
      await cleanUp(request, admin, nodes, shapeTypeNames(types));
    }
  });

  test('only a leaf is deleted', async ({ request }) => {
    // R13: a node with a child is 409 ORG_NODE_HAS_CHILDREN; a leaf is 204, then 404
    const types = shapeTypes('leaf');
    const nodes: string[] = [];
    const rootId = await ownRootNodeId(request, admin);
    try {
      await createShapeTypes(request, admin, types);
      const reseller = await createNode(request, admin, `reseller ${RUN}`, types.reseller, rootId);
      nodes.push(reseller);
      const customer = await createNode(request, admin, `customer ${RUN}`, types.customer, reseller);
      nodes.unshift(customer);
      const error = expectError(await deleteNode(request, admin, reseller), 409, 'ORG_NODE_HAS_CHILDREN');
      expect(error.meta?.children).toBe(1);
      const leaf = await deleteNode(request, admin, customer);
      expect(leaf.status, JSON.stringify(leaf.body)).toBe(204);
      expect((await getNode(request, admin, customer)).status).toBe(404);
      nodes.shift();
    } finally {
      await cleanUp(request, admin, nodes, shapeTypeNames(types));
    }
  });

  test('status round-trips and a suspended node takes children', async ({ request }) => {
    // R14: SUSPENDED and back; a create under a suspended node is allowed (spec Q2)
    const types = shapeTypes('status');
    const nodes: string[] = [];
    const rootId = await ownRootNodeId(request, admin);
    try {
      await createShapeTypes(request, admin, types);
      const reseller = await createNode(request, admin, `reseller ${RUN}`, types.reseller, rootId);
      nodes.push(reseller);
      const suspended = await patchNode(request, admin, reseller, { status: 'SUSPENDED' });
      expect(suspended.status, JSON.stringify(suspended.body)).toBe(200);
      expect(resourceOf(suspended).attributes.status).toBe('SUSPENDED');
      expectError(await patchNode(request, admin, reseller, { status: 'PAUSED' }), 400, 'enum', '/data/attributes/status');
      nodes.unshift(await createNode(request, admin, `customer ${RUN}`, types.customer, reseller));
      const active = await patchNode(request, admin, reseller, { status: 'ACTIVE' });
      expect(resourceOf(active).attributes.status).toBe('ACTIVE');
    } finally {
      await cleanUp(request, admin, nodes, shapeTypeNames(types));
    }
  });
});
