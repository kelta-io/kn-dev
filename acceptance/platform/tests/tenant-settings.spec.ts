/**
 * P1.04 — the tenant row and who can read or change it (spec: kn-dev/specs/p1/04-settings.md).
 *
 * Kelta Next suite for `acceptance/platform/` (spec Q15: the anonymous tenant view of R3 is not
 * contract either). Black-box: HTTP only. Status: not yet run.
 * Covers R2, R3, R4 and C7. Environment: see support/settings.ts.
 *
 * Today a tenant's settings are the free-form `settings` attribute of its `tenants` row. Kelta
 * Next has no such attribute (spec C7): settings are `setting-values` (settings-api.spec.ts).
 * The rules about who can read and write the tenant row stay.
 */
import { test, expect } from '@playwright/test';
import {
  gateOnSettingsSlices,
  admin,
  anonymous,
  call,
  member,
  needTenantB,
  ownTenantId,
  randomUuid,
  resourceOf,
  resourcesOf,
  tenantB,
} from '../support/settings';

gateOnSettingsSlices();

const ANONYMOUS_FIELDS = new Set(['name', 'slug']);

function onlyAnonymousFields(attributes: Record<string, unknown>): boolean {
  return Object.keys(attributes).every((key) => ANONYMOUS_FIELDS.has(key));
}

test.describe('tenant settings', () => {
  test('anonymous tenant view has only name and slug', async ({ request }) => {
    // spec R3: never settings, limits, edition or the IP allowlist
    const list = await call(request, anonymous, 'GET', '/api/tenants');
    expect(list.status, JSON.stringify(list.body)).toBe(200);
    const rows = resourcesOf(list);
    expect(rows.length, 'narrowed to the tenant the URL names').toBeLessThanOrEqual(1);
    for (const row of rows) {
      expect(onlyAnonymousFields(row.attributes), `anonymous view: ${JSON.stringify(row.attributes)}`).toBe(true);
    }

    // Asking for a field it may not read widens nothing: either the view stays name and slug,
    // or the request is refused.
    const wider = await call(request, anonymous, 'GET', '/api/tenants?fields[tenants]=name,slug,edition,status');
    if (wider.status === 200) {
      for (const row of resourcesOf(wider)) {
        expect(onlyAnonymousFields(row.attributes), JSON.stringify(row)).toBe(true);
      }
    } else {
      expect(wider.status, JSON.stringify(wider.body)).toBeGreaterThanOrEqual(400);
      expect(wider.status).toBeLessThan(500);
    }

    if (rows.length === 1) {
      const one = await call(request, anonymous, 'GET', `/api/tenants/${rows[0].id}`);
      expect(one.status, JSON.stringify(one.body)).toBe(200);
      expect(onlyAnonymousFields(resourceOf(one).attributes), JSON.stringify(one.body)).toBe(true);
    }
  });

  test("another tenant's row is 404", async ({ request }) => {
    // spec R4: 404, not 403, so the answer does not confirm the id exists
    const own = await ownTenantId(request, admin);
    const random = await call(request, admin, 'GET', `/api/tenants/${randomUuid()}`);
    expect(random.status, JSON.stringify(random.body)).toBe(404);

    if (tenantB === null) {
      test.info().annotations.push({ type: 'partial', description: 'TENANT_B_* not set: the real-id part is skipped' });
      return;
    }
    const otherId = await ownTenantId(request, needTenantB());
    expect(otherId).not.toBe(own);
    const other = await call(request, admin, 'GET', `/api/tenants/${otherId}`);
    expect(other.status, 'another tenant is 404, not 403').toBe(404);

    // A filter on another tenant's id never widens the list beyond the caller's own row. The list
    // serves no `filter` (spec p2/40: an unsupported query parameter is a 400 `INVALID_QUERY`), so
    // either answer shows no other row.
    const filtered = await call(request, admin, 'GET', `/api/tenants?filter[id][eq]=${otherId}`);
    expect([200, 400], JSON.stringify(filtered.body)).toContain(filtered.status);
    if (filtered.status === 200) {
      expect(resourcesOf(filtered).every((row) => row.id === own)).toBe(true);
    } else {
      expect(JSON.stringify(filtered.body)).toContain('INVALID_QUERY');
    }
  });

  test('member cannot write tenant settings', async ({ request }) => {
    // spec R2: 403 and nothing stored; the permission is checked before the body
    const id = await ownTenantId(request, admin);
    const before = resourceOf(await call(request, admin, 'GET', `/api/tenants/${id}`)).attributes;

    const write = await call(request, member, 'PATCH', `/api/tenants/${id}`, {
      data: { type: 'tenants', id, attributes: { name: `acc-p104-${randomUuid()}` } },
    });
    expect(write.status, JSON.stringify(write.body)).toBe(403);

    const malformed = await call(request, member, 'PATCH', `/api/tenants/${id}`, '{"data":');
    expect(malformed.status, `a malformed body is refused the same way: ${JSON.stringify(malformed.body)}`).toBe(403);

    const after = resourceOf(await call(request, admin, 'GET', `/api/tenants/${id}`)).attributes;
    expect(after, 'nothing was stored').toEqual(before);
  });

  test('tenants have no settings attribute', async ({ request }) => {
    // spec C7: settings are setting values; secrets are credentials (C8)
    const id = await ownTenantId(request, admin);
    const row = resourceOf(await call(request, admin, 'GET', `/api/tenants/${id}`));
    expect(Object.keys(row.attributes)).not.toContain('settings');
    const list = await call(request, admin, 'GET', '/api/tenants');
    for (const item of resourcesOf(list)) expect(Object.keys(item.attributes)).not.toContain('settings');
  });
});
