/**
 * P9.01 — the `org-node-types` config type (spec: kn-dev/specs/p9/01-org-tree-model.md → The node
 * types; R1–R3, C1). Kelta Next suite, black-box, HTTP only. Environment: support/org-tree.ts.
 */
import { test, expect } from '@playwright/test';

import {
  ROOT_TYPE,
  RUN,
  TYPES,
  admin,
  call,
  cleanUp,
  createNode,
  createShapeTypes,
  createType,
  expectError,
  findType,
  ownRootNodeId,
  resourcesOf,
  shapeTypeNames,
  shapeTypes,
  typeDocument,
  checkHeadroom,
} from '../support/org-tree';
import { forSlice } from '../support/slices';

test.describe('P9.01 org node types', forSlice('p9/01'), () => {
  test.beforeAll(async ({ request }) => {
    await checkHeadroom(request);
  });

  test('the root type is packaged and only the root has it', async ({ request }) => {
    // R1, C1: core's package seeds `root` with no parents; a node of the type exists (the root)
    const root = await findType(request, admin, ROOT_TYPE);
    expect(root, 'the packaged root type').not.toBeNull();
    expect(root?.attributes.allowedParents).toEqual([]);
    const rootId = await ownRootNodeId(request, admin);
    const nodes = resourcesOf(await call(request, admin, 'GET', `/api/org-nodes?filter[nodeType][eq]=${ROOT_TYPE}`));
    expect(nodes.map((node) => node.id)).toEqual([rootId]);
  });

  test('allowed parents are checked', async ({ request }) => {
    // R2: every name an existing type, no repeats, non-empty off `root`; a type may list itself
    const name = `checked-${RUN}`;
    const created: string[] = [];
    try {
      expectError(
        await call(request, admin, 'POST', `/api/${TYPES}`, typeDocument(name, [`no-such-type-${RUN}`])),
        400,
        'reference',
        '/data/attributes/allowedParents/0',
      );
      expectError(await call(request, admin, 'POST', `/api/${TYPES}`, typeDocument(name, [ROOT_TYPE, ROOT_TYPE])), 400, 'uniqueItems');
      expectError(await call(request, admin, 'POST', `/api/${TYPES}`, typeDocument(name, [])), 400, 'minItems');
      created.push(await createType(request, admin, name, [ROOT_TYPE]));
      const row = await findType(request, admin, name);
      const self = await call(request, admin, 'PATCH', `/api/${TYPES}/${row?.id}`, {
        data: { type: TYPES, id: row?.id, attributes: { allowedParents: [ROOT_TYPE, name] } },
      });
      expect(self.status, JSON.stringify(self.body)).toBe(200);
      const root = await findType(request, admin, ROOT_TYPE);
      expectError(
        await call(request, admin, 'PATCH', `/api/${TYPES}/${root?.id}`, {
          data: { type: TYPES, id: root?.id, attributes: { allowedParents: [name] } },
        }),
        400,
        'rootTypeHasNoParents',
      );
    } finally {
      await cleanUp(request, admin, [], created);
    }
  });

  test('a type a node has cannot be deleted', async ({ request }) => {
    // R3: G2 keeps a type a node has, and a type another type lists
    const types = shapeTypes('delete');
    const nodes: string[] = [];
    try {
      await createShapeTypes(request, admin, types);
      const root = await ownRootNodeId(request, admin);
      nodes.push(await createNode(request, admin, `reseller ${RUN}`, types.reseller, root));
      const reseller = await findType(request, admin, types.reseller);
      const listed = await call(request, admin, 'DELETE', `/api/${TYPES}/${reseller?.id}`);
      expectError(listed, 409, 'IN_USE');
      const department = await findType(request, admin, types.department);
      // department lists itself and nothing else lists it: once no node has it, it goes
      const free = await call(request, admin, 'DELETE', `/api/${TYPES}/${department?.id}`);
      expect(free.status, JSON.stringify(free.body)).toBe(204);
      const customer = await findType(request, admin, types.customer);
      const freed = await call(request, admin, 'DELETE', `/api/${TYPES}/${customer?.id}`);
      expect(freed.status, JSON.stringify(freed.body)).toBe(204);
      const held = await call(request, admin, 'DELETE', `/api/${TYPES}/${reseller?.id}`);
      const error = expectError(held, 409, 'IN_USE');
      expect(JSON.stringify(error.meta?.dependants ?? []), 'the node that has the type').toContain(nodes[0]);
    } finally {
      await cleanUp(request, admin, nodes.reverse(), shapeTypeNames(types));
    }
  });
});
