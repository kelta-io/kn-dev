/**
 * P9.07 — delegated node administration: the ceiling, nodes, assignments, the directory, owned
 * users, tokens, branding and the node-admin area (spec: kn-dev/specs/p9/07-delegated-node-admin.md
 * → R1, R3–R19, R27–R35). Kelta Next suite, black-box: a node admin bound at A (support/node-admin.ts)
 * against what tenant A's admin (a root binding) set up. Every grant case has its negative: a
 * sibling subtree, the ancestors, the binding node itself and the admin's own user.
 * Environment: support/org-tree.ts and support/sign-in.ts (OIDC_ISSUER, OIDC_CLIENT_ID and
 * OIDC_REDIRECT_URI required).
 */
import { test, expect } from '@playwright/test';

import { admin, call, checkHeadroom, deleteNode, errorsOf, expectError, expectStatus, resourceOf, resourcesOf, RUN } from '../support/org-tree';
import {
  ASSIGNABLE,
  buildAdminWorld,
  grantSystem,
  idsSeen,
  invite,
  patchAssignmentAs,
  patchUserAs,
  postAssignmentAs,
  revokeSystem,
  setAssignable,
  tearDownAdmin,
  uniqueEmail,
  type AdminWorld,
} from '../support/node-admin';
import { clientFor } from '../support/reach';
import { assign, issuer, newPerson, oidcClient, profileIdOf, SIGN_IN_WAIT } from '../support/sign-in';
import { forSlice } from '../support/slices';

test.describe('P9.07 node administration', forSlice('p9/07'), () => {
  test.skip(issuer === null || oidcClient === null, SIGN_IN_WAIT);

  let world: AdminWorld | undefined;
  const extraUsers: string[] = [];
  const extraNodes: string[] = [];

  test.beforeAll(async ({ playwright, request }) => {
    test.setTimeout(240_000);
    await checkHeadroom(request);
    world = await buildAdminWorld(playwright, request, 'na');
  });

  test.afterAll(async ({ request }) => {
    await tearDownAdmin(request, world, extraUsers, extraNodes);
  });

  function w(): AdminWorld {
    return world as AdminWorld;
  }

  // ---------------------------------------------------------------------------------------------
  // Reads: the directory, nodes and assignments
  // ---------------------------------------------------------------------------------------------

  test('the directory lists only users with an assignment in reach', async ({ request }) => {
    // R16: owned (A1), shared (A1 and B), peer (A) and the admin itself (A); not the outsider (B only)
    const seen = await idsSeen(request, w().atA, '/api/users');
    for (const user of [w().owned.id, w().shared.id, w().peer.id, w().admin.id]) {
      expect(seen, `${user} is in the directory`).toContain(user);
    }
    expect(seen, 'the outsider is not').not.toContain(w().outsider.id);
    expectError(await call(request, w().atA, 'GET', `/api/users/${w().outsider.id}`), 404, 'NOT_FOUND');
    // A filter cannot reach past the directory either
    expect(await idsSeen(request, w().atA, `/api/users?filter[email][eq]=${encodeURIComponent(w().outsider.email)}`)).toEqual([]);
  });

  test('the directory hides what reveals other assignments', async ({ request }) => {
    // R17: no profileId (the root assignment), managerId, lastLoginAt or loginCount; only the
    // shared user's assignment at A1 is listed, never the one at B or at the root
    const got = await call(request, w().atA, 'GET', `/api/users/${w().shared.id}`);
    expectStatus(got, 200);
    const user = resourceOf(got);
    for (const hidden of ['lastLoginAt', 'loginCount', 'retiredAt', 'signupPendingUntil']) {
      expect(Object.keys(user.attributes), `${hidden} is not served`).not.toContain(hidden);
    }
    for (const hidden of ['profileId', 'managerId']) {
      expect(Object.keys(user.relationships ?? {}), `${hidden} is not served`).not.toContain(hidden);
    }
    expect(user.attributes.email).toBe(w().shared.email);
    const rows = await idsSeen(request, w().atA, `/api/org-assignments?filter[user][eq]=${w().shared.id}`);
    expect(rows, 'only the assignment in reach').toEqual([w().sharedAtA1]);
    expectError(await call(request, w().atA, 'GET', `/api/org-assignments/${w().sharedAtB}`), 404, 'NOT_FOUND');
    // As on a hidden field (spec p2/24, kn-core docs/query.md → request order 7): 403, ahead of
    // the grammar's 400
    const sorted = await call(request, w().atA, 'GET', '/api/users?sort=lastLoginAt');
    expect(sorted.status, 'a sort on a hidden field is refused').toBe(403);
  });

  test('a sibling subtree and the ancestors are invisible', async ({ request }) => {
    // R10: A sees A, A1 and A2; not B and not the root
    const nodes = await idsSeen(request, w().atA, '/api/org-nodes');
    expect(nodes.sort()).toEqual([w().tree.a, w().tree.a1, w().tree.a2].sort());
    expectError(await call(request, w().atA, 'GET', `/api/org-nodes/${w().tree.b}`), 404, 'NOT_FOUND');
    expectError(await call(request, w().atA, 'GET', `/api/org-nodes/${w().tree.root}`), 404, 'NOT_FOUND');
    // R14: assignments at B, and the shared user's root assignment, are not listed
    const assignments = await idsSeen(request, w().atA, '/api/org-assignments');
    expect(assignments).toContain(w().ownedAtA1);
    expect(assignments).toContain(w().peerAtA);
    expect(assignments).not.toContain(w().outsiderAtB);
    expect(assignments).not.toContain(w().sharedAtB);
    for (const row of resourcesOf(await call(request, w().atA, 'GET', '/api/org-assignments?page[size]=200'))) {
      expect(row.relationships?.orgNode?.data?.id, 'no assignment at the root').not.toBe(w().tree.root);
    }
  });

  // ---------------------------------------------------------------------------------------------
  // Assignments and the ceiling
  // ---------------------------------------------------------------------------------------------

  test('assigns a listed profile below its node', async ({ request }) => {
    // R6, R15: member at A2 for the owned user, then a suspend, then a delete
    const created = await postAssignmentAs(request, w().atA, w().owned.id, w().tree.a2, w().profiles.member.id);
    expectStatus(created, 201);
    const id = resourceOf(created).id;
    expectStatus(await patchAssignmentAs(request, w().atA, id, { status: 'SUSPENDED' }), 200);
    expectStatus(await call(request, w().atA, 'DELETE', `/api/org-assignments/${id}`), 204);
  });

  test('refuses a profile outside the ceiling', async ({ request }) => {
    // R6 (a): Standard User is not listed; (b): `over` is listed but holds MODIFY_ALL_DATA, which
    // the admin's profile lacks. Nothing is written.
    const standard = await profileIdOf(request, 'Standard User');
    const notListed = expectError(
      await postAssignmentAs(request, w().atA, w().owned.id, w().tree.a2, standard),
      403,
      'PROFILE_NOT_ASSIGNABLE',
      '/data/relationships/profile',
    );
    expect(notListed.meta?.reason).toBe('not-listed');
    const exceeds = expectError(
      await postAssignmentAs(request, w().atA, w().owned.id, w().tree.a2, w().profiles.over.id),
      403,
      'PROFILE_NOT_ASSIGNABLE',
      '/data/relationships/profile',
    );
    expect(exceeds.meta?.reason).toBe('exceeds-permissions');
    expect(exceeds.meta?.permissions).toEqual(['MODIFY_ALL_DATA']);
    // The same bound on a profile change
    expectError(await patchAssignmentAs(request, w().atA, w().ownedAtA1, {}, w().profiles.over.id), 403, 'PROFILE_NOT_ASSIGNABLE');
    const rows = await idsSeen(request, admin, `/api/org-assignments?filter[user][eq]=${w().owned.id}`);
    expect(rows, 'nothing was written').toEqual([w().ownedAtA1]);
  });

  test('the ceiling is judged at each grant', async ({ request }) => {
    // R6, R7: `member` gains a permission the admin's profile lacks: the next grant is refused, the
    // existing assignment stays; once the grant is gone the same request passes.
    const grant = await grantSystem(request, w().profiles.member.id, 'MODIFY_ALL_DATA');
    try {
      expectError(await postAssignmentAs(request, w().atA, w().owned.id, w().tree.a2, w().profiles.member.id), 403, 'PROFILE_NOT_ASSIGNABLE');
      expectStatus(await call(request, admin, 'GET', `/api/org-assignments/${w().ownedAtA1}`), 200);
    } finally {
      await revokeSystem(request, grant);
    }
    // The tenant's authorization converges after the revoke (a 503 meanwhile, reviewer bot N7)
    let created = await postAssignmentAs(request, w().atA, w().owned.id, w().tree.a2, w().profiles.member.id);
    for (let attempt = 0; attempt < 20 && (created.status === 503 || created.status === 403); attempt += 1) {
      await new Promise((resolve) => setTimeout(resolve, 500));
      created = await postAssignmentAs(request, w().atA, w().owned.id, w().tree.a2, w().profiles.member.id);
    }
    expectStatus(created, 201);
    expectStatus(await call(request, w().atA, 'DELETE', `/api/org-assignments/${resourceOf(created).id}`), 204);
  });

  test('never at or above its own node', async ({ request }) => {
    // R3: the binding node itself is ORG_NODE_NOT_BELOW; the root and B are not in reach
    expectError(
      await postAssignmentAs(request, w().atA, w().owned.id, w().tree.a, w().profiles.member.id),
      403,
      'ORG_NODE_NOT_BELOW',
      '/data/relationships/orgNode',
    );
    expectError(await patchAssignmentAs(request, w().atA, w().peerAtA, { status: 'SUSPENDED' }), 403, 'ORG_NODE_NOT_BELOW');
    expectError(await call(request, w().atA, 'DELETE', `/api/org-assignments/${w().peerAtA}`), 403, 'ORG_NODE_NOT_BELOW');
    for (const node of [w().tree.root, w().tree.b]) {
      expectError(
        await postAssignmentAs(request, w().atA, w().owned.id, node, w().profiles.member.id),
        400,
        'orgNodeNotInReach',
        '/data/relationships/orgNode',
      );
    }
    // A sibling's assignment is not found, to change or to delete
    expectError(await patchAssignmentAs(request, w().atA, w().outsiderAtB, { status: 'SUSPENDED' }), 404, 'NOT_FOUND');
    expectError(await call(request, w().atA, 'DELETE', `/api/org-assignments/${w().outsiderAtB}`), 404, 'NOT_FOUND');
    expectStatus(await call(request, admin, 'GET', `/api/org-assignments/${w().peerAtA}`), 200);
  });

  test('its own user and assignments are read-only to it', async ({ request }) => {
    // R4: its own assignment is readable; every write of it, and any assignment of its own user
    // (even below), is NODE_ADMIN_SELF
    expectStatus(await call(request, w().atA, 'GET', `/api/org-assignments/${w().adminAtA}`), 200);
    expectError(await patchAssignmentAs(request, w().atA, w().adminAtA, { status: 'SUSPENDED' }), 403, 'NODE_ADMIN_SELF');
    expectError(await call(request, w().atA, 'DELETE', `/api/org-assignments/${w().adminAtA}`), 403, 'NODE_ADMIN_SELF');
    expectError(await postAssignmentAs(request, w().atA, w().admin.id, w().tree.a1, w().profiles.member.id), 403, 'NODE_ADMIN_SELF');
    expectError(await patchUserAs(request, w().atA, w().admin.id, { firstName: 'Self' }), 403, 'NODE_ADMIN_SELF');
  });

  test('a user outside the directory is not a reference', async ({ request }) => {
    // R15, R16: the outsider is answered as an unknown id
    expectError(
      await postAssignmentAs(request, w().atA, w().outsider.id, w().tree.a1, w().profiles.member.id),
      400,
      'reference',
      '/data/relationships/user',
    );
  });

  test('assignable profiles are the caller\'s ceiling', async ({ request }) => {
    // R8: `member` passes; `over` is listed but exceeds the admin's permissions; no grant is served
    const got = await call(request, w().atA, 'GET', `/api/${ASSIGNABLE}`);
    expectStatus(got, 200);
    const rows = resourcesOf(got);
    expect(rows.map((row) => row.id)).toEqual([w().profiles.member.id]);
    expect(Object.keys(rows[0].attributes).sort()).toEqual(['description', 'name']);
    // The root binding has no ceiling: Standard User is assignable there
    const standard = await profileIdOf(request, 'Standard User');
    expect(resourcesOf(await call(request, admin, 'GET', `/api/${ASSIGNABLE}?page[size]=200`)).map((row) => row.id)).toContain(standard);
  });

  test('assignableProfiles names profiles by key', async ({ request }) => {
    // R5: an unknown name is refused; a listed profile cannot be deleted (the service-profile
    // refusal is kn-core's DB test)
    const unknown = await setAssignable(request, w().profiles.nodeAdmin.id, [w().profiles.member.name, `Acc p907 nobody ${RUN}`]);
    expect(unknown.status, JSON.stringify(unknown.body)).toBe(400);
    expect(errorsOf(unknown).some((error) => error.source?.pointer?.startsWith('/data/attributes/assignableProfiles') ?? false)).toBe(true);
    // `over` is listed but held by no assignment, so the 409 is the list's (reviewer bot S11)
    const inUse = expectError(await call(request, admin, 'DELETE', `/api/profiles/${w().profiles.over.id}`), 409, 'IN_USE');
    expect(JSON.stringify(inUse.meta ?? {}), 'the dependant is the listing profile').toContain('profiles');
    const kept = await call(request, admin, 'GET', `/api/profiles/${w().profiles.nodeAdmin.id}`);
    expect(resourceOf(kept).attributes.assignableProfiles).toEqual([w().profiles.member.name, w().profiles.over.name].sort());
  });

  // ---------------------------------------------------------------------------------------------
  // Nodes
  // ---------------------------------------------------------------------------------------------

  test('child nodes are managed strictly below', async ({ request }) => {
    // R11: create under A and under A1, rename, move within reach, delete
    const nodeBody = (name: string, type: string, parent: string, attributes: Record<string, unknown> = {}) => ({
      data: {
        type: 'org-nodes',
        // `nodeType` is the type's name, an attribute (spec p9/01)
        attributes: { name, nodeType: type, ...attributes },
        relationships: { parent: { data: { type: 'org-nodes', id: parent } } },
      },
    });
    const types = await call(request, w().atA, 'GET', '/api/org-node-types?page[size]=200');
    expectStatus(types, 200);
    const typeId = (name: string) => {
      const row = resourcesOf(types).find((t) => t.attributes.name === name);
      expect(row, `type ${name} is readable`).toBeDefined();
      return name;
    };
    const customer = await call(request, w().atA, 'POST', '/api/org-nodes', nodeBody(`A3 ${RUN}`, typeId(w().shape.customer), w().tree.a));
    expectStatus(customer, 201);
    const a3 = resourceOf(customer).id;
    extraNodes.push(a3);
    const dept = await call(request, w().atA, 'POST', '/api/org-nodes', nodeBody(`A1-d ${RUN}`, typeId(w().shape.department), w().tree.a1));
    expectStatus(dept, 201);
    const a1d = resourceOf(dept).id;
    extraNodes.unshift(a1d);
    expectStatus(
      await call(request, w().atA, 'PATCH', `/api/org-nodes/${a1d}`, { data: { type: 'org-nodes', id: a1d, attributes: { name: `A1-dept ${RUN}` } } }),
      200,
    );
    // R11: the binding node itself is not below; B is not in reach, as a parent or as a target
    expectError(
      await call(request, w().atA, 'PATCH', `/api/org-nodes/${w().tree.a}`, { data: { type: 'org-nodes', id: w().tree.a, attributes: { name: 'renamed' } } }),
      403,
      'ORG_NODE_NOT_BELOW',
    );
    expectError(await deleteNode(request, w().atA, w().tree.a), 403, 'ORG_NODE_NOT_BELOW');
    expectError(
      await call(request, w().atA, 'POST', '/api/org-nodes', nodeBody(`under B ${RUN}`, typeId(w().shape.customer), w().tree.b)),
      400,
      'orgNodeNotInReach',
      '/data/relationships/parent',
    );
    expectError(
      await call(request, w().atA, 'POST', '/api/org-nodes', nodeBody(`under root ${RUN}`, typeId(w().shape.customer), w().tree.root)),
      400,
      'orgNodeNotInReach',
      '/data/relationships/parent',
    );
    for (const parent of [w().tree.b, w().tree.root]) {
      expectError(
        await call(request, w().atA, 'PATCH', `/api/org-nodes/${a3}`, {
          data: { type: 'org-nodes', id: a3, relationships: { parent: { data: { type: 'org-nodes', id: parent } } } },
        }),
        400,
        'orgNodeNotInReach',
        '/data/relationships/parent',
      );
    }
    expectError(
      await call(request, w().atA, 'PATCH', `/api/org-nodes/${a3}`, {
        data: { type: 'org-nodes', id: a3, relationships: { parent: { data: { type: 'org-nodes', id: w().tree.b } } } },
      }),
      400,
      'orgNodeNotInReach',
      '/data/relationships/parent',
    );
    expectError(
      await call(request, w().atA, 'PATCH', `/api/org-nodes/${w().tree.b}`, { data: { type: 'org-nodes', id: w().tree.b, attributes: { name: 'x' } } }),
      404,
      'NOT_FOUND',
    );
    // R12: externalKey is the provider's
    expectError(
      await call(request, w().atA, 'PATCH', `/api/org-nodes/${a3}`, { data: { type: 'org-nodes', id: a3, attributes: { externalKey: `ext-${RUN}` } } }),
      403,
      'FORBIDDEN',
      '/data/attributes/externalKey',
    );
    expectStatus(await deleteNode(request, w().atA, a1d), 204);
    extraNodes.splice(extraNodes.indexOf(a1d), 1);
  });

  test('node types are readable, not writable', async ({ request }) => {
    // R13
    expectStatus(await call(request, w().atA, 'GET', '/api/org-node-types'), 200);
    const write = await call(request, w().atA, 'POST', '/api/org-node-types', {
      data: { type: 'org-node-types', attributes: { name: `na-type-${RUN}`, displayName: 'x', allowedParents: [w().shape.customer] } },
    });
    expectError(write, 403, 'ORG_NODE_NOT_ENFORCED');
  });

  // ---------------------------------------------------------------------------------------------
  // Users
  // ---------------------------------------------------------------------------------------------

  test('only owned users\' accounts are changed', async ({ request }) => {
    // R18, R19: the owned user's names and status; never its email; the shared user and the peer
    // are in the directory but not owned
    expectStatus(await patchUserAs(request, w().atA, w().owned.id, { firstName: 'Renamed', locale: 'en-GB' }), 200);
    expectStatus(await patchUserAs(request, w().atA, w().owned.id, { status: 'INACTIVE' }), 200);
    expectStatus(await patchUserAs(request, w().atA, w().owned.id, { status: 'ACTIVE' }), 200);
    const email = expectError(await patchUserAs(request, w().atA, w().owned.id, { email: uniqueEmail('na') }), 403, 'FORBIDDEN', '/data/attributes/email');
    expect(email.meta?.reason).toBe('nodeAdmin');
    expectError(await patchUserAs(request, w().atA, w().owned.id, { status: 'LOCKED' }), 403, 'FORBIDDEN', '/data/attributes/status');
    expectError(await patchUserAs(request, w().atA, w().shared.id, { firstName: 'Nope' }), 403, 'USER_NOT_OWNED');
    expectError(await patchUserAs(request, w().atA, w().peer.id, { firstName: 'Nope' }), 403, 'USER_NOT_OWNED');
    expectError(await patchUserAs(request, w().atA, w().outsider.id, { firstName: 'Nope' }), 404, 'NOT_FOUND');
    const shared = resourceOf(await call(request, admin, 'GET', `/api/users/${w().shared.id}`));
    expect(shared.attributes.firstName, 'the shared user is unchanged').not.toBe('Nope');
  });

  test('users are added only by invitation', async ({ request }) => {
    // R19, R33: POST /api/users and the generic sub-resources stay root-only
    const created = await call(request, w().atA, 'POST', '/api/users', {
      data: { type: 'users', attributes: { email: uniqueEmail('na'), firstName: 'X', lastName: 'Y', userType: 'INTERNAL' } },
    });
    expectError(created, 403, 'ORG_NODE_NOT_ENFORCED');
  });

  test('the generic routes stay closed to a node admin', async ({ request }) => {
    // R33: a user's history and an aggregate of assignments are not node-admin operations
    expectError(await call(request, w().atA, 'GET', `/api/users/${w().owned.id}/_history`), 403, 'ORG_NODE_NOT_ENFORCED');
    expectError(await call(request, w().atA, 'GET', '/api/org-assignments/_aggregate?groupBy=status'), 403, 'ORG_NODE_NOT_ENFORCED');
  });

  test('a member at a node does not administer', async ({ playwright, request }) => {
    // R1: a member's binding lists no assignments and invites no one
    test.setTimeout(180_000);
    const person = await newPerson(playwright, request, null);
    extraUsers.push(person.id);
    const at = await assign(request, person.id, w().tree.a1, w().profiles.member.id);
    const member = await clientFor(playwright, request, person, at, 'member at A1');
    expect((await call(request, member, 'GET', '/api/org-assignments')).status).toBe(403);
    expect((await invite(request, member, uniqueEmail('na'), w().tree.a1, w().profiles.member.id)).status).toBe(403);
    expect((await call(request, member, 'GET', `/api/${ASSIGNABLE}`)).status).toBe(403);
    // R1: MODIFY_ALL_DATA (the `over` profile) at A is a records permission only (reviewer bot S11)
    const atOver = await assign(request, person.id, w().tree.a, w().profiles.over.id);
    const over = await clientFor(playwright, request, person, atOver, 'MODIFY_ALL_DATA at A');
    expect((await call(request, over, 'GET', '/api/org-assignments')).status).toBe(403);
    expect((await postAssignmentAs(request, over, w().owned.id, w().tree.a2, w().profiles.member.id)).status).toBe(403);
    expect((await patchUserAs(request, over, w().owned.id, { firstName: 'Nope' })).status).toBe(403);
    expect((await invite(request, over, uniqueEmail('na'), w().tree.a1, w().profiles.member.id)).status).toBe(403);
  });

  // ---------------------------------------------------------------------------------------------
  // Tokens
  // ---------------------------------------------------------------------------------------------

  test('tokens below are listed and revoked, never minted', async ({ request }) => {
    // R27: the root admin mints a PAT for the owned user (bound at A1) and one for the shared user
    // (bound at B); the node admin sees and revokes the first, never sees the second, mints none
    const mint = async (userId: string, assignment: string) => {
      const minted = await call(request, admin, 'POST', `/api/admin/users/${userId}/tokens`, {
        data: {
          type: 'personal-access-tokens',
          attributes: { name: `acc-p907-${RUN}`, expiresAt: new Date(Date.now() + 86_400_000).toISOString() },
          relationships: { orgAssignment: { data: { type: 'org-assignments', id: assignment } } },
        },
      });
      expectStatus(minted, 201);
      return resourceOf(minted).id;
    };
    const below = await mint(w().owned.id, w().ownedAtA1);
    const elsewhere = await mint(w().shared.id, w().sharedAtB);
    expect(await idsSeen(request, w().atA, `/api/admin/users/${w().owned.id}/tokens`, true)).toContain(below);
    expect(await idsSeen(request, w().atA, `/api/admin/users/${w().shared.id}/tokens`, true)).not.toContain(elsewhere);
    expectError(await call(request, w().atA, 'DELETE', `/api/admin/users/${w().shared.id}/tokens/${elsewhere}`), 404, 'NOT_FOUND');
    // A user outside the directory is not found (reviewer bot S11)
    expectError(await call(request, w().atA, 'GET', `/api/admin/users/${w().outsider.id}/tokens`), 404, 'NOT_FOUND');
    expectStatus(await call(request, w().atA, 'DELETE', `/api/admin/users/${w().owned.id}/tokens/${below}`), 204);
    const minted = await call(request, w().atA, 'POST', `/api/admin/users/${w().owned.id}/tokens`, {
      data: { type: 'personal-access-tokens', attributes: { name: 'nope', expiresAt: new Date(Date.now() + 86_400_000).toISOString() } },
    });
    expectError(minted, 403, 'ORG_NODE_NOT_ENFORCED');
    expectStatus(await call(request, admin, 'DELETE', `/api/admin/users/${w().shared.id}/tokens/${elsewhere}`), 204);
  });

  // ---------------------------------------------------------------------------------------------
  // Branding and the area
  // ---------------------------------------------------------------------------------------------

  // R28–R30 build on slice p9/08's org-node setting scope, which is not built yet.
  test('brands its own node and below, marked keys only', forSlice('p9/08'), async ({ request }) => {
    // R28, R29: ui.brand.name at A (the binding node: R3's one exception) and at A1; not at B, not
    // at the tenant scope, and never notify.from.name (unmarked, §5 Q5)
    const value = (key: string, node: string | null, v: unknown, scope = 'org-node') => ({
      data: {
        type: 'setting-values',
        attributes: { key, scope, value: v },
        relationships: node === null ? {} : { orgNodeId: { data: { type: 'org-nodes', id: node } } },
      },
    });
    const ids: string[] = [];
    try {
      for (const node of [w().tree.a, w().tree.a1]) {
        const created = await call(request, w().atA, 'POST', '/api/admin/setting-values', value('ui.brand.name', node, `Brand ${RUN}`));
        expectStatus(created, 201);
        ids.push(resourceOf(created).id);
      }
      expectError(
        await call(request, w().atA, 'POST', '/api/admin/setting-values', value('ui.brand.name', w().tree.b, 'x')),
        400,
        'orgNodeNotInReach',
        '/data/relationships/orgNodeId',
      );
      expectError(
        await call(request, w().atA, 'POST', '/api/admin/setting-values', value('ui.brand.name', w().tree.root, 'x')),
        400,
        'orgNodeNotInReach',
        '/data/relationships/orgNodeId',
      );
      expect((await call(request, w().atA, 'POST', '/api/admin/setting-values', value('ui.brand.name', null, 'x', 'tenant'))).status).toBe(403);
      expect((await call(request, w().atA, 'POST', '/api/admin/setting-values', value('notify.from.name', w().tree.a1, 'Security team'))).status).toBe(403);
      // R30: the choices of a reference key are names, and only those the provider placed at the
      // node (none here: no `ui.theme.choices` value at A1 or above it)
      const choices = await call(request, w().atA, 'GET', `/api/setting-choices?filter[key]=ui.theme.active&filter[orgNode]=${w().tree.a1}`);
      expectStatus(choices, 200);
      expect(resourcesOf(choices), 'no theme is offered until the provider places one').toEqual([]);
      expectError(
        await call(request, w().atA, 'GET', `/api/setting-choices?filter[key]=ui.theme.active&filter[orgNode]=${w().tree.b}`),
        400,
        'orgNodeNotInReach',
      );
    } finally {
      for (const id of ids) {
        const result = await call(request, admin, 'DELETE', `/api/admin/setting-values/${id}`);
        expect([204, 404]).toContain(result.status);
      }
    }
  });

  test('the manifest shows the node-admin area at a node', async ({ request }) => {
    // R34, R35: at A the setup routes are the core.org.* ones only; the root sees both
    const atNode = JSON.stringify((await call(request, w().atA, 'GET', '/api/ui/manifest')).body);
    expect(atNode).toContain('"core.org.people"');
    expect(atNode).toContain('"core.org.nodes"');
    expect(atNode, 'a root-only setup page is not offered at a node').not.toContain('"core.users"');
    const atRoot = JSON.stringify((await call(request, admin, 'GET', '/api/ui/manifest')).body);
    expect(atRoot).toContain('"core.users"');
    expect(atRoot).toContain('"core.org.people"');
  });

  test('the root binding is unchanged', async ({ request }) => {
    // R1, R6 (a root binding has no ceiling), 04 R19: the root admin assigns Standard User at A
    // and sees the outsider
    const standard = await profileIdOf(request, 'Standard User');
    const created = await postAssignmentAs(request, admin, w().outsider.id, w().tree.a2, standard);
    expectStatus(created, 201);
    expectStatus(await call(request, admin, 'DELETE', `/api/org-assignments/${resourceOf(created).id}`), 204);
    expectStatus(await call(request, admin, 'GET', `/api/users/${w().outsider.id}`), 200);
  });
});
