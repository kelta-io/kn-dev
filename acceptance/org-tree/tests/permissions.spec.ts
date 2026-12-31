/**
 * P9.01 — who reads and writes the tree (spec: kn-dev/specs/p9/01-org-tree-model.md → R5, R20,
 * C9). Kelta Next suite, black-box, HTTP only. Environment: support/org-tree.ts; every case needs
 * MEMBER_TOKEN (a Standard User, who holds neither MANAGE_ORG_TREE nor VIEW_SETUP).
 */
import { test, expect } from '@playwright/test';

import {
  NODES,
  ROOT_TYPE,
  RUN,
  TYPES,
  admin,
  call,
  getNode,
  member,
  ownRootNodeId,
  patchNode,
  postNode,
  resourcesOf,
  typeDocument,
  checkHeadroom,
} from '../support/org-tree';
import { forSlice } from '../support/slices';

test.describe('P9.01 tree permissions', forSlice('p9/01'), () => {
  test.beforeAll(async ({ request }) => {
    await checkHeadroom(request);
  });

  test.skip(member === null, 'needs MEMBER_TOKEN');

  test('a member neither writes nodes nor types', async ({ request }) => {
    // R20, R5, C9: writes need MANAGE_ORG_TREE; nothing is written
    const caller = member!;
    const rootId = await ownRootNodeId(request, admin);
    const node = await postNode(request, caller, `member node ${RUN}`, ROOT_TYPE, rootId);
    expect(node.status, JSON.stringify(node.body)).toBe(403);
    const rename = await patchNode(request, caller, rootId, { name: `member rename ${RUN}` });
    expect(rename.status, JSON.stringify(rename.body)).toBe(403);
    const type = await call(request, caller, 'POST', `/api/${TYPES}`, typeDocument(`member-type-${RUN}`, [ROOT_TYPE]));
    expect(type.status, JSON.stringify(type.body)).toBe(403);
    const types = resourcesOf(await call(request, admin, 'GET', `/api/${TYPES}?filter[name][eq]=member-type-${RUN}`));
    expect(types, 'nothing was written').toEqual([]);
  });

  test('a member does not read nodes but reads types', async ({ request }) => {
    // R20: reads of nodes need MANAGE_ORG_TREE or VIEW_SETUP; R5: every API_ACCESS user reads types
    const caller = member!;
    const rootId = await ownRootNodeId(request, admin);
    const one = await getNode(request, caller, rootId);
    expect([403, 404], JSON.stringify(one.body)).toContain(one.status);
    const list = await call(request, caller, 'GET', `/api/${NODES}`);
    expect(list.status, JSON.stringify(list.body)).toBe(403);
    const types = await call(request, caller, 'GET', `/api/${TYPES}?filter[name][eq]=${ROOT_TYPE}`);
    expect(types.status, JSON.stringify(types.body)).toBe(200);
    expect(resourcesOf(types).map((row) => row.attributes.name)).toEqual([ROOT_TYPE]);
  });
});
