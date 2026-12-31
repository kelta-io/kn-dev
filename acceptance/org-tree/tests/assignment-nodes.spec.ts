/**
 * P10.10 Part B: an assignment's extra nodes (spec: kn-dev/specs/p10/10-relationship-reach.md →
 * R9-R19). Kelta Next suite, black-box, HTTP only, with the admin's token (a root binding).
 * Cases that sign a person in and read through their reach need the OIDC environment of
 * support/sign-in.ts; the policy text, the closure-index plan and the write reach are proven
 * below the HTTP line by kn-db's `reach` tests and kn-core's `org_tree` tests.
 */
import { test, expect } from '@playwright/test';

import {
  admin,
  call,
  checkHeadroom,
  cleanUp,
  createNode,
  createShapeTypes,
  deleteNode,
  expectError,
  expectStatus,
  ownRootNodeId,
  resourceOf,
  resourcesOf,
  shapeTypeNames,
  shapeTypes,
} from '../support/org-tree';
import { ASSIGNMENTS, assign, createUser, deleteAssignment, profileIdOf, retire } from '../support/sign-in';
import { forSlice } from '../support/slices';

const EXTRAS = 'org-assignment-nodes';

function extraDocument(assignment: string, node: string, attributes: Record<string, unknown> = {}): unknown {
  return {
    data: {
      type: EXTRAS,
      attributes,
      relationships: {
        assignment: { data: { type: ASSIGNMENTS, id: assignment } },
        node: { data: { type: 'org-nodes', id: node } },
      },
    },
  };
}

test.describe('P10.10 assignment nodes', forSlice('p10/10'), () => {
  test.beforeAll(async ({ request }) => {
    await checkHeadroom(request);
  });

  test('an extra node is validated, unique and audited', async ({ request }) => {
    // R9, R11, R17, R19: a row names a live assignment and a node outside its subtree; the pair is
    // unique; a node that rows name is IN_USE; deleting the assignment removes its rows.
    const root = await ownRootNodeId(request, admin);
    const types = shapeTypes('p1010');
    await createShapeTypes(request, admin, types);
    const east = await createNode(request, admin, `east-${types.reseller}`, types.reseller, root);
    const west = await createNode(request, admin, `west-${types.reseller}`, types.reseller, root);
    const eastChild = await createNode(request, admin, `eastc-${types.customer}`, types.customer, east);
    const user = await createUser(request, null);
    const standard = await profileIdOf(request, 'Standard User');
    const assignment = await assign(request, user.id, east, standard);
    try {
      // The assignment's own node and anything below it add nothing.
      expectError(await call(request, admin, 'POST', `/api/${EXTRAS}`, extraDocument(assignment, east)), 400, 'nodeAlreadyReached', '/data/relationships/node');
      expectError(await call(request, admin, 'POST', `/api/${EXTRAS}`, extraDocument(assignment, eastChild)), 400, 'nodeAlreadyReached');
      const made = await call(request, admin, 'POST', `/api/${EXTRAS}`, extraDocument(assignment, west, { access: 'write' }));
      expectStatus(made, 201);
      const row = resourceOf(made);
      expect(row.attributes.access).toBe('write');
      // One row per (assignment, node).
      expectError(await call(request, admin, 'POST', `/api/${EXTRAS}`, extraDocument(assignment, west)), 409, 'UNIQUE_VIOLATION');
      // The node cannot go while a row names it (R17).
      const blocked = await deleteNode(request, admin, west);
      expectError(blocked, 409, 'IN_USE');
      const meta = (blocked.body as { errors: { meta: { dependants: { type: string }[] } }[] }).errors[0].meta;
      expect(meta.dependants.map((d) => d.type)).toContain(EXTRAS);
      // The row is dropped with its assignment (R9).
      expectStatus(await deleteAssignment(request, assignment), 204);
      const left = await call(request, admin, 'GET', `/api/${EXTRAS}?filter[node][eq]=${west}`);
      expectStatus(left, 200);
      expect(resourcesOf(left)).toHaveLength(0);
    } finally {
      await retire(request, [user.id]);
      await cleanUp(request, admin, [eastChild, east, west], shapeTypeNames(types));
    }
  });
});
