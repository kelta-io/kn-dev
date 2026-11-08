/**
 * P2.06 — quota definitions and their usage on the settings reads (spec:
 * kn-dev/specs/p2/06-quotas-tiers.md → Quota definition contract, Seeded definitions, Reads with
 * usage, Request concurrency; R4, R5, R12, C1, C12, D3).
 *
 * Kelta Next suite. Every case is `forSlice('p2/06')` (tag `@p2-06`) and needs the Phase 1
 * settings slices (support/settings.ts). Black-box: HTTP only, read only. Environment: see
 * support/settings.ts.
 *
 * The governor-limits read is `GET /api/admin/settings?filter[category][eq]=quota` (spec C7):
 * each quota's `effective-settings` resource carries `meta.usage`.
 */
import { test, expect } from '@playwright/test';
import { gateOnSettingsSlices, admin, adminRead, call, member } from '../support/settings';
import { CORE_QUOTAS, GUEST_BUDGETS, QUOTA_KEYS, quotaReadOf, quotaReadsOf, utcDay } from '../support/quotas';
import { forSlice } from '../support/slices';

gateOnSettingsSlices();

test.describe('P2.06 quotas', forSlice('p2/06'), () => {
  test('the core quotas are protected settings with a counter', async ({ request }) => {
    // spec C1, Seeded definitions: category quota, protected, admin exposure, scopes P T N,
    // integer-or-null schema, the definition's `quota` member, the PROFESSIONAL value as default
    for (const key of QUOTA_KEYS) {
      const read = await adminRead(request, admin, key);
      const definition = read.definition ?? {};
      expect(definition, key).toMatchObject({
        category: 'quota',
        exposure: 'admin',
        protected: true,
        owner: 'core',
        default: CORE_QUOTAS[key].default,
        schema: { type: ['integer', 'null'], minimum: 0 },
      });
      expect([...(definition.allowedScopes as string[])].sort(), key).toEqual(['platform', 'tenant', 'tier']);
      expect((definition.quota as { counter?: string } | undefined)?.counter, key).toBe(CORE_QUOTAS[key].counter);
    }
    const fields = (await adminRead(request, admin, 'quota.max-fields-per-collection')).definition?.quota;
    expect(fields).toMatchObject({ counter: 'count', collection: 'fields', per: 'collectionId' });
  });

  test('quota settings carry their usage', async ({ request }) => {
    // spec R5, D3: `meta.usage` on every quota of the category list; users counted live (the
    // tenant admin and the member are INTERNAL and ACTIVE); the API-call period is today, UTC
    const quotas = quotaReadsOf(await call(request, admin, 'GET', '/api/admin/settings?filter[category][eq]=quota'));
    const keys = quotas.map((quota) => quota.key);
    for (const key of QUOTA_KEYS) {
      expect(keys, 'the category lists every core quota').toContain(key);
    }
    for (const quota of quotas) {
      if ((GUEST_BUDGETS as readonly string[]).includes(quota.key)) {
        expect(quota.usage, `${quota.key} is a budget with no counter`).toBeUndefined();
        continue;
      }
      expect(quota.usage, `${quota.key} has meta.usage`).toBeDefined();
      expect(Number.isInteger(quota.usage?.used) && (quota.usage?.used ?? -1) >= 0, quota.key).toBe(true);
    }
    const users = quotas.find((quota) => quota.key === 'quota.max-users');
    expect(users?.usage?.counter).toBe('count');
    expect(users?.usage?.used ?? 0, 'the admin and the member hold seats').toBeGreaterThanOrEqual(2);

    const calls = quotaReadOf(await call(request, admin, 'GET', '/api/admin/settings/quota.api-calls-per-day'));
    expect(calls.usage?.counter).toBe('period');
    const day = utcDay();
    expect(Date.parse(calls.usage?.periodStart ?? '')).toBe(day.start);
    expect(Date.parse(calls.usage?.periodEnd ?? '')).toBe(day.end);

    const fields = quotaReadOf(await call(request, admin, 'GET', '/api/admin/settings/quota.max-fields-per-collection'));
    expect(fields.usage?.per).toBe('collectionId');

    const notQuota = await call(request, admin, 'GET', '/api/admin/settings/query.page-size.default');
    expect(notQuota.status).toBe(200);
    expect(quotaReadOf(notQuota).usage, 'only quotas carry usage').toBeUndefined();
  });

  test('a member cannot read quotas', async ({ request }) => {
    // spec R4: VIEW_SETUP, as every admin settings read; quotas are never client settings
    const list = await call(request, member, 'GET', '/api/admin/settings?filter[category][eq]=quota');
    expect(list.status, JSON.stringify(list.body)).toBe(403);
    const mine = await call(request, member, 'GET', '/api/me/settings/quota.max-users');
    expect(mine.status).toBe(404);
  });

  test('request concurrency is a protected tenancy setting', async ({ request }) => {
    // spec R12, C12: default 10, scopes P T N, protected, admin exposure, integer 1–10000
    const read = await adminRead(request, admin, 'tenancy.request-concurrency');
    expect(read.value === 10 || read.source.scope !== 'default', 'default 10').toBe(true);
    expect(read.definition).toMatchObject({
      default: 10,
      protected: true,
      exposure: 'admin',
      schema: { type: 'integer', minimum: 1, maximum: 10000 },
    });
    expect([...(read.definition?.allowedScopes as string[])].sort()).toEqual(['platform', 'tenant', 'tier']);
    expect(read.definition?.quota, 'not a quota: no counter').toBeUndefined();
  });
});
