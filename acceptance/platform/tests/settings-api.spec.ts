/**
 * P1.04 — the settings API: precedence, validation, permissions, exposure
 * (spec: kn-dev/specs/p1/04-settings.md, §1 contracts).
 *
 * Kelta Next suite (spec Q15). Every case waits for slices 04, 06, 08,
 * 09a and 10 (support/settings.ts, `SETTINGS_SLICES`).
 * Black-box: HTTP only. Status (2026-11-02): `map settings are client settings` (p2/05) passed on a
 * local p2/05 stack, with MEMBER_TOKEN set to the admin's token; the other cases have not run.
 * Environment: see support/settings.ts.
 * Covers R1–R4, R6, R7, R9, R10, R12, R13 and C2–C6, C8, C13, C14, C18–C20.
 *
 * Most cases use the seeded core setting `query.page-size.default` (integer 1–1000, default 20,
 * `client` exposure; scopes platform, tier and tenant in Phase 1). Cases that write a platform
 * or tier value need a platform admin and ALLOW_MUTATION=1, because those values apply to every
 * tenant on the stack; they put back what was there. Every case removes the tenant values it
 * wrote. Cases and steps that write a profile or user value wait for those values (spec Q29).
 */
import { test, expect } from '@playwright/test';
import {
  gateOnSettingsSlices,
  PAGE_SIZE_SCOPES,
  PROFILE_USER_IDS,
  PROFILE_USER_VALUES,
  SEEDED,
  TIERS,
  WAITS,
  admin,
  adminRead,
  anonymous,
  call,
  chainEntry,
  checkCallers,
  deleteValue,
  effectiveOf,
  effectivesOf,
  errorsOf,
  expectError,
  isRecord,
  meRead,
  member,
  needMutation,
  needPlatform,
  needPortal,
  needProfileUser,
  needTenantB,
  ownTenantId,
  platform,
  putValue,
  removeValue,
  resourcesOf,
  restoreValue,
  saveValue,
  until,
  valueBody,
  writeValue,
  type ApiError,
  type EffectiveSetting,
  type Scope,
} from '../support/settings';
import { forSlice } from '../support/slices';

gateOnSettingsSlices();

const PAGE = 'query.page-size.default';
const PAGE_DEFAULT = 20;
/** `client` exposure, scopes platform and tier only. */
const HTTP_MAX = 'query.page-size.max-http';
/** `admin` exposure, protected, scopes platform, tier and tenant. */
const PROTECTED = 'db.tenant-tx.statement-timeout-ms';
/** `platform` exposure. */
const PLATFORM_ONLY = 'settings.value-max-bytes';
/** `admin` exposure, scopes platform and tenant, string with a pattern and a maxLength. */
const LOCALE = 'users.locale.default';
/** `admin` exposure, scopes platform and tenant, string checked by a validator hook. */
const TIMEZONE = 'users.timezone.default';
/** Every key a case here may write at tenant scope; afterEach removes them. */
const TENANT_KEYS = [PAGE, LOCALE, TIMEZONE];

function requestIdOf(error: ApiError): unknown {
  return isRecord(error.meta) ? error.meta.requestId : undefined;
}

test.describe('settings API', () => {
  test.beforeAll(async ({ playwright }) => {
    const context = await playwright.request.newContext();
    try {
      await checkCallers(context);
    } finally {
      await context.dispose();
    }
  });

  test.afterEach(async ({ request }) => {
    // Leave no tenant, profile or user value behind, whatever the case did.
    for (const key of TENANT_KEYS) await removeValue(request, admin, key, 'tenant');
    if (PROFILE_USER_IDS !== null) {
      await removeValue(request, admin, PAGE, 'profile', PROFILE_USER_IDS.profileId);
      await call(request, member, 'DELETE', `/api/me/settings/${PAGE}`);
    }
  });

  test('a tenant value round-trips with its JSON type', async ({ request }) => {
    // spec R1. Phase 1 seeds no tenant-scope setting of type boolean, array or object.
    expect((await putValue(request, admin, PAGE, 'tenant', 42)).value).toBe(42);
    const number = await until(() => adminRead(request, admin, PAGE), (read) => read.value === 42);
    expect(number.value, 'a number stays a number').toBe(42);
    expect(number.source.scope).toBe('tenant');

    expect((await putValue(request, admin, LOCALE, 'tenant', 'de_DE')).value).toBe('de_DE');
    const text = await until(() => adminRead(request, admin, LOCALE), (read) => read.value === 'de_DE');
    expect(text.value, 'a string stays a string').toBe('de_DE');
  });

  test('a write answers the stored value', async ({ request }) => {
    // spec R9, as spec p2/40 → Settings changed it: a write answers the `setting-values` resource
    // it stored; the effective setting is the read's
    const answered = await putValue(request, admin, PAGE, 'tenant', 37);
    expect(answered).toMatchObject({ key: PAGE, scope: 'tenant', value: 37 });
    const read = await until(() => adminRead(request, admin, PAGE), (seen) => seen.value === 37);
    expect(read.source.scope).toBe('tenant');
  });

  test('member cannot write a tenant value', async ({ request }) => {
    // spec R2, C5
    await putValue(request, admin, PAGE, 'tenant', 43);
    await until(() => adminRead(request, admin, PAGE), (read) => read.value === 43);
    expectError(await writeValue(request, member, PAGE, 'tenant', valueBody(99)), 403, 'FORBIDDEN');
    const removed = await removeValue(request, member, PAGE, 'tenant', undefined, admin);
    expect(removed, 'the admin lists the stored value').not.toBeNull();
    if (removed !== null) expectError(removed, 403, 'FORBIDDEN');
    expect((await adminRead(request, admin, PAGE)).value, 'nothing was stored or removed').toBe(43);
  });

  test('permission is checked before the body', async ({ request }) => {
    // spec R2; write checks step 4 (permission) before step 6 (size and schema)
    for (const body of ['{"data":', { data: { type: 'setting-values' } }, valueBody('not a number'), valueBody(10 ** 9)]) {
      const write = await writeValue(request, member, PAGE, 'tenant', body);
      expect(write.status, `${JSON.stringify(body)}: ${JSON.stringify(write.body)}`).toBe(403);
    }
  });

  test('anonymous settings read is 401', async ({ request }) => {
    // spec R3. The tenant IP allowlist is the setting `edge.ip-allowlist.cidrs` (Appendix B.1);
    // sign-in is checked before the key, so its path is refused whether or not it is seeded yet.
    const paths = [
      '/api/me/settings',
      `/api/me/settings/${PAGE}`,
      '/api/admin/settings',
      `/api/admin/settings/${PAGE}`,
      '/api/admin/settings/edge.ip-allowlist.cidrs',
      '/api/setting-values',
    ];
    for (const path of paths) {
      const result = await call(request, anonymous, 'GET', path);
      expect(result.status, path).toBe(401);
    }
  });

  test('a value in one tenant is invisible in another', async ({ request }) => {
    // spec R4
    const other = needTenantB();
    expect(await ownTenantId(request, other), 'tenant B is not tenant A').not.toBe(await ownTenantId(request, admin));
    const bBefore = await adminRead(request, other, PAGE);
    await putValue(request, admin, PAGE, 'tenant', 61);
    await until(() => adminRead(request, admin, PAGE), (read) => read.value === 61);

    const bAfter = await adminRead(request, other, PAGE);
    expect(bAfter.value).toEqual(bBefore.value);
    expect(bAfter.source).toEqual(bBefore.source);

    const aRows = resourcesOf(await call(request, admin, 'GET', `/api/setting-values?filter[key][eq]=${PAGE}`));
    expect(aRows.length, "tenant A's generic list shows its value").toBeGreaterThanOrEqual(1);
    const bList = await call(request, other, 'GET', `/api/setting-values?filter[key][eq]=${PAGE}`);
    expect(bList.status, JSON.stringify(bList.body)).toBe(200);
    const bIds = new Set(resourcesOf(bList).map((row) => row.id));
    for (const row of aRows) {
      expect(bIds.has(row.id), `tenant B lists tenant A's row ${row.id}`).toBe(false);
      const direct = await call(request, other, 'GET', `/api/setting-values/${row.id}`);
      expect(direct.status, "another tenant's row is 404, not 403").toBe(404);
    }
  });

  test('unknown tier code is 400', async ({ request }) => {
    // spec R6, write check 5: the tier code names no `tier` row. Refused writes change nothing,
    // so the case needs no ALLOW_MUTATION.
    const operator = needPlatform();
    for (const tier of ['GOLD', 'FREEE']) {
      const result = await writeValue(request, operator, PAGE, 'tier', valueBody(30), tier);
      // The field-error shape of spec 03 R10: the code is the constraint, at the body's member.
      const error = expectError(result, 400, 'enum');
      expect(error.source?.pointer).toBe('/data/attributes/tier');
    }
  });

  test('precedence chain user to default', async ({ request }) => {
    // spec R7, C2: user → profile → tenant → tier → platform → default. Phase 1 runs the tenant
    // to default steps; the user and profile steps join when those values land (spec Q29).
    const operator = needPlatform();
    needMutation();

    const start = await adminRead(request, admin, PAGE);
    const tier = chainEntry(start, 'tier')?.scopeId;
    expect(TIERS as readonly string[], 'the chain names the tenant tier').toContain(tier);
    if (tier === undefined) return;
    const tenantId = await ownTenantId(request, admin);
    const savedPlatform = await saveValue(request, operator, PAGE, 'platform');
    const savedTier = await saveValue(request, operator, PAGE, 'tier', tier);

    interface Step {
      readonly value: number;
      readonly scope: Scope;
      readonly scopeId: string;
      readonly remove: () => Promise<void>;
    }
    const steps: Step[] = [];
    try {
      await putValue(request, operator, PAGE, 'platform', 25);
      await putValue(request, operator, PAGE, 'tier', 30, tier);
      await putValue(request, admin, PAGE, 'tenant', 40);
      if (PROFILE_USER_VALUES) {
        const { userId, profileId } = needProfileUser();
        await putValue(request, admin, PAGE, 'profile', 45, profileId);
        const own = await call(request, member, 'PUT', `/api/me/settings/${PAGE}`, valueBody(50));
        expect(own.status, JSON.stringify(own.body)).toBe(200);
        steps.push(
          {
            value: 50,
            scope: 'user',
            scopeId: userId,
            remove: async () => {
              expect((await call(request, member, 'DELETE', `/api/me/settings/${PAGE}`)).status).toBe(204);
            },
          },
          {
            value: 45,
            scope: 'profile',
            scopeId: profileId,
            remove: () => deleteValue(request, admin, PAGE, 'profile', profileId),
          },
        );
      }
      steps.push(
        { value: 40, scope: 'tenant', scopeId: tenantId, remove: () => deleteValue(request, admin, PAGE, 'tenant') },
        { value: 30, scope: 'tier', scopeId: tier, remove: () => deleteValue(request, operator, PAGE, 'tier', tier) },
        { value: 25, scope: 'platform', scopeId: 'platform', remove: () => deleteValue(request, operator, PAGE, 'platform') },
      );

      for (const step of steps) {
        const seen = await until(() => meRead(request, member, PAGE), (read) => read.value === step.value);
        expect(seen.value, `effective value with ${step.scope} set`).toBe(step.value);
        expect(seen.source).toEqual({ scope: step.scope, scopeId: step.scopeId });
        await step.remove();
      }
      const last = await until(() => meRead(request, member, PAGE), (read) => read.source.scope === 'default');
      expect(last.value).toBe(PAGE_DEFAULT);
      expect(last.source.scope).toBe('default');
    } finally {
      await restoreValue(request, operator, savedTier);
      await restoreValue(request, operator, savedPlatform);
    }
  });

  test('admin read shows source and chain', async ({ request }) => {
    // spec C6; the read document in §1
    await putValue(request, admin, PAGE, 'tenant', 44);
    const read = await until(() => adminRead(request, admin, PAGE), (seen) => seen.value === 44);
    expect(read.source).toEqual({ scope: 'tenant', scopeId: await ownTenantId(request, admin) });
    expect(read.chain?.map((entry) => entry.scope), 'allowed scopes in resolution order, then the default').toEqual([
      'tenant',
      'tier',
      'platform',
      'default',
    ]);
    expect(chainEntry(read, 'tenant')).toMatchObject({ set: true, value: 44 });
    expect(TIERS as readonly string[]).toContain(chainEntry(read, 'tier')?.scopeId);
    expect(chainEntry(read, 'platform')?.scopeId).toBe('platform');
    expect(read.chain?.at(-1)).toEqual({ scope: 'default', value: PAGE_DEFAULT });
    expect(read.definition).toMatchObject({
      exposure: 'client',
      writePermission: 'CUSTOMIZE_APPLICATION',
      userEditable: PROFILE_USER_VALUES,
      protected: false,
      owner: 'core',
      default: PAGE_DEFAULT,
    });
    expect([...((read.definition?.allowedScopes as string[] | undefined) ?? [])].sort()).toEqual(
      [...PAGE_SIZE_SCOPES].sort(),
    );

    if (PROFILE_USER_VALUES) {
      const { profileId } = needProfileUser();
      const preview = await adminRead(request, admin, PAGE, `?profileId=${encodeURIComponent(profileId)}`);
      expect(preview.chain?.map((entry) => entry.scope), '?profileId= adds the profile entry').toEqual([
        'profile',
        'tenant',
        'tier',
        'platform',
        'default',
      ]);
    }
  });

  test('me lists client settings only', async ({ request }) => {
    // spec C6
    const result = await call(request, member, 'GET', '/api/me/settings');
    expect(result.status, JSON.stringify(result.body)).toBe(200);
    const items = effectivesOf(result);
    const keys = items.map((item) => item.key);
    expect(keys).toContain(PAGE);
    expect(keys).toContain(HTTP_MAX);
    for (const seeded of SEEDED.filter((item) => item.exposure !== 'client')) {
      expect(keys, `${seeded.key} is ${seeded.exposure}`).not.toContain(seeded.key);
    }
    for (const item of items) {
      expect(Object.keys(item).sort(), 'me items carry key, value and source only').toEqual(['key', 'source', 'value']);
    }
    const filtered = await call(request, member, 'GET', `/api/me/settings?filter[key][in]=${PAGE},${PROTECTED}`);
    expect(filtered.status, JSON.stringify(filtered.body)).toBe(200);
    expect(effectivesOf(filtered).map((item) => item.key)).toEqual([PAGE]);
  });

  test('me hides admin keys as 404', async ({ request }) => {
    // spec C6; error table: a key that is not `client` on /api/me/settings
    for (const key of [PROTECTED, LOCALE, PLATFORM_ONLY, 'no.such-key']) {
      const error = expectError(await call(request, member, 'GET', `/api/me/settings/${key}`), 404, 'NOT_FOUND');
      expect(error.source?.parameter, key).toBe('key');
    }
  });

  test('member edits own user value', forSlice('p2/23'), async ({ request }) => {
    // spec C5, C6: `userEditable` and /api/me/settings (not in Phase 1, spec Q29; slice p2/23)
    needProfileUser();
    const put = await call(request, member, 'PUT', `/api/me/settings/${PAGE}`, valueBody(33));
    expect(put.status, JSON.stringify(put.body)).toBe(200);
    expect(effectiveOf(put)).toMatchObject({ value: 33, source: { scope: 'user' } });
    expect((await adminRead(request, admin, PAGE)).value, 'a user value never changes the tenant level').not.toBe(33);
    expect((await call(request, member, 'DELETE', `/api/me/settings/${PAGE}`)).status).toBe(204);
    const after = await until(() => meRead(request, member, PAGE), (read) => read.source.scope !== 'user');
    expect(after.source.scope).not.toBe('user');

    const notEditable = await call(request, member, 'PUT', `/api/me/settings/${HTTP_MAX}`, valueBody(100));
    expectError(notEditable, 404, 'NOT_FOUND');
  });

  test('tenant admin cannot write a protected value', async ({ request }) => {
    // spec C5: `protected` also needs the platform-admin grant
    const before = chainEntry(await adminRead(request, admin, PROTECTED), 'tenant');
    // A DELETE needs a stored value's id (spec p2/40 → Settings): with none stored, the write is
    // the refusal under test.
    expectError(await writeValue(request, admin, PROTECTED, 'tenant', valueBody(15000)), 403, 'FORBIDDEN');
    expect(chainEntry(await adminRead(request, admin, PROTECTED), 'tenant'), 'nothing was stored').toEqual(before);
  });

  test('tenant admin cannot write the platform value', async ({ request }) => {
    // spec C5: platform and tier values need the platform-admin grant
    // A tenant admin lists no platform or tier value, so there is no id to DELETE (spec p2/40 →
    // Settings); the writes are the refusals under test.
    expectError(await writeValue(request, admin, PAGE, 'platform', valueBody(25)), 403, 'FORBIDDEN');
    expectError(
      await writeValue(request, admin, PAGE, 'tier', valueBody(25), 'PROFESSIONAL'),
      403,
      'FORBIDDEN',
    );
  });

  test('scope not allowed is 400 SCOPE_NOT_ALLOWED', async ({ request }) => {
    // spec C4; write check 3 (scope) runs before check 4 (permission)
    const tenant = expectError(
      await writeValue(request, admin, HTTP_MAX, 'tenant', valueBody(100)),
      400,
      'SCOPE_NOT_ALLOWED',
    );
    expect(tenant.source?.pointer).toBe('/data/attributes/scope');
    const tier = expectError(
      await writeValue(request, admin, LOCALE, 'tier', valueBody('de_DE'), 'PROFESSIONAL'),
      400,
      'SCOPE_NOT_ALLOWED',
    );
    expect(tier.source?.pointer).toBe('/data/attributes/scope');
  });

  test('unknown key is 404', async ({ request }) => {
    // spec C3
    const read = await call(request, admin, 'GET', '/api/admin/settings/no.such-key');
    expect(expectError(read, 404, 'NOT_FOUND').source?.parameter).toBe('key');
    // The write names the key in its body (spec p2/40 → Settings).
    const write = await writeValue(request, admin, 'no.such-key', 'tenant', valueBody(1));
    expect(expectError(write, 404, 'NOT_FOUND').source?.pointer).toBe('/data/attributes/key');
  });

  test('schema violation is 400 with pointer and constraint', async ({ request }) => {
    // spec C3; schema keyword → constraint code map (spec 03 R10 shape)
    const cases: Array<{ key: string; value: unknown; constraints: string[] }> = [
      { key: PAGE, value: 'abc', constraints: ['type'] },
      { key: PAGE, value: 12.5, constraints: ['type'] },
      { key: PAGE, value: 0, constraints: ['minValue'] },
      { key: PAGE, value: 1001, constraints: ['maxValue'] },
      { key: LOCALE, value: 'english', constraints: ['pattern'] },
      // Every failing keyword is reported in one response (write check 6).
      { key: LOCALE, value: 'x'.repeat(36), constraints: ['maxLength', 'pattern'] },
    ];
    for (const item of cases) {
      const label = `${item.key} = ${JSON.stringify(item.value)}`;
      const result = await writeValue(request, admin, item.key, 'tenant', valueBody(item.value));
      expect(result.status, `${label}: ${JSON.stringify(result.body)}`).toBe(400);
      const errors = errorsOf(result);
      expect(errors.map((error) => error.code).sort(), label).toEqual([...item.constraints].sort());
      for (const error of errors) {
        expect(error.title, label).toBe('Validation Error');
        expect(error.source?.pointer, label).toBe('/data/attributes/value');
        expect(error.meta?.setting, label).toBe(item.key);
        expect(typeof requestIdOf(error), `${label}: meta.requestId`).toBe('string');
      }
    }
    for (const body of ['{"data":', { data: { type: 'setting-values' } }, { data: { type: 'setting-values', attributes: {} } }]) {
      expectError(await writeValue(request, admin, PAGE, 'tenant', body), 400, 'INVALID_PAYLOAD');
    }
  });

  test('null is refused when the schema forbids it', async ({ request }) => {
    // spec C13
    const result = await writeValue(request, admin, PAGE, 'tenant', valueBody(null));
    expectError(result, 400, 'nullable');
    expect(chainEntry(await adminRead(request, admin, PAGE), 'tenant')?.set, 'nothing was stored').toBe(false);
  });

  test('delete inherits and is idempotent', async ({ request }) => {
    // spec C13
    const inherited = await adminRead(request, admin, PAGE);
    await putValue(request, admin, PAGE, 'tenant', 77);
    await until(() => adminRead(request, admin, PAGE), (read) => read.value === 77);
    await deleteValue(request, admin, PAGE, 'tenant');
    const after = await until(() => adminRead(request, admin, PAGE), (read) => read.source.scope !== 'tenant');
    expect(after.value).toEqual(inherited.value);
    expect(after.source).toEqual(inherited.source);
    await deleteValue(request, admin, PAGE, 'tenant');
  });

  test('oversized value is 400 maxBytes', async ({ request }) => {
    // spec C19: the size check runs before the schema, so the string's type error is not reported.
    // With a platform admin the case reads the stack's limit; otherwise it assumes the seeded 64 KiB.
    let limit = 65536;
    if (platform !== null) {
      const read = await adminRead(request, platform, PLATFORM_ONLY);
      if (typeof read.value === 'number') limit = read.value;
    }
    const value = 'x'.repeat(limit + 1024);
    const result = await writeValue(request, admin, PAGE, 'tenant', valueBody(value));
    const error = expectError(result, 400, 'maxBytes');
    expect(error.source?.pointer).toBe('/data/attributes/value');
    expect(errorsOf(result)).toHaveLength(1);
  });

  test('concurrent writes to different rows both stick', async ({ request }) => {
    // spec C14: one row per value, so concurrent writes of different settings never lose each
    // other. The profile and user rows join when those values land (spec Q29).
    const profileId = PROFILE_USER_VALUES ? needProfileUser().profileId : null;
    const writes = [
      writeValue(request, admin, PAGE, 'tenant', valueBody(41)),
      writeValue(request, admin, LOCALE, 'tenant', valueBody('fr_FR')),
      writeValue(request, admin, TIMEZONE, 'tenant', valueBody('Europe/Paris')),
    ];
    if (profileId !== null) {
      writes.push(
        writeValue(request, admin, PAGE, 'profile', valueBody(46), profileId),
        call(request, member, 'PUT', `/api/me/settings/${PAGE}`, valueBody(51)),
      );
    }
    for (const write of await Promise.all(writes)) expect([200, 201], JSON.stringify(write.body)).toContain(write.status);

    const expected: Array<[string, unknown]> = [
      [PAGE, 41],
      [LOCALE, 'fr_FR'],
      [TIMEZONE, 'Europe/Paris'],
    ];
    for (const [key, value] of expected) {
      const read = await until(() => adminRead(request, admin, key), (seen) => chainEntry(seen, 'tenant')?.value === value);
      expect(chainEntry(read, 'tenant'), key).toMatchObject({ set: true, value });
    }
    if (profileId !== null) {
      const query = `?profileId=${encodeURIComponent(profileId)}`;
      const read = await until(
        () => adminRead(request, admin, PAGE, query),
        (seen) => chainEntry(seen, 'profile')?.value === 46,
      );
      expect(chainEntry(read, 'profile')).toMatchObject({ set: true, value: 46 });
      expect((await meRead(request, member, PAGE)).value).toBe(51);
    }
  });

  test('no setting-definitions route', async ({ request }) => {
    // spec C20, Q27: definitions are a platform table with no route
    const callers = platform === null ? [admin] : [admin, platform];
    for (const caller of callers) {
      const list = await call(request, caller, 'GET', '/api/setting-definitions');
      expect(list.status, `${caller.label} GET: ${JSON.stringify(list.body)}`).toBe(404);
      const create = await call(request, caller, 'POST', '/api/setting-definitions', {
        data: { type: 'setting-definitions', attributes: { key: 'acc.probe', label: 'x', category: 'x', schema: {}, default: 1 } },
      });
      expect(create.status, `${caller.label} POST: ${JSON.stringify(create.body)}`).toBe(404);
    }
  });

  test('admin read carries the definition', async ({ request }) => {
    // spec C20, C6: every /api/admin/settings item carries its definition, from the registry
    const result = await call(request, admin, 'GET', '/api/admin/settings');
    expect(result.status, JSON.stringify(result.body)).toBe(200);
    const items = effectivesOf(result);
    const byKey = new Map(items.map((item) => [item.key, item]));
    for (const seeded of SEEDED.filter((item) => item.exposure !== 'platform')) {
      expect(byKey.has(seeded.key), `${seeded.key} is listed for a tenant admin`).toBe(true);
    }
    for (const item of items) {
      const definition = item.definition;
      expect(isRecord(definition), `${item.key} carries a definition`).toBe(true);
      expect(definition, item.key).toMatchObject({ owner: expect.stringMatching(/^(core|module:.+)$/) });
      for (const field of ['label', 'category', 'schema', 'allowedScopes', 'exposure', 'writePermission']) {
        expect(definition?.[field], `${item.key}.definition.${field}`).toBeDefined();
      }
      expect(['client', 'admin'], `${item.key}: no platform exposure for a tenant admin`).toContain(definition?.exposure);
    }

    const query = await call(request, admin, 'GET', '/api/admin/settings?filter[category][eq]=query');
    expect(query.status, JSON.stringify(query.body)).toBe(200);
    const queryItems = effectivesOf(query);
    expect(queryItems.map((item) => item.key)).toContain(PAGE);
    for (const item of queryItems) expect(item.definition?.category, item.key).toBe('query');

    if (platform !== null) {
      const all = await call(request, platform, 'GET', '/api/admin/settings');
      expect(all.status, JSON.stringify(all.body)).toBe(200);
      expect(effectivesOf(all).map((item) => item.key), 'a platform admin also sees platform exposure').toContain(
        PLATFORM_ONLY,
      );
    }
  });

  test('generic CRUD refuses platform and tier scopes', async ({ request }) => {
    // spec C20: `setting-values` holds tenant, profile and user values only
    const callers = platform === null ? [admin] : [admin, platform];
    for (const caller of callers) {
      for (const scope of ['platform', 'tier']) {
        const result = await call(request, caller, 'POST', '/api/setting-values', {
          data: { type: 'setting-values', attributes: { scope, key: PAGE, value: 25 } },
        });
        const error = expectError(result, 400, 'enum');
        expect(error.source?.pointer, `${caller.label} ${scope}`).toBe('/data/attributes/scope');
      }
    }
    const rows = resourcesOf(await call(request, admin, 'GET', `/api/setting-values?filter[key][eq]=${PAGE}`));
    for (const row of rows) expect(['tenant', 'profile', 'user']).toContain(row.attributes.scope);
  });

  test('no definition is secret or restart-required', async ({ request }) => {
    // spec C8. Black-box, a served definition never says secret or restart-required; the load
    // check itself is core_settings::definitions::refuses_secret / ::refuses_restart_required.
    // Without a platform admin only `client` and `admin` definitions are visible.
    const caller = platform ?? admin;
    const result = await call(request, caller, 'GET', '/api/admin/settings');
    expect(result.status, JSON.stringify(result.body)).toBe(200);
    const items = effectivesOf(result);
    expect(items.length).toBeGreaterThanOrEqual(3);
    for (const item of items) {
      expect(item.definition?.secret ?? false, item.key).toBe(false);
      expect(item.definition?.restartRequired ?? false, item.key).toBe(false);
    }
    if (platform === null) test.info().annotations.push({ type: 'partial', description: WAITS.platformAdmin });
  });

  test('seeded defaults', async ({ request }) => {
    // spec R10: every seeded definition's default (the chain's last entry), scopes and exposure
    const missing: string[] = [];
    for (const item of SEEDED) {
      const caller = item.exposure === 'platform' ? platform : admin;
      if (caller === null) {
        missing.push(item.key);
        continue;
      }
      const read: EffectiveSetting = await adminRead(request, caller, item.key);
      expect(read.chain?.at(-1), item.key).toEqual({ scope: 'default', value: item.value });
      expect(read.definition?.default, item.key).toEqual(item.value);
      expect(read.definition?.exposure, item.key).toBe(item.exposure);
      expect(read.definition?.protected ?? false, item.key).toBe(item.protected ?? false);
      expect([...((read.definition?.allowedScopes as string[] | undefined) ?? [])].sort(), item.key).toEqual(
        [...item.scopes].sort(),
      );
    }
    const hidden = await call(request, admin, 'GET', `/api/admin/settings/${PLATFORM_ONLY}`);
    expectError(hidden, 404, 'NOT_FOUND');
    if (missing.length > 0) {
      test.info().annotations.push({
        type: 'partial',
        description: `${missing.length} platform-exposure keys not checked: ${WAITS.platformAdmin}`,
      });
    }
  });

  test('portal user cannot read admin settings', forSlice('p2/25'), async ({ request }) => {
    // spec R13; a portal caller's token comes from slice p2/25 (a PORTAL user's PAT)
    const portalUser = needPortal();
    expect((await call(request, portalUser, 'GET', '/api/admin/settings')).status).toBe(403);
    expect((await call(request, portalUser, 'GET', `/api/admin/settings/${PAGE}`)).status).toBe(403);
    const me = await call(request, portalUser, 'GET', `/api/me/settings/${PAGE}`);
    expect(me.status, 'portal users read client settings').toBe(200);
  });

  test('map settings are client settings', forSlice('p2/05'), async ({ request }) => {
    // spec C18, R12 (from slice p2/05, which seeds `ui.map.*`: the provider is data, with no default)
    for (const key of ['ui.map.image-url', 'ui.map.style', 'ui.map.access-token', 'ui.map.zoom']) {
      const read = await adminRead(request, admin, key);
      expect(read.definition?.exposure, key).toBe('client');
      expect(chainEntry(read, 'default')?.value ?? null, `${key} seeds no provider`).toBeNull();
      await meRead(request, member, key);
    }
  });
});

/**
 * P2.13 — the edge's and kn-identity's knobs as settings (spec: kn-dev/specs/p2/13-edge-identity-knobs.md,
 * R1, R6–R8). Every case reads platform definitions, so it needs PLATFORM_TOKEN; the cases that try
 * a write need ALLOW_MUTATION=1 as well, and put back anything a wrong answer stored.
 */
test.describe('P2.13 edge and identity settings', forSlice('p2/13'), () => {
  const NEW_SETTINGS: ReadonlyArray<{ key: string; value: unknown; owner: string; exposure: string }> = [
    { key: 'edge.robots-txt', value: 'User-agent: *\nDisallow: /', owner: 'module:kn-edge', exposure: 'platform' },
    { key: 'edge.upstream.dns-ttl-seconds', value: 10, owner: 'module:kn-edge', exposure: 'platform' },
    { key: 'identity.password.hash-workers', value: 0, owner: 'module:kn-identity', exposure: 'platform' },
    { key: 'identity.sweep.principal-reads-in-flight', value: 8, owner: 'module:kn-identity', exposure: 'platform' },
    { key: 'identity.sweep.retry-delay-ms', value: 1000, owner: 'module:kn-identity', exposure: 'platform' },
    { key: 'platform.public-base-url', value: '', owner: 'core', exposure: 'platform' },
    { key: 'platform.product-name', value: 'Kelta Platform', owner: 'core', exposure: 'client' },
  ];

  test('each new setting has its definition and default', async ({ request }) => {
    // spec p2/13 R1: platform scope only, the default, the owning package
    const operator = needPlatform();
    for (const item of NEW_SETTINGS) {
      const read = await adminRead(request, operator, item.key);
      expect(read.chain?.at(-1), item.key).toEqual({ scope: 'default', value: item.value });
      expect(read.definition, item.key).toMatchObject({
        default: item.value,
        owner: item.owner,
        exposure: item.exposure,
        allowedScopes: ['platform'],
      });
    }
  });

  test('max-request-bytes is 2048–4096, default 4096', async ({ request }) => {
    // spec p2/13 R8 (spec p1/10 §9 follow-up 3)
    const operator = needPlatform();
    const read = await adminRead(request, operator, 'identity.authorize.max-request-bytes');
    expect(read.definition?.default).toBe(4096);
    expect(read.definition?.schema).toMatchObject({ type: 'integer', minimum: 2048, maximum: 4096 });
  });

  test('the new settings refuse values outside their schema', async ({ request }) => {
    // spec p2/13 R6, R7, R8: refused writes store nothing
    const operator = needPlatform();
    needMutation();
    const cases: Array<{ key: string; value: unknown; constraint: string }> = [
      { key: 'identity.authorize.max-request-bytes', value: 8192, constraint: 'maxValue' },
      { key: 'edge.upstream.dns-ttl-seconds', value: 301, constraint: 'maxValue' },
      { key: 'identity.sweep.principal-reads-in-flight', value: 0, constraint: 'minValue' },
      { key: 'platform.public-base-url', value: 'https://example.com/?q=1', constraint: 'pattern' },
      { key: 'platform.public-base-url', value: 'https://user@example.com', constraint: 'pattern' },
      { key: 'platform.product-name', value: '', constraint: 'minLength' },
      { key: 'edge.robots-txt', value: 'x'.repeat(4097), constraint: 'maxLength' },
    ];
    for (const item of cases) {
      const label = `${item.key} = ${JSON.stringify(item.value).slice(0, 40)}`;
      const saved = await saveValue(request, operator, item.key, 'platform');
      const result = await writeValue(request, operator, item.key, 'platform', valueBody(item.value));
      if (result.status === 200 || result.status === 201) {
        await restoreValue(request, operator, saved);
      }
      expect(result.status, `${label}: ${JSON.stringify(result.body)}`).toBe(400);
      expect(errorsOf(result).map((error) => error.code), label).toContain(item.constraint);
    }
  });
});
