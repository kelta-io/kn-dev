/**
 * P1.06 — `/api/me` (spec: kn-dev/specs/p1/06-tenants-users-me.md, R22–R28, C10, C17; reviewed
 * 2026-11-01).
 *
 * Kelta Next suite. "/api/me identity and permissions" holds the former `@contract` cases of
 * kn-acceptance's api/tests/endpoints/apps-me.spec.ts (R22, R23, R25, R26's 401, R28), ported with
 * Kelta Next's shape only (kn-dev spec ops/acceptance-in-kn-dev.md §4): the caller's identity, the
 * three permission maps, the system permissions of a tenant admin and of a member. "/api/me on
 * Kelta Next" holds the Phase 1 empty maps, the 403 for a caller without API_ACCESS and that what
 * `/api/me` says matches what the API enforces. Every case waits for 06 / 08 / 09a / 10
 * (gateOnTenancySlices). Environment: see ../support/tenancy.ts; the member cases need
 * MEMBER_TOKEN. Spec p2/40 (→ `/api/me`) made both answers JSON:API resources: `GET /api/me` is the
 * caller's `principals` resource and `GET /api/me/permissions` its `principal-permissions`
 * resource; `/api/me/identity` is gone ("P2.40 /api/me resources").
 */
import { test, expect } from '@playwright/test';
import { forSlice } from '../support/slices';
import {
  gateOnTenancySlices,
  KN_PHASE,
  WAITS,
  admin,
  anonymous,
  call,
  deactivateUser,
  identityOf,
  isRecord,
  member,
  need,
  noApiAccess,
  profileId,
  relatedId,
  resourceOf,
  slicesBuilt,
  systemPermissionsOf,
  toResource,
  uniqueEmail,
  type Client,
} from '../support/tenancy';

gateOnTenancySlices();

const CRUD_KEYS = ['canCreate', 'canDelete', 'canEdit', 'canRead'];
const VISIBILITIES = ['HIDDEN', 'READ_ONLY', 'VISIBLE'];

// Never the contents of objectPermissions or fieldPermissions, which are {} until Phase 2 (spec
// C17; '/api/me on Kelta Next' below). A refused system permission is present and false, never
// merely "not true": a missing entry fails (spec R25).
test.describe('/api/me identity and permissions', () => {
  test('identity answers the caller', async ({ request }) => {
    // R22 (spec p2/40 → `/api/me`): the `principals` resource of the caller's own user row.
    // API_TOKEN is a tenant A user on the System Administrator profile.
    const result = await call(request, admin, 'GET', '/api/me');
    expect(result.status, JSON.stringify(result.body)).toBe(200);
    const me = resourceOf(result);
    expect(me.type).toBe('principals');
    expect(me.id).toMatch(/^usr_[0-9A-Za-z]{22}$/);
    const user = await call(request, admin, 'GET', `/api/users/${me.id}`);
    expect(user.status, JSON.stringify(user.body)).toBe(200);
    expect(resourceOf(user).attributes.email).toBe(me.attributes.email);
    expect(relatedId(me, 'profile')).toBe(await profileId(request, admin, 'System Administrator'));
    expect(relatedId(me, 'user')).toBe(me.id);
  });

  test("a member's identity is its own", async ({ request }) => {
    // R22: the answer is the caller, never the tenant's admin
    const memberClient = need(member, WAITS.member);
    const result = await call(request, memberClient, 'GET', '/api/me');
    expect(result.status, JSON.stringify(result.body)).toBe(200);
    const me = resourceOf(result);
    const own = await identityOf(request, admin);
    expect(me.id).toMatch(/^usr_[0-9A-Za-z]{22}$/);
    expect(me.id).not.toBe(own.userId);
    expect(me.attributes.email).not.toBe(own.email);
    const user = await call(request, admin, 'GET', `/api/users/${me.id}`);
    expect(user.status, JSON.stringify(user.body)).toBe(200);
    expect(resourceOf(user).attributes.email).toBe(me.attributes.email);
    expect(relatedId(me, 'profile')).toBe(await profileId(request, admin, 'Standard User'));
  });

  test('permissions answers the three maps', async ({ request }) => {
    // R23: exactly the three maps, each with its value shapes
    const result = await call(request, admin, 'GET', '/api/me/permissions');
    expect(result.status, JSON.stringify(result.body)).toBe(200);
    const permissions = resourceOf(result);
    expect(Object.keys(permissions.attributes).sort(), JSON.stringify(result.body)).toEqual([
      'fieldPermissions',
      'objectPermissions',
      'systemPermissions',
    ]);
    const { systemPermissions: system, objectPermissions: objects, fieldPermissions: fields } = permissions.attributes;

    expect(isRecord(system), 'systemPermissions is an object').toBe(true);
    for (const [name, granted] of Object.entries(system as Record<string, unknown>)) {
      expect(name).toMatch(/^[A-Z][A-Z0-9_]*$/);
      expect(typeof granted, `${name} is a boolean`).toBe('boolean');
    }

    expect(isRecord(objects), 'objectPermissions is an object').toBe(true);
    for (const [collection, crud] of Object.entries(objects as Record<string, unknown>)) {
      expect(isRecord(crud), `${collection}: ${JSON.stringify(crud)}`).toBe(true);
      expect(Object.keys(crud as Record<string, unknown>).sort(), collection).toEqual(CRUD_KEYS);
      for (const value of Object.values(crud as Record<string, unknown>)) {
        expect(typeof value, collection).toBe('boolean');
      }
    }

    expect(isRecord(fields), 'fieldPermissions is an object').toBe(true);
    for (const [collection, byField] of Object.entries(fields as Record<string, unknown>)) {
      expect(isRecord(byField), `${collection}: ${JSON.stringify(byField)}`).toBe(true);
      for (const [field, visibility] of Object.entries(byField as Record<string, unknown>)) {
        expect(VISIBILITIES, `${collection}.${field}`).toContain(visibility);
      }
    }
  });

  test('a tenant admin holds its admin permissions', async ({ request }) => {
    // R25, R28: the System Administrator profile's grants, and no platform-admin grant
    const system = await systemPermissionsOf(request, admin);
    for (const name of ['API_ACCESS', 'VIEW_SETUP', 'CUSTOMIZE_APPLICATION', 'MANAGE_USERS', 'MODIFY_ALL_DATA']) {
      expect(system[name], name).toBe(true);
    }
    expect(system.MANAGE_TENANTS, 'a tenant admin is not a platform admin').toBe(false);
  });

  test("a member's permissions are its profile's", async ({ request }) => {
    // R25: the Standard User profile's grants; a refused permission is present and false
    const system = await systemPermissionsOf(request, need(member, WAITS.member));
    expect(system.API_ACCESS, 'API_ACCESS').toBe(true);
    for (const name of ['MANAGE_USERS', 'CUSTOMIZE_APPLICATION', 'VIEW_SETUP', 'MODIFY_ALL_DATA', 'MANAGE_TENANTS']) {
      expect(system[name], name).toBe(false);
    }
  });

  test('without a token /api/me is 401', async ({ request }) => {
    // R26
    for (const path of ['/api/me', '/api/me/permissions']) {
      const result = await call(request, anonymous, 'GET', path);
      expect(result.status, `${path}: ${JSON.stringify(result.body)}`).toBe(401);
    }
  });
});

test.describe('/api/me on Kelta Next', () => {
  test('Phase 1 object and field permissions are empty', async ({ request }) => {
    // spec C17: no object or field grants until Phase 2
    test.skip(KN_PHASE !== 1, 'Phase 2 fills objectPermissions and fieldPermissions');
    for (const client of [admin, member].filter((c): c is Client => c !== null)) {
      const result = await call(request, client, 'GET', '/api/me/permissions');
      expect(result.status, JSON.stringify(result.body)).toBe(200);
      expect(resourceOf(result).attributes.objectPermissions, client.label).toEqual({});
      expect(resourceOf(result).attributes.fieldPermissions, client.label).toEqual({});
    }
  });

  test('what /api/me says matches what the API enforces', async ({ request }) => {
    // spec R27, inventory note of core.identity-data.me: a permission /api/me reports as not
    // held is refused by the request path, and one it reports as held is let through.
    const memberClient = need(member, WAITS.member);
    const memberPermissions = await systemPermissionsOf(request, memberClient);
    const adminPermissions = await systemPermissionsOf(request, admin);

    // MANAGE_USERS: a user create
    const body = () => ({ data: { type: 'users', attributes: { email: uniqueEmail() } } });
    expect(adminPermissions.MANAGE_USERS).toBe(true);
    const allowed = await call(request, admin, 'POST', '/api/users', body());
    expect(allowed.status, JSON.stringify(allowed.body)).toBe(201);
    await deactivateUser(request, String((allowed.body.data as Record<string, unknown>).id));
    expect(memberPermissions.MANAGE_USERS).toBe(false);
    expect((await call(request, memberClient, 'POST', '/api/users', body())).status).toBe(403);

    // VIEW_SETUP: the settings admin read (spec 04)
    if (slicesBuilt('04')) {
      expect(adminPermissions.VIEW_SETUP).toBe(true);
      expect((await call(request, admin, 'GET', '/api/admin/settings')).status).toBe(200);
      expect(memberPermissions.VIEW_SETUP).toBe(false);
      expect((await call(request, memberClient, 'GET', '/api/admin/settings')).status).toBe(403);
    }

    // MANAGE_TENANTS: the platform tenant API
    expect(adminPermissions.MANAGE_TENANTS).toBe(false);
    expect((await call(request, admin, 'GET', '/api/admin/tenants')).status).toBe(403);
  });

  test('a caller without API_ACCESS gets 403', async ({ request }) => {
    // spec R26: the route check refuses a caller whose profile lacks API_ACCESS before /api/me
    // answers. (Today's Kelta answers such a caller 200, with a session token and with a PAT.)
    const client = need(noApiAccess, WAITS.noApiAccess);
    for (const path of ['/api/me', '/api/me/permissions']) {
      const result = await call(request, client, 'GET', path);
      expect(result.status, `${path}: ${JSON.stringify(result.body)}`).toBe(403);
    }
  });

  // spec R24 (a caller with no profile gets empty maps) has no black-box case: such a caller
  // holds no API_ACCESS, so the route check answers 403 first (R26). It is a kn-core test.
});

test.describe('P2.40 /api/me resources', forSlice('p2/40'), () => {
  test('/api/me is the caller and includes its permissions', async ({ request }) => {
    // spec p2/40 C12: the principals resource, its relationships, and include=permissions;
    // P5/03 adds email verification, P2/43 and P8/14 add formatting defaults,
    // P8/27 adds own profile fields, and P9/02 adds the principal's organization binding.
    const plain = await call(request, admin, 'GET', '/api/me');
    expect(plain.status, JSON.stringify(plain.body)).toBe(200);
    expect(plain.body.jsonapi, JSON.stringify(plain.body)).toEqual({ version: '1.1' });
    expect(plain.body.included, 'nothing included unless asked').toBeUndefined();
    const me = resourceOf(plain);
    expect(me.type).toBe('principals');
    expect(Object.keys(me.attributes).sort(), JSON.stringify(me.attributes)).toEqual(
      ['displayName', 'email', 'emailVerifiedAt', 'firstName', 'lastName', 'locale', 'ownLocale', 'platformAdmin', 'status', 'timeZone', 'timezone', 'userType'],
    );
    expect(me.attributes.platformAdmin, 'a tenant admin is not a platform admin').toBe(false);
    for (const name of ['user', 'profile', 'tenant', 'permissions', 'orgAssignment', 'orgNode']) {
      expect(me.relationships[name], `relationship ${name}`).toBeDefined();
    }
    expect(me.relationships.orgAssignment).toMatchObject({ data: { type: 'org-assignments', id: expect.stringMatching(/^oas_[0-9A-Za-z]{22}$/) } });
    expect(me.relationships.orgNode).toMatchObject({ data: { type: 'org-nodes', id: expect.stringMatching(/^org_[0-9A-Za-z]{22}$/) } });
    // P8/27 R21–R22: the tenant administrator may edit all four own-profile fields.
    expect(plain.body.meta).toMatchObject({ editable: ['firstName', 'lastName', 'locale', 'timezone'] });
    const permissionsLink = (me.relationships.permissions as { links?: { related?: unknown } }).links?.related;
    expect(String(permissionsLink)).toMatch(/^\/[^/]+\/api\/me\/permissions$/);

    const withPermissions = await call(request, admin, 'GET', '/api/me?include=permissions');
    expect(withPermissions.status, JSON.stringify(withPermissions.body)).toBe(200);
    const included = withPermissions.body.included;
    expect(Array.isArray(included), JSON.stringify(withPermissions.body)).toBe(true);
    const permissions = (included as unknown[]).filter(isRecord).map(toResource);
    expect(permissions.map((r) => r.type)).toEqual(['principal-permissions']);
    expect(relatedId(resourceOf(withPermissions), 'permissions')).toBe(permissions[0]?.id);
    expect(permissions[0]?.attributes.systemPermissions).toEqual(await systemPermissionsOf(request, admin));
  });

  test('/api/me/permissions is the principal-permissions resource', async ({ request }) => {
    const result = await call(request, admin, 'GET', '/api/me/permissions');
    expect(result.status, JSON.stringify(result.body)).toBe(200);
    expect(result.headers['content-type']).toBe('application/vnd.api+json');
    const permissions = resourceOf(result);
    expect(permissions.type).toBe('principal-permissions');
    expect(permissions.id, 'id is the user id').toBe((await identityOf(request, admin)).userId);
  });

  test('/api/me/identity is gone', async ({ request }) => {
    // spec p2/40 Q1 (decided): the route answers 404
    const result = await call(request, admin, 'GET', '/api/me/identity');
    expect(result.status, JSON.stringify(result.body)).toBe(404);
  });
});
