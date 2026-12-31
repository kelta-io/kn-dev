/**
 * P9.07 — invitations to a node and the account actions of a node admin in kn-identity (spec:
 * kn-dev/specs/p9/07-delegated-node-admin.md → R2, R20, R21, R24–R26). Kelta Next suite,
 * black-box: the node admin bound at A (support/node-admin.ts). The mail itself is kn-identity's
 * DB tests' (R22); these cases check what the inviter sees.
 * Environment: support/org-tree.ts and support/sign-in.ts (OIDC_ISSUER, OIDC_CLIENT_ID and
 * OIDC_REDIRECT_URI required).
 */
import { test, expect } from '@playwright/test';

import { admin, call, checkHeadroom, expectError, expectStatus, resourceOf, resourcesOf, type Client } from '../support/org-tree';
import {
  buildAdminWorld,
  idsSeen,
  invite,
  relationshipOf,
  shapeOf,
  tearDownAdmin,
  uniqueEmail,
  usersWithEmail,
  type AdminWorld,
} from '../support/node-admin';
import { clientFor } from '../support/reach';
import { assign, assignmentsOf, claimId, issuer, issuerCall, newPerson, oidcClient, profileIdOf, SIGN_IN_WAIT } from '../support/sign-in';
import { forSlice } from '../support/slices';

const ORG_NODE_NOT_ENFORCED = 'ORG_NODE_NOT_ENFORCED';

test.describe('P9.07 invitations and account actions', forSlice('p9/07'), () => {
  test.skip(issuer === null || oidcClient === null, SIGN_IN_WAIT);

  let world: AdminWorld | undefined;
  const extraUsers: string[] = [];

  test.beforeAll(async ({ playwright, request }) => {
    test.setTimeout(240_000);
    await checkHeadroom(request);
    world = await buildAdminWorld(playwright, request, 'ni');
  });

  test.afterAll(async ({ request }) => {
    await tearDownAdmin(request, world, extraUsers);
  });

  function w(): AdminWorld {
    return world as AdminWorld;
  }

  /** A kn-identity admin command at `<issuer><path>` with `{type, attributes: {userId}}`. */
  function command(client: Client, path: string, type: string, userId: string) {
    return (request: Parameters<typeof call>[0]) => issuerCall(request, 'POST', path, client.token, { data: { type, attributes: { userId } } });
  }

  test('an invitation creates the user and the assignment', async ({ request }) => {
    // R20: a new email at A1: one user, one assignment (at A1, the given profile), no root
    // assignment, PENDING_ACTIVATION; the answer names both
    const email = uniqueEmail('ni');
    const answer = await invite(request, w().atA, email, w().tree.a1, w().profiles.member.id, { firstName: 'Invited', lastName: 'Person' });
    expectStatus(answer, 202);
    const sent = resourceOf(answer);
    expect(sent.type).toBe('org-node-invitations');
    const users = await usersWithEmail(request, email);
    expect(users.length, 'one user').toBe(1);
    const user = users[0];
    extraUsers.push(user.id);
    expect(relationshipOf(sent, 'user')).toBe(user.id);
    expect(user.attributes.status).toBe('PENDING_ACTIVATION');
    expect(user.attributes.firstName).toBe('Invited');
    const rows = await assignmentsOf(request, user.id);
    expect(rows.length, 'one assignment, and no root assignment').toBe(1);
    expect(rows[0].id).toBe(relationshipOf(sent, 'orgAssignment'));
    expect(relationshipOf(rows[0], 'orgNode')).toBe(w().tree.a1);
    expect(relationshipOf(rows[0], 'profile')).toBe(w().profiles.member.id);
    // The new user is in the inviter's directory, and owned by it (every assignment below A)
    expect(await idsSeen(request, w().atA, '/api/users')).toContain(user.id);
  });

  test('inviting an existing email answers the same and adds only an assignment', async ({ request }) => {
    // R21, README Q3: the outsider (only at B) is invited at A2 with other names. The answer has the
    // same shape as a new user's; the user's own names are kept; its B assignment is untouched and
    // stays out of the inviter's sight.
    const fresh = await invite(request, w().atA, uniqueEmail('ni'), w().tree.a2, w().profiles.member.id, { firstName: 'Fresh' });
    expectStatus(fresh, 202);
    extraUsers.push(relationshipOf(resourceOf(fresh), 'user') as string);
    const before = resourceOf(await call(request, admin, 'GET', `/api/users/${w().outsider.id}`));
    const existing = await invite(request, w().atA, w().outsider.email.toUpperCase(), w().tree.a2, w().profiles.member.id, {
      firstName: 'Overwritten',
      lastName: 'Never',
      userType: 'PORTAL',
    });
    expectStatus(existing, 202);
    expect(shapeOf(existing), 'the same answer either way').toEqual(shapeOf(fresh));
    expect(relationshipOf(resourceOf(existing), 'user')).toBe(w().outsider.id);
    const after = resourceOf(await call(request, admin, 'GET', `/api/users/${w().outsider.id}`));
    for (const name of ['firstName', 'lastName', 'userType', 'status']) {
      expect(after.attributes[name], `${name} is the person's own`).toEqual(before.attributes[name]);
    }
    const all = (await assignmentsOf(request, w().outsider.id)).map((row) => row.id);
    expect(all).toContain(w().outsiderAtB);
    expect(all.length).toBe(2);
    const seen = await idsSeen(request, w().atA, `/api/org-assignments?filter[user][eq]=${w().outsider.id}`);
    expect(seen, 'only the new assignment is visible to the inviter').toEqual([relationshipOf(resourceOf(existing), 'orgAssignment')]);
    // The outsider now holds an assignment outside A's subtree too, so A does not own it (R18)
    const reset = await command(w().atA, '/admin-password-resets', 'admin-password-resets', w().outsider.id)(request);
    expect(reset.status, 'not owned: answered as a missing target').toBe(404);
    expectStatus(await call(request, admin, 'DELETE', `/api/org-assignments/${seen[0]}`), 204);
  });

  test('an invitation is held to the ceiling and below the node', async ({ request }) => {
    // R20 (1): R6's ceiling, R3's below and R4's self; nothing is created
    const email = uniqueEmail('ni');
    const standard = await profileIdOf(request, 'Standard User');
    expectError(await invite(request, w().atA, email, w().tree.a1, standard), 403, 'PROFILE_NOT_ASSIGNABLE', '/data/relationships/profile');
    expectError(await invite(request, w().atA, email, w().tree.a1, w().profiles.over.id), 403, 'PROFILE_NOT_ASSIGNABLE', '/data/relationships/profile');
    expectError(await invite(request, w().atA, email, w().tree.a, w().profiles.member.id), 403, 'ORG_NODE_NOT_BELOW', '/data/relationships/orgNode');
    // R4 (reviewer bot B1): its own email, any case, is never a way to a second assignment
    expectError(await invite(request, w().atA, w().admin.email.toUpperCase(), w().tree.a1, w().profiles.member.id), 403, 'NODE_ADMIN_SELF');
    expect((await assignmentsOf(request, w().admin.id)).length, 'the admin still holds one assignment').toBe(1);
    for (const node of [w().tree.b, w().tree.root]) {
      expectError(await invite(request, w().atA, email, node, w().profiles.member.id), 400, 'orgNodeNotInReach', '/data/relationships/orgNode');
    }
    expect(await usersWithEmail(request, email), 'no user was created').toEqual([]);
  });

  test('account actions reach only owned users', async ({ request }) => {
    // R24, R25: the owned user (only at A1) is admitted; the shared user (A1 and B), the peer (at A)
    // and the outsider (B) are answered as missing targets, on the admin routes and on the
    // other-user branch of the per-user routes alike
    const token = w().atA.token;
    const reinvite = await command(w().atA, '/user-invitations', 'user-invitations', w().owned.id)(request);
    expect(reinvite.status, `owned: re-invited (${reinvite.code ?? ''})`).toBe(202);
    expect((await issuerCall(request, 'GET', `/mfa-factors?filter%5Buser%5D=${claimId(w().owned.id)}`, token)).status).toBe(200);
    // Reviewer bot N9: the owned user's other actions are admitted (a reset may still answer a
    // state refusal such as 400 or 409, never a refused or missing target)
    const ownedReset = await command(w().atA, '/admin-password-resets', 'admin-password-resets', w().owned.id)(request);
    expect([403, 404], `owned: reset admitted (${ownedReset.status} ${ownedReset.code ?? ''})`).not.toContain(ownedReset.status);
    const ownedOut = await issuerCall(request, 'POST', '/user-sign-outs', token, { data: { type: 'user-sign-outs', attributes: { userId: w().owned.id } } });
    expect(ownedOut.status, 'owned: signed out').toBe(201);
    for (const [label, user] of [
      ['shared', w().shared.id],
      ['peer', w().peer.id],
      ['outsider', w().outsider.id],
    ] as const) {
      for (const [path, type] of [
        ['/user-invitations', 'user-invitations'],
        ['/admin-password-resets', 'admin-password-resets'],
        ['/account-unlocks', 'account-unlocks'],
        ['/email-verifications', 'email-verifications'],
      ] as const) {
        const refused = await command(w().atA, path, type, user)(request);
        expect(refused.status, `${label}: ${path}`).toBe(404);
      }
      const signOut = await issuerCall(request, 'POST', '/user-sign-outs', token, { data: { type: 'user-sign-outs', attributes: { userId: user } } });
      expect(signOut.status, `${label}: sign-out`).toBe(404);
      expect((await issuerCall(request, 'GET', `/device-sessions?filter%5Buser%5D=${user}`, token)).status, `${label}: sessions`).toBe(404);
      // R25: a list answers as for an unknown user, an empty list. That a refused user's real
      // factors and links stay out is kn-identity's test (a seeded factor and link, reviewer bot B5)
      const factors = await issuerCall(request, 'GET', `/mfa-factors?filter%5Buser%5D=${claimId(user)}`, token);
      expect(factors.status, `${label}: factors`).toBe(200);
      expect(factors.data, `${label}: no factor is listed`).toEqual([]);
      const links = await issuerCall(request, 'GET', `/federated-identities?filter%5Buser%5D=${claimId(user)}`, token);
      expect(links.status, `${label}: federated identities`).toBe(200);
      expect(links.data, `${label}: no link is listed`).toEqual([]);
    }
    // The caller's own branch is unchanged (04 R2's `self`), its own email verification included
    // (R24 keeps the `own` branch first, reviewer bot S3)
    expect((await issuerCall(request, 'GET', `/mfa-factors?filter%5Buser%5D=${claimId(w().admin.id)}`, token)).status).toBe(200);
    expect((await issuerCall(request, 'GET', '/device-sessions', token)).status).toBe(200);
    const own = await command(w().atA, '/email-verifications', 'email-verifications', w().admin.id)(request);
    expect([403, 404], `own verification admitted (${own.status} ${own.code ?? ''})`).not.toContain(own.status);
  });

  test('claim links stay root-only', async ({ request }) => {
    // R26: even for an owned user
    const minted = await issuerCall(request, 'POST', '/claim-links', w().atA.token, { data: { type: 'claim-links', attributes: { userId: w().owned.id } } });
    expect(minted.status).toBe(403);
    expect(minted.code).toBe(ORG_NODE_NOT_ENFORCED);
  });

  test('a root admin bound at a node with a member profile is a member there', async ({ playwright, request }) => {
    // R2, C10: the person's root assignment is System Administrator, but bound at A with `member`
    // it holds no MANAGE_USERS: kn-identity's admission and core's routes judge the binding
    test.setTimeout(120_000);
    const person = await newPerson(playwright, request, 'System Administrator');
    extraUsers.push(person.id);
    const at = await assign(request, person.id, w().tree.a, w().profiles.member.id);
    const bound = await clientFor(playwright, request, person, at, 'root admin bound at A as a member');
    const reset = await command(bound, '/admin-password-resets', 'admin-password-resets', w().owned.id)(request);
    expect(reset.status, 'no MANAGE_USERS on the bound profile').toBe(403);
    const sessions = await issuerCall(request, 'GET', `/device-sessions?filter%5Buser%5D=${w().owned.id}`, bound.token);
    expect([403, 404]).toContain(sessions.status);
    expect((await invite(request, bound, uniqueEmail('ni'), w().tree.a1, w().profiles.member.id)).status).toBe(403);
    expect((await call(request, bound, 'GET', '/api/org-assignments')).status).toBe(403);
    expect(resourcesOf(await call(request, admin, 'GET', `/api/org-assignments?filter[user][eq]=${person.id}`)).length).toBe(2);
  });
});
