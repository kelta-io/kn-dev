/**
 * P1.06 — the read-only system collections this slice adds to Phase 1 (spec:
 * kn-dev/specs/p1/06-tenants-users-me.md, X1, C10, C17, C25; review 2026-11-01, findings 5
 * and 13).
 *
 * Kelta Next suite (spec 03 Q22). Spec 03's cases of the same name
 * (`tenants` and the other system collections) join this file when slice 03's Kelta Next suite
 * lands here. Status: not yet run; every case waits for 06 / 08 / 09a / 10
 * (gateOnTenancySlices). Environment: see ../support/tenancy.ts.
 *
 * The read-only stage answers before the body is parsed (spec X5), so the bodies below need not
 * be valid records.
 */
import { test, expect } from '@playwright/test';
import {
  gateOnTenancySlices,
  KN_PHASE,
  admin,
  call,
  expectError,
  member,
  platform,
  profileId,
  resourcesOf,
  systemPermissionsOf,
  uniqueSlug,
  type Client,
} from '../support/tenancy';

gateOnTenancySlices();

function callers(): Client[] {
  return [admin, member, platform].filter((client): client is Client => client !== null);
}

test.describe('read-only system collections', () => {
  test('profile-system-permissions is read-only', async ({ request }) => {
    // spec X1, C10, C17 (review finding 13): every write answers 403 READ_ONLY_COLLECTION for
    // every caller, a row that would confer MANAGE_TENANTS included
    test.skip(KN_PHASE !== 1, 'Phase 2 (kn-dev spec p2/04) makes grants editable: acceptance/authz/ covers who may write them');
    const adminProfile = await profileId(request, admin, 'System Administrator');
    const list = await call(request, admin, 'GET', `/api/profile-system-permissions?filter[profileId][eq]=${adminProfile}`);
    expect(list.status, JSON.stringify(list.body)).toBe(200);
    const rows = resourcesOf(list);
    expect(rows.length, 'the admin profile has its core permission rows').toBeGreaterThan(0);
    expect(rows.some((row) => row.attributes.permissionName === 'MANAGE_TENANTS'), 'no MANAGE_TENANTS row').toBe(false);
    const row = rows[0];

    for (const client of callers()) {
      expectError(
        await call(request, client, 'POST', '/api/profile-system-permissions', {
          data: {
            type: 'profile-system-permissions',
            attributes: { permissionName: 'MANAGE_TENANTS', granted: true },
            relationships: { profileId: { data: { type: 'profiles', id: adminProfile } } },
          },
        }),
        403,
        'READ_ONLY_COLLECTION',
      );
      expectError(
        await call(request, client, 'PATCH', `/api/profile-system-permissions/${row.id}`, {
          data: { type: 'profile-system-permissions', id: row.id, attributes: { granted: !row.attributes.granted } },
        }),
        403,
        'READ_ONLY_COLLECTION',
      );
      expectError(await call(request, client, 'DELETE', `/api/profile-system-permissions/${row.id}`), 403, 'READ_ONLY_COLLECTION');
    }

    // Nothing above conferred the grant.
    expect((await systemPermissionsOf(request, admin)).MANAGE_TENANTS).toBe(false);
  });

  test('profiles is read-only in Phase 1', async ({ request }) => {
    // spec C25, X2 (review finding 5): Phase 1 has no object grants, so profiles cannot be
    // written by anyone until Phase 2 (core.authz.profiles) lifts the flag
    test.skip(KN_PHASE !== 1, 'Phase 2 (core.authz.profiles) lifts the read-only flag');
    const adminProfile = await profileId(request, admin, 'System Administrator');
    for (const client of callers()) {
      expectError(
        await call(request, client, 'POST', '/api/profiles', {
          data: { type: 'profiles', attributes: { name: `Acceptance ${uniqueSlug()}` } },
        }),
        403,
        'READ_ONLY_COLLECTION',
      );
      expectError(
        await call(request, client, 'PATCH', `/api/profiles/${adminProfile}`, {
          data: { type: 'profiles', id: adminProfile, attributes: { description: 'x' } },
        }),
        403,
        'READ_ONLY_COLLECTION',
      );
      expectError(await call(request, client, 'DELETE', `/api/profiles/${adminProfile}`), 403, 'READ_ONLY_COLLECTION');
    }
    // The admin profile is still there, so the tenant is not locked out.
    expect(await profileId(request, admin, 'System Administrator')).toBe(adminProfile);
  });
});
