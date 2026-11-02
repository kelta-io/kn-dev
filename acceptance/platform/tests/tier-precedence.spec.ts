/**
 * P1.04 — tier defaults and tenant overrides through governor limits
 * (spec: kn-dev/specs/p1/04-settings.md, R2, R5–R7, R9, R11).
 *
 * Kelta Next suite; no case is `@contract` (spec Q15). Every case waits for slices 04, 06, 08,
 * 09a and 10 (support/settings.ts, `SETTINGS_SLICES`).
 * Black-box: HTTP only. Status: not yet run. Environment: see support/settings.ts.
 *
 * Phase 2: Kelta Next serves `/api/governor-limits` from the Phase 2 governor-limits spec (spec
 * Q8, slice p2/06), so every case skips until the stack has built p2/06 (`forSlice('p2/06')`,
 * support/slices.ts, which also tags it `@p2-06`). That spec decides the endpoint's request
 * and answer shapes; these cases assume today's: a plain JSON body, and an answer with `tier`,
 * `limits` and `aiEnabled` attributes. Per spec Q8 a limit is a setting `quota.<key>` with scopes
 * tier and tenant, so a tenant override is a tenant value written through the settings API.
 *
 * Writes need the platform-admin grant (spec C5, Q23) and act on the platform admin's own tenant.
 * Refused writes, and a tier write of the tier the tenant already has, run without
 * ALLOW_MUTATION. The override case changes tenant values and puts them back; it needs
 * ALLOW_MUTATION=1.
 */
import { test, expect, type APIRequestContext } from '@playwright/test';
import {
  gateOnSettingsSlices,
  TIERS,
  admin,
  adminRead,
  call,
  deleteValue,
  expectError,
  member,
  needMutation,
  needPlatform,
  putValue,
  resourceOf,
  restoreValue,
  saveValue,
  until,
  type Client,
  type Tier,
} from '../support/settings';
import { forSlice } from '../support/slices';

gateOnSettingsSlices();

interface LimitsStatus {
  readonly tier: Tier;
  readonly limits: Record<string, unknown>;
  readonly aiEnabled: boolean;
}

/** The tier values the cases check: today's defaults, which the `tiers` catalog seeds (spec Appendix B.3, R11). */
const TIER_DEFAULTS: Record<Tier, { maxReports: number; maxWorkflows: number; aiEnabled: boolean }> = {
  FREE: { maxReports: 10, maxWorkflows: 5, aiEnabled: false },
  PROFESSIONAL: { maxReports: 200, maxWorkflows: 50, aiEnabled: true },
  ENTERPRISE: { maxReports: 2000, maxWorkflows: 500, aiEnabled: true },
  UNLIMITED: { maxReports: 2147483647, maxWorkflows: 2147483647, aiEnabled: true },
};

async function status(request: APIRequestContext, client: Client): Promise<LimitsStatus> {
  const result = await call(request, client, 'GET', '/api/governor-limits', undefined, 'json');
  expect(result.status, JSON.stringify(result.body)).toBe(200);
  return resourceOf(result).attributes as unknown as LimitsStatus;
}

test.describe('tier precedence', forSlice('p2/06'), () => {
  test('governor limits report one of the four tiers', async ({ request }) => {
    // spec R5: the four seeded `tier` rows (Q28)
    expect(TIERS).toContain((await status(request, admin)).tier);
  });

  test('member gets 403 before body validation', async ({ request }) => {
    // spec R2, R6
    const empty = await call(request, member, 'PUT', '/api/governor-limits/tier', {}, 'json');
    expect(empty.status, 'no tier in the body, but the permission check comes first').toBe(403);
    const invalid = await call(request, member, 'PUT', '/api/governor-limits/tier', { tier: 'GOLD' }, 'json');
    expect(invalid.status).toBe(403);
    const limits = await call(request, member, 'PUT', '/api/governor-limits', { maxReports: 1 }, 'json');
    expect(limits.status).toBe(403);
  });

  test('missing tier is 400 MISSING_TIER', async ({ request }) => {
    // spec R6
    const operator = needPlatform();
    for (const body of [{}, { tier: '' }, { tier: '   ' }, { tier: 3 }]) {
      const result = await call(request, operator, 'PUT', '/api/governor-limits/tier', body, 'json');
      expect(expectError(result, 400, 'MISSING_TIER').title, JSON.stringify(body)).toBe('Missing tier');
    }
  });

  test('unknown tier is 400 INVALID_TIER', async ({ request }) => {
    // spec R6: a tier is a seeded `tier` row (Q28)
    const operator = needPlatform();
    const before = await status(request, operator);
    for (const tier of ['GOLD', 'PRO', 'FREEE', 'UNLIMITED!']) {
      const result = await call(request, operator, 'PUT', '/api/governor-limits/tier', { tier }, 'json');
      expect(expectError(result, 400, 'INVALID_TIER').title, tier).toBe('Invalid tier');
    }
    expect((await status(request, operator)).tier, 'a refused write changes nothing').toBe(before.tier);
  });

  test('tier write is trimmed, case-insensitive and answers with the new state', async ({ request }) => {
    // spec R6, R9. Writes the tier the tenant already has, so nothing changes.
    const operator = needPlatform();
    const before = await status(request, operator);
    const result = await call(
      request,
      operator,
      'PUT',
      '/api/governor-limits/tier',
      { tier: `  ${before.tier.toLowerCase()} ` },
      'json',
    );
    expect(result.status, JSON.stringify(result.body)).toBe(200);
    const answered = resourceOf(result).attributes as unknown as LimitsStatus;
    expect(answered.tier).toBe(before.tier);
    expect(answered.limits).toEqual(before.limits);
  });

  test('a tenant override wins over the tier default key by key', async ({ request }) => {
    // spec R7, R9: a tenant value of `quota.max-reports` wins; `quota.max-workflows`, with no
    // tenant value, keeps the tier value.
    const operator = needPlatform();
    needMutation();
    const before = await status(request, operator);
    const defaults = TIER_DEFAULTS[before.tier];
    // A value no tier uses.
    const probe = 7;
    const savedReports = await saveValue(request, operator, 'quota.max-reports', 'tenant');
    const savedWorkflows = await saveValue(request, operator, 'quota.max-workflows', 'tenant');
    try {
      const answered = await putValue(request, operator, 'quota.max-reports', 'tenant', probe);
      expect(answered).toMatchObject({ value: probe, source: { scope: 'tenant' } });
      await deleteValue(request, operator, 'quota.max-workflows', 'tenant');

      const after = await until(
        () => status(request, operator),
        (seen) => seen.limits.maxReports === probe && seen.limits.maxWorkflows === defaults.maxWorkflows,
      );
      expect(after.limits.maxReports, 'the override wins').toBe(probe);
      expect(after.limits.maxWorkflows, 'a key without an override keeps the tier value').toBe(defaults.maxWorkflows);
      const workflows = await adminRead(request, operator, 'quota.max-workflows');
      expect(workflows.source).toEqual({ scope: 'tier', scopeId: before.tier });
    } finally {
      await restoreValue(request, operator, savedReports);
      await restoreValue(request, operator, savedWorkflows);
    }
  });

  test('aiEnabled follows the tier unless overridden', async ({ request }) => {
    // spec R11. `ai.enabled` is kn-ai's setting (Phase 5, Appendix B.3). Before it exists, the
    // governor limits report the tier default.
    const current = await status(request, admin);
    expect(current.limits.aiEnabled, 'limits and the top-level flag agree').toBe(current.aiEnabled);
    const setting = await call(request, admin, 'GET', '/api/admin/settings/ai.enabled');
    if (setting.status === 404) {
      expect(current.aiEnabled).toBe(TIER_DEFAULTS[current.tier].aiEnabled);
      return;
    }
    expect(setting.status, JSON.stringify(setting.body)).toBe(200);
    const read = await adminRead(request, admin, 'ai.enabled');
    expect(current.aiEnabled, 'governor limits report the effective setting').toBe(read.value);
    if (read.source.scope === 'tier') {
      expect(read.value, 'the tier value is the tier default').toBe(TIER_DEFAULTS[current.tier].aiEnabled);
    }
  });
});
