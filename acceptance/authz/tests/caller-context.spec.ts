/** P2.25 draft executable contract. Not implemented or runtime evidence. See specs/p2/25-owner-scope-caller-guest.md. */
import { expect, test } from '@playwright/test';
import {
  ALL, admin, call, expectError, grantSystem, list, post, profileId, resourceOf, resourcesOf, show, userOn,
} from '../support/authz';
import { cleanUp, ownedCollection, portalOn, profileWith } from '../support/owner';
import { forSlice } from '../support/slices';

test.describe('caller context draft', forSlice('p2/25'), () => {
  test('a portal PAT is scoped under PORTAL and an internal member is not', async ({ playwright, request }) => {
    const collection = await ownedCollection(request, 'PORTAL');
    const profile = await profileWith(request, collection, ALL);
    const member = await userOn(playwright, request, profile, 'internal member');
    const portal = await portalOn(request, profile);
    try {
      const internalRow = await post(request, member.client, collection.name, { title: 'internal' });
      const portalRow = await post(request, portal.client, collection.name, { title: 'portal' });
      expect([internalRow.status, portalRow.status]).toEqual([201, 201]);
      const seenByPortal = await call(request, portal.client, 'GET', `/api/${collection.name}`);
      expect(resourcesOf(seenByPortal).map((row) => row.id)).toEqual([resourceOf(portalRow).id]);
      const seenByMember = await call(request, member.client, 'GET', `/api/${collection.name}`);
      expect(resourcesOf(seenByMember)).toHaveLength(2);
    } finally {
      await cleanUp(request, { users: [member.userId, portal.userId], collections: [collection], profiles: [profile] });
    }
  });

  test('a portal caller with VIEW_ALL_DATA stays scoped', async ({ request }) => {
    const collection = await ownedCollection(request, 'ALL');
    const profile = await profileWith(request, collection, ALL);
    const portal = await portalOn(request, profile);
    try {
      await grantSystem(request, profile, 'VIEW_ALL_DATA');
      const row = await post(request, admin, collection.name, { title: 'of admin' });
      expect(row.status, show(row)).toBe(201);
      const read = await call(request, portal.client, 'GET', `/api/${collection.name}/${resourceOf(row).id}`);
      expectError(read, 404, 'NOT_FOUND');
    } finally {
      await cleanUp(request, { users: [portal.userId], collections: [collection], profiles: [profile] });
    }
  });

  test('a portal PAT is refused admin routes', async ({ request }) => {
    const portal = await portalOn(request, await profileId(request, 'Portal User'));
    try {
      const refused = await call(request, portal.client, 'GET', '/api/admin/settings');
      expect(refused.status, show(refused)).toBe(403);
    } finally { await cleanUp(request, { users: [portal.userId] }); }
  });

  test('Portal User holds API access and no collection', async ({ request }) => {
    const profile = await profileId(request, 'Portal User');
    const grants = await list(request, admin, 'profile-system-permissions', { profileId: profile });
    expect(grants.map((grant) => grant.attributes.permissionName)).toEqual(['API_ACCESS']);
    const objects = await list(request, admin, 'profile-object-permissions', { profileId: profile });
    expect(objects).toHaveLength(0);
  });

  test('a portal PAT reads no system collection', async ({ request }) => {
    const portal = await portalOn(request, await profileId(request, 'Portal User'));
    try {
      for (const system of ['collections', 'fields', 'profiles', 'permissions', 'components']) {
        const reply = await call(request, portal.client, 'GET', `/api/${system}`);
        expect(reply.status, `${system}: ${show(reply)}`).toBe(403);
      }
    } finally { await cleanUp(request, { users: [portal.userId] }); }
  });
});
