/**
 * P2.06 — the tier admin API (spec: kn-dev/specs/p2/06-quotas-tiers.md → Tier admin API, C9,
 * R3, R9, §5 Q3).
 *
 * Kelta Next suite. Every case is `forSlice('p2/06')` (tag `@p2-06`) and needs the Phase 1
 * settings slices (support/settings.ts). Black-box: HTTP only. Environment: see
 * support/settings.ts.
 *
 * Tiers are platform data: every case that creates one deletes it again, and the cases that
 * create tiers or move tenant A need PLATFORM_TOKEN and ALLOW_MUTATION=1. Tier codes are unique
 * per run (`ACC_P206_…`).
 */
import { test, expect } from '@playwright/test';
import {
  gateOnSettingsSlices,
  TIERS,
  admin,
  call,
  expectError,
  needMutation,
  needPlatform,
  putValue,
  resourceOf,
  resourcesOf,
} from '../support/settings';
import {
  clearTenantValue,
  dropTier,
  editionOf,
  postTier,
  restoreTenantValue,
  saveTenantValue,
  setEdition,
  tenantAId,
  tenantSetting,
  tierPath,
  uniqueTierCode,
} from '../support/quotas';
import { forSlice } from '../support/slices';

gateOnSettingsSlices();

test.describe('P2.06 tiers', forSlice('p2/06'), () => {
  test('only a platform admin reaches tiers', async ({ request }) => {
    // spec R3, R9: 403 before the body is read, for reads and writes
    const code = uniqueTierCode();
    const list = await call(request, admin, 'GET', tierPath());
    expect(list.status, JSON.stringify(list.body)).toBe(403);
    const one = await call(request, admin, 'GET', tierPath('FREE'));
    expect(one.status).toBe(403);
    const created = await postTier(request, admin, { code, label: 'Nope' });
    expect(created.status).toBe(403);
    const malformed = await call(request, admin, 'POST', tierPath(), { data: { type: 'tiers' } });
    expect(malformed.status, 'the grant check comes first').toBe(403);
    const renamed = await call(request, admin, 'PATCH', tierPath('FREE'), {
      data: { type: 'tiers', id: 'FREE', attributes: { label: 'Nope' } },
    });
    expect(renamed.status).toBe(403);
    const deleted = await call(request, admin, 'DELETE', tierPath('FREE'));
    expect(deleted.status).toBe(403);

    const operator = needPlatform();
    const seen = resourcesOf(await call(request, operator, 'GET', tierPath())).map((tier) => tier.id);
    for (const tier of TIERS) {
      expect(seen, 'the four seeded tiers').toContain(tier);
    }
  });

  test('a tier is created, renamed and deleted', async ({ request }) => {
    // spec C9: code upper-cased and immutable, Location, label only on PATCH, 204 then 404
    const operator = needPlatform();
    needMutation();
    const code = uniqueTierCode();
    try {
      const created = await postTier(request, operator, { code: ` ${code.toLowerCase()} `, label: 'Acceptance tier' });
      expect(created.status, JSON.stringify(created.body)).toBe(201);
      const tier = resourceOf(created);
      expect(tier.type).toBe('tiers');
      expect(tier.id).toBe(code);
      expect(tier.attributes).toMatchObject({ code, label: 'Acceptance tier' });

      const renamed = await call(request, operator, 'PATCH', tierPath(code), {
        data: { type: 'tiers', id: code, attributes: { label: 'Renamed tier' } },
      });
      expect(renamed.status, JSON.stringify(renamed.body)).toBe(200);
      expect(resourceOf(renamed).attributes.label).toBe('Renamed tier');

      const recoded = await call(request, operator, 'PATCH', tierPath(code), {
        data: { type: 'tiers', id: code, attributes: { code: `${code}_X` } },
      });
      expect(expectError(recoded, 400, 'immutable').source?.pointer).toBe('/data/attributes/code');

      const deleted = await call(request, operator, 'DELETE', tierPath(code));
      expect(deleted.status, JSON.stringify(deleted.body)).toBe(204);
      const gone = await call(request, operator, 'GET', tierPath(code));
      expect(gone.status).toBe(404);
    } finally {
      await dropTier(request, operator, code);
    }
  });

  test('a duplicate or malformed code is refused', async ({ request }) => {
    // spec C9: 409 DUPLICATE (case-insensitive, after upper-casing); 400 pattern
    const operator = needPlatform();
    const duplicate = await postTier(request, operator, { code: 'professional', label: 'Again' });
    expectError(duplicate, 409, 'DUPLICATE');
    for (const code of ['1ST', 'WITH SPACE', 'DASH-ED', '']) {
      const result = await postTier(request, operator, { code, label: 'Bad' });
      expect(result.status, `${JSON.stringify(code)}: ${JSON.stringify(result.body)}`).toBe(400);
    }
  });

  test('a tier in use cannot be deleted', async ({ request }) => {
    // spec C9, §5 Q3: 409 TIER_IN_USE while a tenant's edition or tenancy.default-tier names it
    const operator = needPlatform();
    const tenantId = await tenantAId(request, admin);
    const edition = await editionOf(request, operator, tenantId);
    const inUse = await call(request, operator, 'DELETE', tierPath(edition));
    const error = expectError(inUse, 409, 'TIER_IN_USE');
    expect(Number(error.meta?.tenants), 'at least tenant A').toBeGreaterThanOrEqual(1);
    const fallback = await call(request, operator, 'DELETE', tierPath('PROFESSIONAL'));
    expectError(fallback, 409, 'TIER_IN_USE');
    const still = await call(request, operator, 'GET', tierPath(edition));
    expect(still.status).toBe(200);
  });

  test("a new tier's values apply to its tenants", async ({ request }) => {
    // spec C9: a new tier has no values; its tier values are tier-scope setting values; its
    // tenants resolve from them; deleting the tier removes them
    const operator = needPlatform();
    needMutation();
    const tenantId = await tenantAId(request, admin);
    const before = await editionOf(request, operator, tenantId);
    const saved = await saveTenantValue(request, operator, tenantId, 'quota.max-collections');
    const code = uniqueTierCode();
    try {
      const created = await postTier(request, operator, { code, label: 'Acceptance tier' });
      expect(created.status, JSON.stringify(created.body)).toBe(201);
      await clearTenantValue(request, operator, tenantId, 'quota.max-collections');
      await putValue(request, operator, 'quota.max-collections', 'tier', 3, code);
      await setEdition(request, operator, tenantId, code);

      const read = await tenantSetting(request, operator, tenantId, 'quota.max-collections');
      expect(read.source).toEqual({ scope: 'tier', scopeId: code });
      expect(read.value).toBe(3);
      const users = await tenantSetting(request, operator, tenantId, 'quota.max-users');
      expect(users.source.scope, 'no tier value: platform value or default').not.toBe('tier');

      const inUse = await call(request, operator, 'DELETE', tierPath(code));
      expectError(inUse, 409, 'TIER_IN_USE');
    } finally {
      await setEdition(request, operator, tenantId, before);
      await restoreTenantValue(request, operator, saved);
      await dropTier(request, operator, code);
    }
    const gone = await call(request, operator, 'GET', tierPath(code));
    expect(gone.status, 'deleted with its values once no tenant uses it').toBe(404);
  });
});
