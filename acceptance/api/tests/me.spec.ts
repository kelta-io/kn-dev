/**
 * P1.06 — `/api/me` on Kelta Next only (spec: kn-dev/specs/p1/06-tenants-users-me.md, R24,
 * R26, R27, C17; reviewed 2026-11-01).
 *
 * Kelta Next suite. The contract cases are `@contract` in
 * ../../../api/tests/endpoints/apps-me.spec.ts; these check what only Kelta Next answers: the
 * Phase 1 empty maps, the 403 for a caller without API_ACCESS (today's Kelta checks API_ACCESS
 * nowhere and answers 200), and that what `/api/me` says matches what the API enforces. Status:
 * not yet run; every case waits for 06 / 08 / 09a / 10 (gateOnTenancySlices). Environment: see
 * ../support/tenancy.ts.
 */
import { test, expect } from '@playwright/test';
import {
  gateOnTenancySlices,
  KN_PHASE,
  WAITS,
  admin,
  call,
  deactivateUser,
  member,
  need,
  noApiAccess,
  slicesBuilt,
  systemPermissionsOf,
  uniqueEmail,
  type Client,
} from '../support/tenancy';

gateOnTenancySlices();

test.describe('/api/me on Kelta Next', () => {
  test('Phase 1 object and field permissions are empty', async ({ request }) => {
    // spec C17: no object or field grants until Phase 2
    test.skip(KN_PHASE !== 1, 'Phase 2 fills objectPermissions and fieldPermissions');
    for (const client of [admin, member].filter((c): c is Client => c !== null)) {
      const result = await call(request, client, 'GET', '/api/me/permissions');
      expect(result.status, JSON.stringify(result.body)).toBe(200);
      expect(result.body.objectPermissions, client.label).toEqual({});
      expect(result.body.fieldPermissions, client.label).toEqual({});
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
    // answers. Not `@contract`: today's Kelta answers such a caller 200, with a session token
    // and with a PAT (first run of the contract draft, 2026-11-01).
    const client = need(noApiAccess, WAITS.noApiAccess);
    for (const path of ['/api/me/identity', '/api/me/permissions']) {
      const result = await call(request, client, 'GET', path);
      expect(result.status, `${path}: ${JSON.stringify(result.body)}`).toBe(403);
    }
  });

  // spec R24 (a caller with no profile gets empty maps) has no black-box case: such a caller
  // holds no API_ACCESS, so the route check answers 403 first (R26). It is a kn-core test.
});
