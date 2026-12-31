/**
 * P9.02 — the org-assignments collection (spec: kn-dev/specs/p9/02-assignments-and-tokens.md →
 * Assignments: R1–R3, R5–R7, R10, C2, C3, C5). Kelta Next suite, black-box, HTTP only.
 * Environment: support/org-tree.ts and support/sign-in.ts. No sign-in: these cases use the
 * admin's token only.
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
  errorsOf,
  expectError,
  expectStatus,
  member,
  ownRootNodeId,
  resourceOf,
  RUN,
  shapeTypeNames,
  shapeTypes,
  tenantB,
} from '../support/org-tree';
import {
  ASSIGNMENTS,
  assign,
  assignmentDocument,
  assignmentsOf,
  createUser,
  deleteAssignment,
  patchAssignment,
  postAssignment,
  profileIdOf,
  relatedId,
  retire,
} from '../support/sign-in';
import { forSlice, sliceBuilt } from '../support/slices';
import { wire } from '../../support/wire';

async function profileOfUser(request: Parameters<typeof call>[0], userId: string): Promise<string | null> {
  const result = await call(request, admin, 'GET', `/api/users/${userId}`);
  expectStatus(result, 200);
  return relatedId(resourceOf(result), 'profileId');
}

test.describe('P9.02 assignments', forSlice('p9/02'), () => {
  test.beforeAll(async ({ request }) => {
    await checkHeadroom(request);
  });

  test('users.profileId is the root assignment', async ({ request }) => {
    // R3, C2, C3: a user created with a profile has exactly one assignment, at the root, with
    // that profile; a users write changes it; an assignment write changes what profileId reads;
    // null removes it.
    const root = await ownRootNodeId(request, admin);
    const standard = await profileIdOf(request, 'Standard User');
    const readOnly = await profileIdOf(request, 'Read Only');
    const user = await createUser(request, 'Standard User');
    try {
      let rows = await assignmentsOf(request, user.id);
      expect(rows.length, 'one assignment').toBe(1);
      expect(relatedId(rows[0], 'orgNode'), 'at the root').toBe(root);
      expect(relatedId(rows[0], 'profile')).toBe(standard);
      expect(rows[0].attributes.status).toBe('ACTIVE');

      const changed = await call(request, admin, 'PATCH', `/api/users/${user.id}`, {
        data: { type: 'users', id: user.id, relationships: { profileId: { data: { type: 'profiles', id: readOnly } } } },
      });
      expectStatus(changed, 200);
      rows = await assignmentsOf(request, user.id);
      expect(rows.map((row) => relatedId(row, 'profile')), 'the users write changed the root assignment').toEqual([readOnly]);

      expectStatus(await patchAssignment(request, rows[0].id, {}, standard), 200);
      expect(await profileOfUser(request, user.id), 'profileId reads the root assignment').toBe(standard);

      const cleared = await call(request, admin, 'PATCH', `/api/users/${user.id}`, {
        data: { type: 'users', id: user.id, relationships: { profileId: { data: null } } },
      });
      expectStatus(cleared, 200);
      expect(await assignmentsOf(request, user.id), 'null removes the root assignment').toEqual([]);

      const bare = await createUser(request, null);
      try {
        expect(await assignmentsOf(request, bare.id), 'a user without a profile has no assignment').toEqual([]);
        expect(await profileOfUser(request, bare.id)).toBeNull();
      } finally {
        await retire(request, [bare.id]);
      }
    } finally {
      await retire(request, [user.id]);
    }
  });

  test('one assignment per user per node', async ({ request }) => {
    // R1
    const types = shapeTypes('asg1');
    await createShapeTypes(request, admin, types);
    const root = await ownRootNodeId(request, admin);
    const reseller = await createNode(request, admin, `reseller ${RUN}`, types.reseller, root);
    const standard = await profileIdOf(request, 'Standard User');
    const user = await createUser(request, null);
    try {
      await assign(request, user.id, reseller, standard);
      const second = await postAssignment(request, admin, user.id, reseller, standard);
      const error = expectError(second, 409, 'UNIQUE_VIOLATION', '/data/relationships/user');
      expect(error.meta?.fields).toEqual(['user', 'orgNode']);
      expect((await assignmentsOf(request, user.id)).length, 'nothing more was written').toBe(1);
    } finally {
      await retire(request, [user.id]);
      await cleanUp(request, admin, [reseller], shapeTypeNames(types));
    }
  });

  test('user and node are immutable', async ({ request }) => {
    // R1, C5: moving someone is a delete and a create
    const types = shapeTypes('asg2');
    await createShapeTypes(request, admin, types);
    const root = await ownRootNodeId(request, admin);
    const a = await createNode(request, admin, `reseller a ${RUN}`, types.reseller, root);
    const b = await createNode(request, admin, `reseller b ${RUN}`, types.reseller, root);
    const standard = await profileIdOf(request, 'Standard User');
    const user = await createUser(request, null);
    const other = await createUser(request, null);
    try {
      const id = await assign(request, user.id, a, standard);
      const moved = await call(request, admin, 'PATCH', `/api/${ASSIGNMENTS}/${id}`, {
        data: { type: ASSIGNMENTS, id, relationships: { orgNode: { data: { type: 'org-nodes', id: b } } } },
      });
      expectError(moved, 400, 'immutable', '/data/relationships/orgNode');
      const handed = await call(request, admin, 'PATCH', `/api/${ASSIGNMENTS}/${id}`, {
        data: { type: ASSIGNMENTS, id, relationships: { user: { data: { type: 'users', id: other.id } } } },
      });
      expectError(handed, 400, 'immutable', '/data/relationships/user');
      const rows = await assignmentsOf(request, user.id);
      expect(rows.map((row) => relatedId(row, 'orgNode'))).toEqual([a]);
    } finally {
      await retire(request, [user.id, other.id]);
      await cleanUp(request, admin, [a, b], shapeTypeNames(types));
    }
  });

  test('references are checked', async ({ request }) => {
    // R2: unknown user, node and profile. The delegation- and service-profile refusals are kn-core
    // DB tests (spec §6): a tenant seeds no delegation profile, so a black-box case would skip.
    const root = await ownRootNodeId(request, admin);
    const standard = await profileIdOf(request, 'Standard User');
    const user = await createUser(request, null);
    // each id carries its own type's prefix: another prefix is 400 INVALID_ID before the lookup
    const unknown = (prefix: string) => wire(prefix, '019a0000-0000-7000-8000-000000000000');
    try {
      expectError(await postAssignment(request, admin, unknown('usr'), root, standard), 400, 'reference', '/data/relationships/user');
      // p9/07 R15: org_assignment is tree-scoped, so an unknown node is placed by 03 R24–R25 and
      // answered as any record's node outside the reach (02 R2's `reference` holds for user and profile)
      const node = await postAssignment(request, admin, user.id, unknown('org'), standard);
      const nodeCode = sliceBuilt('p9/07') ? 'orgNodeNotInReach' : 'reference';
      expectError(node, 400, nodeCode, '/data/relationships/orgNode');
      expectError(await postAssignment(request, admin, user.id, root, unknown('prf')), 400, 'reference', '/data/relationships/profile');
      expect(await assignmentsOf(request, user.id), 'nothing was written').toEqual([]);
    } finally {
      await retire(request, [user.id]);
    }
  });

  test('a portal user holds assignments', async ({ request }) => {
    // R5: userType is orthogonal to the tree
    const types = shapeTypes('asg3');
    await createShapeTypes(request, admin, types);
    const root = await ownRootNodeId(request, admin);
    const reseller = await createNode(request, admin, `reseller ${RUN}`, types.reseller, root);
    const customer = await createNode(request, admin, `customer ${RUN}`, types.customer, reseller);
    const portal = await profileIdOf(request, 'Portal User');
    const user = await createUser(request, null, 'PORTAL');
    try {
      await assign(request, user.id, reseller, portal);
      await assign(request, user.id, customer, portal);
      const nodes = (await assignmentsOf(request, user.id)).map((row) => relatedId(row, 'orgNode')).sort();
      expect(nodes).toEqual([reseller, customer].sort());
    } finally {
      await retire(request, [user.id]);
      await cleanUp(request, admin, [customer, reseller], shapeTypeNames(types));
    }
  });

  test('a node an assignment names is not deleted', async ({ request }) => {
    // R6: 409 IN_USE naming the assignment; deleting the assignment frees the node
    const types = shapeTypes('asg4');
    await createShapeTypes(request, admin, types);
    const root = await ownRootNodeId(request, admin);
    const reseller = await createNode(request, admin, `reseller ${RUN}`, types.reseller, root);
    const standard = await profileIdOf(request, 'Standard User');
    const user = await createUser(request, null);
    let deleted = false;
    try {
      const id = await assign(request, user.id, reseller, standard);
      const refused = await deleteNode(request, admin, reseller);
      const error = expectError(refused, 409, 'IN_USE');
      expect(error.meta?.dependants).toContainEqual({ type: ASSIGNMENTS, key: id, path: '/orgNode' });
      expectStatus(await deleteAssignment(request, id), 204);
      expectStatus(await deleteNode(request, admin, reseller), 204);
      deleted = true;
    } finally {
      await retire(request, [user.id]);
      await cleanUp(request, admin, deleted ? [] : [reseller], shapeTypeNames(types));
    }
  });

  test('a member neither writes nor lists assignments', async ({ request }) => {
    // R7: writes need MANAGE_USERS or MODIFY_ALL_DATA; reads need what reading users needs
    test.skip(member === null, 'needs MEMBER_TOKEN');
    const root = await ownRootNodeId(request, admin);
    const standard = await profileIdOf(request, 'Standard User');
    const user = await createUser(request, null);
    try {
      const written = await call(request, member!, 'POST', `/api/${ASSIGNMENTS}`, assignmentDocument(user.id, root, standard));
      expect(written.status, JSON.stringify(written.body)).toBe(403);
      const listed = await call(request, member!, 'GET', `/api/${ASSIGNMENTS}`);
      expect(listed.status, JSON.stringify(listed.body)).toBe(403);
      expect(await assignmentsOf(request, user.id), 'nothing was written').toEqual([]);
    } finally {
      await retire(request, [user.id]);
    }
  });

  test("another tenant's user, node or profile is not a reference", async ({ request }) => {
    // R10
    test.skip(tenantB === null, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN');
    const rootA = await ownRootNodeId(request, admin);
    const rootB = await ownRootNodeId(request, tenantB!);
    const standardA = await profileIdOf(request, 'Standard User');
    const profilesB = await call(request, tenantB!, 'GET', `/api/profiles?filter[name][eq]=${encodeURIComponent('Standard User')}`);
    expectStatus(profilesB, 200);
    const standardB = String((profilesB.body.data as Array<{ id: string }>)[0].id);
    const userA = await createUser(request, 'Standard User');
    try {
      expectError(await postAssignment(request, tenantB!, userA.id, rootB, standardB), 400, 'reference', '/data/relationships/user');
      const meB = await call(request, tenantB!, 'GET', '/api/me');
      expectStatus(meB, 200);
      const userB = String((meB.body.data as { id: string }).id);
      // p9/07 R15: tenant A's node is outside B's reach, as in 'references are checked'
      const crossNode = sliceBuilt('p9/07') ? 'orgNodeNotInReach' : 'reference';
      expectError(await postAssignment(request, tenantB!, userB, rootA, standardB), 400, crossNode, '/data/relationships/orgNode');
      expectError(await postAssignment(request, tenantB!, userB, rootB, standardA), 400, 'reference', '/data/relationships/profile');
      const [rootAssignment] = await assignmentsOf(request, userA.id);
      const crossRead = await call(request, tenantB!, 'GET', `/api/${ASSIGNMENTS}/${rootAssignment.id}`);
      expect(crossRead.status, "tenant A's assignment is not found from B").toBe(404);
      const crossList = await call(request, tenantB!, 'GET', `/api/${ASSIGNMENTS}?filter[user][eq]=${userA.id}`);
      expectStatus(crossList, 200);
      expect(crossList.body.data).toEqual([]);
      expect(errorsOf(crossList)).toEqual([]);
    } finally {
      await retire(request, [userA.id]);
    }
  });
});
