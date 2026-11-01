/**
 * P1.04 — tenant settings on the tenant row (spec: kn-dev/specs/p1/04-settings.md).
 *
 * Draft for kn-acceptance `platform/`. Black-box: HTTP only. Status: not yet run.
 * Covers R1 (today only), R2, R3, R4 and C7 (new-stack only). Environment: see support.ts.
 *
 * Today a tenant's settings are the free-form `settings` JSON attribute of its `tenants` row.
 * On the new stack that attribute is gone (spec C7); the rules about who can read and write the
 * tenant row stay.
 */
import { test, expect } from '@playwright/test';
import {
  ALLOW_MUTATION,
  RUN_KN_ONLY,
  STACK,
  SYSTEM_TENANT_ID,
  admin,
  anonymous,
  call,
  isRecord,
  member,
  ownTenantId,
  platform,
  randomUuid,
  resourceOf,
  resourcesOf,
  tenantB,
} from './support';

const ANONYMOUS_FIELDS = new Set(['name', 'slug']);

test.describe('tenant settings', () => {
  test('anonymous tenant view has only name and slug', async ({ request }) => {
    // spec R3 — RouteAuthorizationFilter.java:505-528, :551-555
    const list = await call(request, anonymous, 'GET', '/api/tenants');
    expect(list.status, JSON.stringify(list.body)).toBe(200);
    const rows = resourcesOf(list);
    expect(rows.length, 'narrowed to the tenant the URL names').toBeLessThanOrEqual(1);
    for (const row of rows) {
      for (const key of Object.keys(row.attributes)) {
        expect(ANONYMOUS_FIELDS.has(key), `anonymous view leaks "${key}"`).toBe(true);
      }
    }

    // Asking for more fields or includes changes nothing.
    const wider = await call(request, anonymous, 'GET', '/api/tenants?fields[tenants]=name,slug,settings,limits,edition');
    expect(wider.status).toBe(200);
    for (const row of resourcesOf(wider)) {
      expect(Object.keys(row.attributes).every((key) => ANONYMOUS_FIELDS.has(key)), JSON.stringify(row)).toBe(true);
    }

    if (rows.length === 1) {
      const one = await call(request, anonymous, 'GET', `/api/tenants/${rows[0].id}`);
      expect(one.status).toBe(200);
      expect(Object.keys(resourceOf(one).attributes).every((key) => ANONYMOUS_FIELDS.has(key))).toBe(true);
    }
  });

  test("another tenant's row is 404", async ({ request }) => {
    // spec R4 — RouteAuthorizationFilter.java:341-351, :486-503
    const own = await ownTenantId(request, admin);
    const random = await call(request, admin, 'GET', `/api/tenants/${randomUuid()}`);
    expect(random.status, JSON.stringify(random.body)).toBe(404);

    if (tenantB === null) {
      test.info().annotations.push({ type: 'skip-part', description: 'TENANT_B_* not set: real-id case skipped' });
      return;
    }
    const otherId = await ownTenantId(request, tenantB);
    expect(otherId).not.toBe(own);
    const other = await call(request, admin, 'GET', `/api/tenants/${otherId}`);
    expect(other.status, 'another tenant is 404, not 403').toBe(404);

    // A filter on another tenant's id never widens the list beyond the caller's own row.
    const filtered = await call(request, admin, 'GET', `/api/tenants?filter[id][eq]=${otherId}`);
    expect(filtered.status).toBe(200);
    expect(resourcesOf(filtered).every((row) => row.id === own)).toBe(true);
  });

  test('member cannot write tenant settings', async ({ request }) => {
    // spec R2 — RouteAuthorizationFilter.java:328-339
    const id = await ownTenantId(request, admin);
    const before = resourceOf(await call(request, admin, 'GET', `/api/tenants/${id}`)).attributes;

    const write = await call(request, member, 'PUT', `/api/tenants/${id}`, {
      data: { type: 'tenants', id, attributes: { settings: { accP104: { probe: true } } } },
    });
    expect(write.status, JSON.stringify(write.body)).toBe(403);

    // Permission comes before validation: a malformed body is refused the same way.
    const malformed = await call(request, member, 'PUT', `/api/tenants/${id}`, '{"data":');
    expect(malformed.status, JSON.stringify(malformed.body)).toBe(403);

    const after = resourceOf(await call(request, admin, 'GET', `/api/tenants/${id}`)).attributes;
    expect(after.settings, 'nothing was stored').toEqual(before.settings);
  });

  test('map settings round-trip through the tenant row', async ({ request }) => {
    // spec R1 — useTenantSettings.ts:50-73 (today only; spec C7 removes the attribute)
    test.skip(STACK === 'kn', 'today only: the new stack has no tenants.settings attribute (spec C7)');
    test.skip(!ALLOW_MUTATION, 'changes the system tenant settings bag; set ALLOW_MUTATION=1');
    test.skip(platform === null, 'needs PLATFORM_BASE_URL and PLATFORM_TOKEN (MANAGE_TENANTS)');
    if (platform === null) return;

    const path = `/api/tenants/${SYSTEM_TENANT_ID}`;
    const before = resourceOf(await call(request, platform, 'GET', path));
    const original = isRecord(before.attributes.settings) ? before.attributes.settings : {};
    const probe = {
      ...original,
      map: { token: 'acc-p104-not-a-token', style: 'mapbox/light-v11' },
      accP104: { count: 3, ratio: 0.5, enabled: false, tags: ['a', 1, null], nested: { empty: {} } },
    };
    // Same request the map settings page sends (useTenantSettings.ts:64-68).
    const attributes = { slug: before.attributes.slug, name: before.attributes.name };
    try {
      const write = await call(request, platform, 'PUT', path, {
        data: { type: 'tenants', id: SYSTEM_TENANT_ID, attributes: { ...attributes, settings: probe } },
      });
      expect(write.status, JSON.stringify(write.body)).toBe(200);
      const read = resourceOf(await call(request, platform, 'GET', path));
      expect(read.attributes.settings, 'JSON types survive the round trip').toEqual(probe);
    } finally {
      const restore = await call(request, platform, 'PUT', path, {
        data: { type: 'tenants', id: SYSTEM_TENANT_ID, attributes: { ...attributes, settings: original } },
      });
      expect(restore.status, `restore failed: ${JSON.stringify(restore.body)}`).toBe(200);
    }
  });

  test('tenants have no settings attribute', async ({ request }) => {
    // spec C7 (new-stack only)
    test.skip(!RUN_KN_ONLY, 'new-stack only (spec C7); SHOW_TODAY=1 shows today');
    const id = await ownTenantId(request, admin);
    const row = resourceOf(await call(request, admin, 'GET', `/api/tenants/${id}`));
    expect(Object.keys(row.attributes)).not.toContain('settings');
  });
});
