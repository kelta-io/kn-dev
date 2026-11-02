/**
 * P2.06 — a platform admin reads and writes another tenant's settings (spec:
 * kn-dev/specs/p2/06-quotas-tiers.md → Another tenant's settings, C8; spec p1/04 Q23, spec p1/06
 * X10).
 *
 * Kelta Next suite. Every case is `forSlice('p2/06')` (tag `@p2-06`) and needs the Phase 1
 * settings slices (support/settings.ts). Black-box: HTTP only. Environment: see
 * support/settings.ts. The platform admin (PLATFORM_TOKEN) signs in to another tenant and writes
 * tenant A's values under `/api/admin/tenants/{tenantId}/…`; the writes need ALLOW_MUTATION=1
 * and put back what was there.
 */
import { test, expect } from '@playwright/test';
import {
  gateOnSettingsSlices,
  adminRead,
  admin,
  call,
  expectError,
  needMutation,
  needPlatform,
  needTenantB,
  randomUuid,
  resourceOf,
  until,
} from '../support/settings';
import {
  postTenantValue,
  restoreTenantValue,
  saveTenantValue,
  tenantAId,
  tenantPath,
  tenantSetting,
  tenantValueId,
  clearTenantValue,
} from '../support/quotas';
import { forSlice } from '../support/slices';

gateOnSettingsSlices();

const KEY = 'quota.max-collections';

test.describe("P2.06 another tenant's settings", forSlice('p2/06'), () => {
  test("only a platform admin reaches another tenant's settings", async ({ request }) => {
    // spec C8: 403 before the body, for tenant A's own admin and for tenant B's admin
    const tenantB = needTenantB();
    const tenantId = await tenantAId(request, admin);
    for (const caller of [admin, tenantB]) {
      for (const path of ['/settings', `/settings/${KEY}`, '/setting-values']) {
        const read = await call(request, caller, 'GET', tenantPath(tenantId, path));
        expect(read.status, `${caller.label} GET ${path}: ${JSON.stringify(read.body)}`).toBe(403);
      }
      const write = await postTenantValue(request, caller, tenantId, KEY, 1);
      expect(write.status, `${caller.label} POST`).toBe(403);
    }
  });

  test("a platform admin sets, changes and removes another tenant's protected value", async ({ request }) => {
    // spec C8: 201 with Location and the nested self link; tenant A's admin sees the value with
    // source tenant; PATCH 200; DELETE 204 and the tier value again
    const operator = needPlatform();
    needMutation();
    const tenantId = await tenantAId(request, admin);
    const saved = await saveTenantValue(request, operator, tenantId, KEY);
    try {
      await clearTenantValue(request, operator, tenantId, KEY);
      const created = await postTenantValue(request, operator, tenantId, KEY, 11);
      expect(created.status, JSON.stringify(created.body)).toBe(201);
      const value = resourceOf(created);
      expect(value.type).toBe('setting-values');
      expect(value.attributes).toMatchObject({ key: KEY, scope: 'tenant', value: 11 });
      const self = (created.body.data as { links?: { self?: string } }).links?.self ?? '';
      expect(self.endsWith(tenantPath(tenantId, `/setting-values/${value.id}`)), self).toBe(true);

      const seenByTenant = await until(
        () => adminRead(request, admin, KEY),
        (seen) => seen.value === 11,
      );
      expect(seenByTenant.source.scope).toBe('tenant');

      const again = await postTenantValue(request, operator, tenantId, KEY, 12);
      const conflict = expectError(again, 409, 'CONFLICT');
      expect(conflict.meta?.id).toBe(value.id);

      const changed = await call(request, operator, 'PATCH', tenantPath(tenantId, `/setting-values/${value.id}`), {
        data: { type: 'setting-values', id: value.id, attributes: { value: 12 } },
      });
      expect(changed.status, JSON.stringify(changed.body)).toBe(200);
      expect((await tenantSetting(request, operator, tenantId, KEY)).value).toBe(12);

      const invalid = await call(request, operator, 'PATCH', tenantPath(tenantId, `/setting-values/${value.id}`), {
        data: { type: 'setting-values', id: value.id, attributes: { value: -1 } },
      });
      expect(expectError(invalid, 400, 'minValue').source?.pointer).toBe('/data/attributes/value');

      const removed = await call(request, operator, 'DELETE', tenantPath(tenantId, `/setting-values/${value.id}`));
      expect(removed.status).toBe(204);
      const back = await until(
        () => tenantSetting(request, operator, tenantId, KEY),
        (seen) => seen.source.scope !== 'tenant',
      );
      expect(back.source.scope, 'inherits again').toBe('tier');
    } finally {
      await restoreTenantValue(request, operator, saved);
    }
  });

  test('the write lands in the target tenant only', async ({ request }) => {
    // spec C8, rule 4: tenant B's effective value is untouched
    const operator = needPlatform();
    const tenantB = needTenantB();
    needMutation();
    const tenantId = await tenantAId(request, admin);
    const beforeB = await adminRead(request, tenantB, KEY);
    const saved = await saveTenantValue(request, operator, tenantId, KEY);
    try {
      await clearTenantValue(request, operator, tenantId, KEY);
      const created = await postTenantValue(request, operator, tenantId, KEY, 13);
      expect(created.status, JSON.stringify(created.body)).toBe(201);
      const afterB = await adminRead(request, tenantB, KEY);
      expect(afterB.value).toEqual(beforeB.value);
      expect(afterB.source).toEqual(beforeB.source);
    } finally {
      await restoreTenantValue(request, operator, saved);
    }
  });

  test('the nested routes take scope tenant only', async ({ request }) => {
    // spec → Another tenant's settings: tier and platform values have their own routes
    const operator = needPlatform();
    const tenantId = await tenantAId(request, admin);
    const before = await tenantValueId(request, operator, tenantId, KEY);
    for (const scope of ['tier', 'platform', 'profile', 'user']) {
      const result = await postTenantValue(request, operator, tenantId, KEY, 5, scope);
      expect(expectError(result, 400, 'enum').source?.pointer, scope).toBe('/data/attributes/scope');
    }
    expect(await tenantValueId(request, operator, tenantId, KEY), 'a refused write stores nothing').toBe(before);
  });

  test('an unknown tenant is 404', async ({ request }) => {
    const operator = needPlatform();
    const missing = randomUuid();
    const read = await call(request, operator, 'GET', tenantPath(missing, '/settings'));
    expect(expectError(read, 404, 'NOT_FOUND').source?.parameter).toBe('tenantId');
    const write = await postTenantValue(request, operator, missing, KEY, 1);
    expect(write.status).toBe(404);
  });
});
