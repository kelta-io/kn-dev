/**
 * P2.06 — tier values and tenant values of the quotas (spec: kn-dev/specs/p2/06-quotas-tiers.md,
 * R1–R3, R9–R11, R14, C2, C7, C14; first written for kn-dev/specs/p1/04-settings.md R2, R5–R7,
 * R9, which slice p2/06 now carries).
 *
 * Kelta Next suite. Every case is `forSlice('p2/06')` (tag `@p2-06`) and needs the Phase 1
 * settings slices (support/settings.ts, `SETTINGS_SLICES`). Black-box: HTTP only. Environment:
 * see support/settings.ts.
 *
 * The governor-limits endpoints are gone (spec C7): a tenant's limits are the effective values of
 * the `quota.*` settings, its tier is its `edition`, written through the platform tenant API, and
 * a platform admin reads and writes tenant A's values under `/api/admin/tenants/{id}/…`. The
 * platform admin signs in to another tenant. Cases that change tenant A's edition or values put
 * them back and need ALLOW_MUTATION=1. The `aiEnabled` case of spec p1/04 R11 moved to kn-ai
 * (Phase 5): `ai.enabled` is that module's setting.
 */
import { test, expect } from '@playwright/test';
import {
  gateOnSettingsSlices,
  TIERS,
  admin,
  call,
  expectError,
  member,
  needMutation,
  needPlatform,
  until,
  valueBody,
  writeValue,
} from '../support/settings';
import {
  CORE_QUOTAS,
  QUOTA_KEYS,
  editionOf,
  patchEdition,
  restoreTenantValue,
  saveTenantValue,
  seededValue,
  setEdition,
  setTenantValue,
  clearTenantValue,
  tenantAId,
  tenantSetting,
} from '../support/quotas';
import { forSlice } from '../support/slices';

gateOnSettingsSlices();

test.describe('P2.06 tier precedence', forSlice('p2/06'), () => {
  test("a tenant's quotas resolve from its tier", async ({ request }) => {
    // spec R1, R10: with no tenant value, each core quota is its tier's seeded value
    const operator = needPlatform();
    const tenantId = await tenantAId(request, admin);
    const edition = await editionOf(request, operator, tenantId);
    expect(TIERS as readonly string[], 'tenant A is on a seeded tier').toContain(edition);
    for (const key of QUOTA_KEYS) {
      const read = await tenantSetting(request, operator, tenantId, key);
      if (read.source.scope === 'tenant') {
        continue; // another suite's override; precedence is the next case's
      }
      const seeded = seededValue(key, edition);
      if (seeded === undefined) {
        // No tier value is seeded (`quota.api-calls-per-day`, spec p2/18): the default applies.
        expect(read.source, key).toEqual({ scope: 'default' });
        expect(read.value, key).toEqual(CORE_QUOTAS[key].default);
        continue;
      }
      expect(read.source, key).toEqual({ scope: 'tier', scopeId: edition });
      expect(read.value, key).toEqual(seeded);
    }
  });

  test('a tenant value wins over the tier value key by key', async ({ request }) => {
    // spec R1, R11: a tenant value of `quota.max-collections` wins; `quota.max-users`, with no
    // tenant value, keeps the tier value
    const operator = needPlatform();
    needMutation();
    const tenantId = await tenantAId(request, admin);
    const edition = await editionOf(request, operator, tenantId);
    const savedCollections = await saveTenantValue(request, operator, tenantId, 'quota.max-collections');
    const savedUsers = await saveTenantValue(request, operator, tenantId, 'quota.max-users');
    try {
      const probe = 7; // a value no tier uses
      await setTenantValue(request, operator, tenantId, 'quota.max-collections', probe);
      await clearTenantValue(request, operator, tenantId, 'quota.max-users');

      const collections = await tenantSetting(request, operator, tenantId, 'quota.max-collections');
      expect(collections.value, 'the tenant value wins').toBe(probe);
      expect(collections.source.scope).toBe('tenant');
      const users = await until(
        () => tenantSetting(request, operator, tenantId, 'quota.max-users'),
        (seen) => seen.source.scope === 'tier',
      );
      expect(users.source, 'a key without a tenant value keeps the tier value').toEqual({
        scope: 'tier',
        scopeId: edition,
      });
      expect(users.value).toEqual(seededValue('quota.max-users', edition));

      // The tenant's own admin sees the same effective values through its own read.
      const own = await call(request, admin, 'GET', '/api/admin/settings/quota.max-collections');
      expect(own.status, JSON.stringify(own.body)).toBe(200);
    } finally {
      await restoreTenantValue(request, operator, savedCollections);
      await restoreTenantValue(request, operator, savedUsers);
    }
  });

  test("a tier change moves the tenant's limits", async ({ request }) => {
    // spec R2, R11, R14, C7: the edition, written through the platform tenant API, trimmed and
    // case-insensitive; the quotas follow on the next read on any replica
    const operator = needPlatform();
    needMutation();
    const tenantId = await tenantAId(request, admin);
    const before = await editionOf(request, operator, tenantId);
    const target = before === 'FREE' ? 'ENTERPRISE' : 'FREE';
    const saved = await saveTenantValue(request, operator, tenantId, 'quota.max-users');
    try {
      await clearTenantValue(request, operator, tenantId, 'quota.max-users');
      const result = await patchEdition(request, operator, tenantId, `  ${target.toLowerCase()} `);
      expect(result.status, JSON.stringify(result.body)).toBe(200);
      expect(await editionOf(request, operator, tenantId)).toBe(target);
      const after = await until(
        () => tenantSetting(request, operator, tenantId, 'quota.max-users'),
        (seen) => seen.source.scopeId === target,
      );
      expect(after.source).toEqual({ scope: 'tier', scopeId: target });
      expect(after.value).toBe(seededValue('quota.max-users', target));
    } finally {
      await setEdition(request, operator, tenantId, before);
      await restoreTenantValue(request, operator, saved);
    }
  });

  test('UNLIMITED has no limits', async ({ request }) => {
    // spec C2: an unlimited quota is `null`, never 2147483647
    const operator = needPlatform();
    needMutation();
    const tenantId = await tenantAId(request, admin);
    const before = await editionOf(request, operator, tenantId);
    const saved = await saveTenantValue(request, operator, tenantId, 'quota.max-users');
    try {
      await clearTenantValue(request, operator, tenantId, 'quota.max-users');
      await setEdition(request, operator, tenantId, 'UNLIMITED');
      for (const key of QUOTA_KEYS) {
        const read = await tenantSetting(request, operator, tenantId, key);
        if (read.source.scope === 'tier') {
          expect(read.value, key).toBeNull();
        }
      }
    } finally {
      await setEdition(request, operator, tenantId, before);
      await restoreTenantValue(request, operator, saved);
    }
  });

  test('an unknown edition is 400 enum', async ({ request }) => {
    // spec C7 (was MISSING_TIER / INVALID_TIER): the edition names a tier row
    const operator = needPlatform();
    const tenantId = await tenantAId(request, admin);
    const before = await editionOf(request, operator, tenantId);
    for (const edition of ['GOLD', 'FREEE', 'UNLIMITED!']) {
      const result = await patchEdition(request, operator, tenantId, edition);
      const error = expectError(result, 400, 'enum');
      expect(error.source?.pointer, edition).toBe('/data/attributes/edition');
    }
    expect(await editionOf(request, operator, tenantId), 'a refused write changes nothing').toBe(before);
  });

  test('a tenant admin cannot write its own quota', async ({ request }) => {
    // spec R3, R9, C14: quotas are protected; the permission check comes before the body
    const tenantAdmin = await writeValue(request, admin, 'quota.max-users', 'tenant', valueBody(1000000));
    expect(tenantAdmin.status, JSON.stringify(tenantAdmin.body)).toBe(403);
    const invalid = await writeValue(request, admin, 'quota.max-users', 'tenant', valueBody('lots'));
    expect(invalid.status, 'the grant check runs before the schema').toBe(403);
    const asMember = await writeValue(request, member, 'quota.max-users', 'tenant', {});
    expect(asMember.status).toBe(403);
    const tenantId = await tenantAId(request, admin);
    const nested = await call(request, admin, 'GET', `/api/admin/tenants/${tenantId}/settings/quota.max-users`);
    expect(nested.status, 'the tenant routes are platform-admin only, even for the own tenant').toBe(403);
  });
});
