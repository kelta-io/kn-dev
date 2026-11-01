/**
 * P1.06 — `/api/me` (spec: kn-dev/specs/p1/06-tenants-users-me.md, R22–R26, R28, C10;
 * reviewed 2026-11-01).
 *
 * `@contract`: every case here must pass on today's Kelta first, then on Kelta Next
 * (`/api/me` is external contract, ROADMAP → Guiding rule 1). The cases check only what both
 * stacks answer the same way: the response shapes, the caller's own identity, and the
 * system permissions today's provisioning grants. They never check `objectPermissions` or
 * `fieldPermissions` contents, which are `{}` on Kelta Next until Phase 2 (spec C17).
 * A refused system permission is asserted `false`, never merely "not true": both stacks carry
 * a `false` entry for every core permission the profile does not hold (spec R25, review
 * finding 12), so a missing entry fails.
 * Status: not yet run. Environment: see ../support.ts.
 */
import { test, expect } from '@playwright/test';
import {
  WAITS,
  admin,
  anonymous,
  call,
  identityOf,
  isRecord,
  member,
  need,
  noApiAccess,
  platform,
  profileId,
  systemPermissionsOf,
  UUID_PATTERN,
} from '../support';

const VISIBILITIES = new Set(['VISIBLE', 'READ_ONLY', 'HIDDEN']);
const CRUD_KEYS = ['canCreate', 'canDelete', 'canEdit', 'canRead'];

test.describe('/api/me', () => {
  test('identity answers the caller', { tag: '@contract' }, async ({ request }) => {
    // spec R22: exactly {userId, email, profileId}; userId is the user's UUID
    const result = await call(request, admin, 'GET', '/api/me/identity');
    expect(result.status, JSON.stringify(result.body)).toBe(200);
    expect(Object.keys(result.body).sort()).toEqual(['email', 'profileId', 'userId']);
    const { userId, email, profileId: profile } = result.body as Record<string, unknown>;
    expect(String(userId)).toMatch(UUID_PATTERN);
    expect(typeof email).toBe('string');
    expect(String(email)).toContain('@');

    // The caller's own user row carries the same email (the admin may read users: R15).
    const user = await call(request, admin, 'GET', `/api/users/${String(userId)}`);
    expect(user.status, JSON.stringify(user.body)).toBe(200);
    const data = user.body.data as Record<string, unknown>;
    expect((data.attributes as Record<string, unknown>).email).toBe(email);

    // API_TOKEN is a System Administrator (support.ts).
    expect(profile).toBe(await profileId(request, admin, 'System Administrator'));
  });

  test("a member's identity is its own", { tag: '@contract' }, async ({ request }) => {
    // spec R22: the answer is the caller, never the tenant's admin
    const memberClient = need(member, WAITS.member);
    const own = await identityOf(request, memberClient);
    const adminIdentity = await identityOf(request, admin);
    expect(own.userId).toMatch(UUID_PATTERN);
    expect(own.userId).not.toBe(adminIdentity.userId);
    expect(own.email).not.toBe(adminIdentity.email);
    expect(own.profileId).toBe(await profileId(request, admin, 'Standard User'));
  });

  test('permissions answers the three maps', { tag: '@contract' }, async ({ request }) => {
    // spec R23: exactly the three maps, each with today's value shapes
    const result = await call(request, admin, 'GET', '/api/me/permissions');
    expect(result.status, JSON.stringify(result.body)).toBe(200);
    expect(Object.keys(result.body).sort()).toEqual(['fieldPermissions', 'objectPermissions', 'systemPermissions']);

    const system = result.body.systemPermissions;
    expect(isRecord(system), 'systemPermissions is an object').toBe(true);
    for (const [name, granted] of Object.entries(system as Record<string, unknown>)) {
      expect(name).toMatch(/^[A-Z][A-Z0-9_]*$/);
      expect(typeof granted, `${name} is a boolean`).toBe('boolean');
    }

    const objects = result.body.objectPermissions;
    expect(isRecord(objects), 'objectPermissions is an object').toBe(true);
    for (const [collection, crud] of Object.entries(objects as Record<string, unknown>)) {
      expect(isRecord(crud), `${collection}: ${JSON.stringify(crud)}`).toBe(true);
      expect(Object.keys(crud as Record<string, unknown>).sort(), collection).toEqual(CRUD_KEYS);
      for (const value of Object.values(crud as Record<string, unknown>)) {
        expect(typeof value, collection).toBe('boolean');
      }
    }

    const fields = result.body.fieldPermissions;
    expect(isRecord(fields), 'fieldPermissions is an object').toBe(true);
    for (const [collection, byField] of Object.entries(fields as Record<string, unknown>)) {
      expect(isRecord(byField), `${collection}: ${JSON.stringify(byField)}`).toBe(true);
      for (const [field, visibility] of Object.entries(byField as Record<string, unknown>)) {
        expect(VISIBILITIES.has(String(visibility)), `${collection}.${field} = ${String(visibility)}`).toBe(true);
      }
    }
  });

  test('a tenant admin holds its admin permissions', { tag: '@contract' }, async ({ request }) => {
    // spec R25, R28: today's System Administrator grants; no platform-admin grant
    const system = await systemPermissionsOf(request, admin);
    for (const name of ['API_ACCESS', 'VIEW_SETUP', 'CUSTOMIZE_APPLICATION', 'MANAGE_USERS', 'MODIFY_ALL_DATA']) {
      expect(system[name], name).toBe(true);
    }
    expect(system.MANAGE_TENANTS, 'a tenant admin is not a platform admin').toBe(false);
  });

  test("a member's permissions are its profile's", { tag: '@contract' }, async ({ request }) => {
    // spec R25: today's Standard User grants; a refused name is present and false
    const system = await systemPermissionsOf(request, need(member, WAITS.member));
    expect(system.API_ACCESS).toBe(true);
    for (const name of ['MANAGE_USERS', 'CUSTOMIZE_APPLICATION', 'VIEW_SETUP', 'MODIFY_ALL_DATA', 'MANAGE_TENANTS']) {
      expect(system[name], name).toBe(false);
    }
  });

  test('a platform admin holds MANAGE_TENANTS', { tag: '@contract' }, async ({ request }) => {
    // spec R28, C10: today from the profile, on Kelta Next from the platform_admin row
    const system = await systemPermissionsOf(request, need(platform, WAITS.platform));
    expect(system.MANAGE_TENANTS).toBe(true);
  });

  test('without a token /api/me is 401', { tag: '@contract' }, async ({ request }) => {
    // spec R26
    for (const path of ['/api/me/identity', '/api/me/permissions']) {
      const result = await call(request, anonymous, 'GET', path);
      expect(result.status, `${path}: ${JSON.stringify(result.body)}`).toBe(401);
    }
  });

  test('a caller without API_ACCESS gets 403', { tag: '@contract' }, async ({ request }) => {
    // spec R26 (review finding 12): today's Minimum Access and Read Only profiles lack API_ACCESS
    // (W/listener/TenantProvisioningHook.java:215-230); the route check refuses before /api/me
    const client = need(noApiAccess, WAITS.noApiAccess);
    for (const path of ['/api/me/identity', '/api/me/permissions']) {
      const result = await call(request, client, 'GET', path);
      expect(result.status, `${path}: ${JSON.stringify(result.body)}`).toBe(403);
    }
  });
});
