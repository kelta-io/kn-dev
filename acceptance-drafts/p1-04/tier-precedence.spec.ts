/**
 * P1.04 — tier defaults and tenant overrides through today's governor limits
 * (spec: kn-dev/specs/p1/04-settings.md).
 *
 * Draft for kn-acceptance `platform/`. Black-box: HTTP only. Status: not yet run.
 * Covers R5, R6, R7, R9 and R11 on today's stack. The new stack serves `/api/governor-limits`
 * from Phase 2 (quotas catalog, spec Q8), so with STACK=kn these cases run only when KN_PHASE
 * is 2 or more. Environment: see support.ts.
 *
 * Writes need MANAGE_TENANTS, which only a platform admin has, so the write cases act on the
 * platform admin's own tenant (the system tenant). The cases that only send refused requests,
 * or write the tier the tenant already has, run without ALLOW_MUTATION. The override case
 * changes the governor limits and restores them; it needs ALLOW_MUTATION=1.
 */
import { test, expect, type APIRequestContext } from '@playwright/test';
import {
  ALLOW_MUTATION,
  KN_PHASE,
  STACK,
  SYSTEM_TENANT_ID,
  TIERS,
  TIER_DEFAULTS,
  admin,
  call,
  expectError,
  isRecord,
  member,
  ownTenantId,
  platform,
  resourceOf,
  type Client,
  type Tier,
} from './support';

interface LimitsStatus {
  readonly tier: Tier;
  readonly limits: Record<string, unknown>;
  readonly aiEnabled: boolean;
}

async function status(request: APIRequestContext, client: Client): Promise<LimitsStatus> {
  const result = await call(request, client, 'GET', '/api/governor-limits', undefined, 'json');
  expect(result.status, JSON.stringify(result.body)).toBe(200);
  return resourceOf(result).attributes as unknown as LimitsStatus;
}

/** The raw override bag on the tenant row (`tenants.limits`), not the merged view. */
async function rawOverrides(request: APIRequestContext, client: Client, tenantId: string): Promise<Record<string, unknown> | null> {
  const row = resourceOf(await call(request, client, 'GET', `/api/tenants/${tenantId}`));
  return isRecord(row.attributes.limits) ? row.attributes.limits : null;
}

test.describe('tier precedence', () => {
  test.skip(STACK === 'kn' && KN_PHASE < 2, 'new stack serves governor limits from Phase 2; set KN_PHASE=2');

  test('governor limits report one of the four tiers', async ({ request }) => {
    // spec R5 — TenantTierQuotas.java:18-32; GovernorLimitsController.java:290-296
    const current = await status(request, admin);
    expect(TIERS).toContain(current.tier);
  });

  test('member gets 403 before body validation', async ({ request }) => {
    // spec R2, R6 — GovernorLimitsController.java:94-113, :195
    const empty = await call(request, member, 'PUT', '/api/governor-limits/tier', {}, 'json');
    expect(empty.status, 'no tier in the body, but the permission check comes first').toBe(403);
    const invalid = await call(request, member, 'PUT', '/api/governor-limits/tier', { tier: 'GOLD' }, 'json');
    expect(invalid.status).toBe(403);
    const limits = await call(request, member, 'PUT', '/api/governor-limits', { maxReports: 1 }, 'json');
    expect(limits.status).toBe(403);
  });

  test('missing tier is 400 MISSING_TIER', async ({ request }) => {
    // spec R6 — GovernorLimitsController.java:196-201
    test.skip(platform === null, 'needs PLATFORM_BASE_URL and PLATFORM_TOKEN (MANAGE_TENANTS)');
    if (platform === null) return;
    for (const body of [{}, { tier: '' }, { tier: '   ' }, { tier: 3 }]) {
      const result = await call(request, platform, 'PUT', '/api/governor-limits/tier', body, 'json');
      const error = expectError(result, 400, 'MISSING_TIER');
      expect(error.title).toBe('Missing tier');
    }
  });

  test('unknown tier is 400 INVALID_TIER', async ({ request }) => {
    // spec R6 — GovernorLimitsController.java:202-210
    test.skip(platform === null, 'needs PLATFORM_BASE_URL and PLATFORM_TOKEN (MANAGE_TENANTS)');
    if (platform === null) return;
    const before = await status(request, platform);
    for (const tier of ['GOLD', 'PRO', 'FREEE', 'UNLIMITED!']) {
      const result = await call(request, platform, 'PUT', '/api/governor-limits/tier', { tier }, 'json');
      const error = expectError(result, 400, 'INVALID_TIER');
      expect(error.title).toBe('Invalid tier');
    }
    expect((await status(request, platform)).tier, 'a refused write changes nothing').toBe(before.tier);
  });

  test('tier write is trimmed, case-insensitive and answers with the new state', async ({ request }) => {
    // spec R6, R9 — GovernorLimitsController.java:202, :216-220. Writes the tier the tenant
    // already has, so nothing changes.
    test.skip(platform === null, 'needs PLATFORM_BASE_URL and PLATFORM_TOKEN (MANAGE_TENANTS)');
    if (platform === null) return;
    const before = await status(request, platform);
    const result = await call(
      request,
      platform,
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
    // spec R7, R9 — TenantTierQuotas.java:144-158; GovernorLimitsController.java:230-251
    test.skip(!ALLOW_MUTATION, 'changes governor limits; set ALLOW_MUTATION=1');
    test.skip(platform === null, 'needs PLATFORM_BASE_URL and PLATFORM_TOKEN (MANAGE_TENANTS)');
    if (platform === null) return;

    const original = await rawOverrides(request, platform, SYSTEM_TENANT_ID);
    const before = await status(request, platform);
    const tierDefaults = TIER_DEFAULTS[before.tier];
    // A value no tier uses, on a limit no Phase 1 journey creates many of.
    const probe = 7;
    const overrides = { ...(original ?? {}), maxReports: probe };
    delete (overrides as Record<string, unknown>).maxWorkflows;
    try {
      const write = await call(request, platform, 'PUT', '/api/governor-limits', overrides, 'json');
      expect(write.status, JSON.stringify(write.body)).toBe(200);
      const answered = resourceOf(write).attributes as unknown as LimitsStatus;
      expect(answered.limits.maxReports, 'the override wins').toBe(probe);
      expect(answered.limits.maxWorkflows, 'a key without an override keeps the tier default').toBe(
        tierDefaults.maxWorkflows,
      );

      // A null override is ignored today (spec C13 changes this on the new stack).
      const withNull = await call(request, platform, 'PUT', '/api/governor-limits', { ...overrides, maxReports: null }, 'json');
      expect(withNull.status).toBe(200);
      expect((resourceOf(withNull).attributes as unknown as LimitsStatus).limits.maxReports).toBe(tierDefaults.maxReports);
    } finally {
      // PUT replaces the whole bag (GovernorLimitsRepository.java:46-47). A tenant that had no
      // bag gets `{}`, which reads the same.
      const restore = await call(request, platform, 'PUT', '/api/governor-limits', original ?? {}, 'json');
      expect(restore.status, `restore failed: ${JSON.stringify(restore.body)}`).toBe(200);
    }
  });

  test('aiEnabled follows the tier unless overridden', async ({ request }) => {
    // spec R11 — TenantTierQuotas.java:62-141; GovernorLimitsController.java:170
    const tenantId = await ownTenantId(request, admin);
    const current = await status(request, admin);
    const raw = await rawOverrides(request, admin, tenantId);
    const override = raw?.aiEnabled;
    const expected = typeof override === 'boolean' ? override : TIER_DEFAULTS[current.tier].aiEnabled;
    expect(current.aiEnabled).toBe(expected);
    expect(current.limits.aiEnabled).toBe(expected);
  });
});
