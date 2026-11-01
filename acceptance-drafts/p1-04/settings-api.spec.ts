/**
 * P1.04 — the settings API: precedence, validation, permissions, exposure
 * (spec: kn-dev/specs/p1/04-settings.md, §1 contracts).
 *
 * Draft for kn-acceptance `platform/`. Black-box: HTTP only. Status: not yet run.
 * New-stack only: today's Kelta has no `/api/admin/settings` or `/api/me/settings`, so every case
 * skips unless STACK=kn (or SHOW_TODAY=1, which shows the expected failures).
 * Covers R1–R4, R6, R7, R9, R10, R12, R13 and C2–C8, C13, C14, C18–C20.
 * Environment: see support.ts.
 *
 * The cases use the seeded core setting `query.page-size.default` (integer 1–1000, default 20,
 * every scope, `client` exposure, user-editable). Cases that write a platform or tier value need
 * ALLOW_MUTATION=1, because those values apply to every tenant on the stack. Every case removes
 * the values it wrote.
 */
import { test, expect } from '@playwright/test';
import {
  ALLOW_MUTATION,
  KN_PHASE,
  MEMBER_PROFILE_ID,
  MEMBER_USER_ID,
  RUN_KN_ONLY,
  SEEDED,
  SYSTEM_TENANT_ID,
  admin,
  adminRead,
  anonymous,
  call,
  deleteValue,
  effectiveOf,
  errorsOf,
  expectError,
  isRecord,
  meRead,
  member,
  ownTenantId,
  platform,
  portal,
  putValue,
  resourcesOf,
  scopePath,
  tenantB,
  valueBody,
} from './support';

const PAGE = 'query.page-size.default';
const PAGE_DEFAULT = 20;
/** `client` exposure, scopes platform and tier only. */
const HTTP_MAX = 'query.page-size.max-http';
/** `admin` exposure, protected, scopes platform, tier, tenant. */
const PROTECTED = 'db.tenant-tx.statement-timeout-ms';
/** `platform` exposure. */
const PLATFORM_ONLY = 'settings.value-max-bytes';

test.describe('settings API', () => {
  test.skip(!RUN_KN_ONLY, 'new-stack only; SHOW_TODAY=1 shows today');

  test.beforeAll(async ({ playwright }) => {
    const context = await playwright.request.newContext();
    try {
      const id = await ownTenantId(context, admin);
      if (id === SYSTEM_TENANT_ID) {
        throw new Error('API_BASE_URL must name a tenant other than the system tenant (see support.ts)');
      }
    } finally {
      await context.dispose();
    }
  });

  test.afterEach(async ({ request }) => {
    // Leave no tenant, profile or user value behind, whatever the case did.
    await call(request, admin, 'DELETE', scopePath(PAGE, 'tenant'));
    if (MEMBER_PROFILE_ID !== null) await call(request, admin, 'DELETE', scopePath(PAGE, 'profile', MEMBER_PROFILE_ID));
    await call(request, member, 'DELETE', `/api/me/settings/${PAGE}`);
  });

  test('a tenant value round-trips with its JSON type', async ({ request }) => {
    // spec R1
    const written = await putValue(request, admin, PAGE, 'tenant', 42);
    expect(written.value).toBe(42);
    const read = await adminRead(request, admin, PAGE);
    expect(read.value, 'a number stays a number').toBe(42);
    expect(read.source.scope).toBe('tenant');
  });

  test('PUT answers with the effective value', async ({ request }) => {
    // spec R9 — the write response is what a GET returns
    const answered = await putValue(request, admin, PAGE, 'tenant', 37);
    const read = await adminRead(request, admin, PAGE);
    expect(answered).toEqual(read);
  });

  test('member cannot write a tenant value', async ({ request }) => {
    // spec R2, C5
    const before = await adminRead(request, admin, PAGE);
    const write = await call(request, member, 'PUT', scopePath(PAGE, 'tenant'), valueBody(99));
    expectError(write, 403, 'FORBIDDEN');
    expect((await adminRead(request, admin, PAGE)).value, 'nothing was stored').toEqual(before.value);
  });

  test('permission is checked before the body', async ({ request }) => {
    // spec R2; value contract write-check order (step 4 before step 6)
    for (const body of ['{"data":', valueBody('not a number'), valueBody(10 ** 9)]) {
      const write = await call(request, member, 'PUT', scopePath(PAGE, 'tenant'), body);
      expect(write.status, JSON.stringify(write.body)).toBe(403);
    }
  });

  test('anonymous settings read is 401', async ({ request }) => {
    // spec R3
    for (const path of ['/api/me/settings', `/api/me/settings/${PAGE}`, '/api/admin/settings']) {
      const result = await call(request, anonymous, 'GET', path);
      expect(result.status, path).toBe(401);
    }
  });

  test('a value in one tenant is invisible in another', async ({ request }) => {
    // spec R4
    test.skip(tenantB === null, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN');
    if (tenantB === null) return;
    const bBefore = await adminRead(request, tenantB, PAGE);
    await putValue(request, admin, PAGE, 'tenant', 61);
    const bAfter = await adminRead(request, tenantB, PAGE);
    expect(bAfter.value).toEqual(bBefore.value);
    expect(bAfter.source).toEqual(bBefore.source);
    const list = await call(request, tenantB, 'GET', `/api/setting-values?filter[key][eq]=${PAGE}`);
    expect(list.status).toBe(200);
    const aTenant = await ownTenantId(request, admin);
    expect(resourcesOf(list).some((row) => row.attributes.tenantId === aTenant)).toBe(false);
  });

  test('unknown tier id is 400', async ({ request }) => {
    // spec R6; error table "tier id not one of the four"
    test.skip(platform === null, 'needs PLATFORM_BASE_URL and PLATFORM_TOKEN');
    if (platform === null) return;
    for (const tier of ['GOLD', 'FREEE']) {
      const result = await call(request, platform, 'PUT', scopePath(PAGE, 'tier', tier), valueBody(30));
      const error = expectError(result, 400, 'VALIDATION_FAILED');
      expect(error.source?.parameter).toBe('tier');
      expect(error.meta?.constraint).toBe('enum');
    }
  });

  test('precedence chain user to default', async ({ request }) => {
    // spec R7, C2 — user → profile → tenant → tier → platform → default
    test.skip(!ALLOW_MUTATION, 'writes platform and tier values; set ALLOW_MUTATION=1');
    test.skip(platform === null, 'needs PLATFORM_BASE_URL and PLATFORM_TOKEN');
    test.skip(MEMBER_PROFILE_ID === null || MEMBER_USER_ID === null, 'needs MEMBER_PROFILE_ID and MEMBER_USER_ID');
    if (platform === null || MEMBER_PROFILE_ID === null || MEMBER_USER_ID === null) return;
    const operator = platform;
    const profileId = MEMBER_PROFILE_ID;
    const userId = MEMBER_USER_ID;

    const tierEntry = (await adminRead(request, admin, PAGE)).chain?.find((entry) => entry.scope === 'tier');
    const tier = tierEntry?.scopeId;
    expect(tier, 'the chain names the tenant tier').toBeDefined();
    if (tier === undefined) return;

    const tenantId = await ownTenantId(request, admin);
    try {
      await putValue(request, operator, PAGE, 'platform', 25);
      await putValue(request, operator, PAGE, 'tier', 30, tier);
      await putValue(request, admin, PAGE, 'tenant', 40);
      await putValue(request, admin, PAGE, 'profile', 45, profileId);
      const own = await call(request, member, 'PUT', `/api/me/settings/${PAGE}`, valueBody(50));
      expect(own.status, JSON.stringify(own.body)).toBe(200);

      const removeOwn = async (): Promise<void> => {
        const removed = await call(request, member, 'DELETE', `/api/me/settings/${PAGE}`);
        expect(removed.status).toBe(204);
      };
      const steps: Array<{ value: number; scope: string; scopeId?: string; remove: () => Promise<void> }> = [
        { value: 50, scope: 'user', scopeId: userId, remove: removeOwn },
        { value: 45, scope: 'profile', scopeId: profileId, remove: () => deleteValue(request, admin, PAGE, 'profile', profileId) },
        { value: 40, scope: 'tenant', scopeId: tenantId, remove: () => deleteValue(request, admin, PAGE, 'tenant') },
        { value: 30, scope: 'tier', scopeId: tier, remove: () => deleteValue(request, operator, PAGE, 'tier', tier) },
        { value: 25, scope: 'platform', scopeId: 'platform', remove: () => deleteValue(request, operator, PAGE, 'platform') },
      ];
      for (const step of steps) {
        const seen = await meRead(request, member, PAGE);
        expect(seen.value, `effective value with ${step.scope} set`).toBe(step.value);
        expect(seen.source.scope).toBe(step.scope);
        expect(seen.source.scopeId).toBe(step.scopeId);
        await step.remove();
      }
      const last = await meRead(request, member, PAGE);
      expect(last.value).toBe(PAGE_DEFAULT);
      expect(last.source.scope).toBe('default');
    } finally {
      await call(request, operator, 'DELETE', scopePath(PAGE, 'tier', tier));
      await call(request, operator, 'DELETE', scopePath(PAGE, 'platform'));
    }
  });

  test('admin read shows source and chain', async ({ request }) => {
    // spec C6; read document in §1
    test.skip(MEMBER_PROFILE_ID === null, 'needs MEMBER_PROFILE_ID');
    if (MEMBER_PROFILE_ID === null) return;
    await putValue(request, admin, PAGE, 'tenant', 44);
    const read = await adminRead(request, admin, PAGE, `?profileId=${encodeURIComponent(MEMBER_PROFILE_ID)}`);
    expect(read.source.scope).toBe('tenant');
    expect(read.chain?.map((entry) => entry.scope)).toEqual(['profile', 'tenant', 'tier', 'platform', 'default']);
    const tenantEntry = read.chain?.find((entry) => entry.scope === 'tenant');
    expect(tenantEntry).toMatchObject({ set: true, value: 44 });
    expect(read.chain?.at(-1)).toMatchObject({ scope: 'default', value: PAGE_DEFAULT });
    expect(read.definition).toMatchObject({ exposure: 'client', userEditable: true, owner: 'core' });

    const plain = await adminRead(request, admin, PAGE);
    expect(plain.chain?.map((entry) => entry.scope), 'no profileId: no profile or user entry').toEqual([
      'tenant',
      'tier',
      'platform',
      'default',
    ]);
  });

  test('me lists client settings only', async ({ request }) => {
    // spec C6
    const result = await call(request, member, 'GET', '/api/me/settings');
    expect(result.status, JSON.stringify(result.body)).toBe(200);
    const keys = resourcesOf(result).map((row) => String(row.attributes.key));
    expect(keys).toContain(PAGE);
    expect(keys).toContain(HTTP_MAX);
    for (const seeded of SEEDED.filter((item) => item.exposure !== 'client')) {
      expect(keys, `${seeded.key} is ${seeded.exposure}`).not.toContain(seeded.key);
    }
    for (const row of resourcesOf(result)) {
      expect(Object.keys(row.attributes).sort()).toEqual(['key', 'source', 'value']);
    }
    const filtered = await call(request, member, 'GET', `/api/me/settings?filter[key][in]=${PAGE},${PROTECTED}`);
    expect(resourcesOf(filtered).map((row) => row.attributes.key)).toEqual([PAGE]);
  });

  test('me hides admin keys as 404', async ({ request }) => {
    // spec C6; error table "not client on /api/me/settings"
    for (const key of [PROTECTED, PLATFORM_ONLY, 'no.such-key']) {
      const result = await call(request, member, 'GET', `/api/me/settings/${key}`);
      expectError(result, 404, 'NOT_FOUND');
    }
  });

  test('member edits own user value', async ({ request }) => {
    // spec C5, C6 — userEditable + /api/me/settings
    const put = await call(request, member, 'PUT', `/api/me/settings/${PAGE}`, valueBody(33));
    expect(put.status, JSON.stringify(put.body)).toBe(200);
    expect(effectiveOf(put)).toMatchObject({ value: 33, source: { scope: 'user' } });
    expect((await adminRead(request, admin, PAGE)).value, 'a user value never changes the tenant level').not.toBe(33);
    const removed = await call(request, member, 'DELETE', `/api/me/settings/${PAGE}`);
    expect(removed.status).toBe(204);
    expect((await meRead(request, member, PAGE)).source.scope).not.toBe('user');

    const notEditable = await call(request, member, 'PUT', `/api/me/settings/${HTTP_MAX}`, valueBody(100));
    expect(notEditable.status, 'a setting that is not userEditable is not writable through /me').toBe(404);
  });

  test('tenant admin cannot write a protected value', async ({ request }) => {
    // spec C5 — protected needs MANAGE_TENANTS
    const result = await call(request, admin, 'PUT', scopePath(PROTECTED, 'tenant'), valueBody(15000));
    expectError(result, 403, 'FORBIDDEN');
  });

  test('tenant admin cannot write the platform value', async ({ request }) => {
    // spec C5 — platform and tier values need a platform admin
    expectError(await call(request, admin, 'PUT', scopePath(PAGE, 'platform'), valueBody(25)), 403, 'FORBIDDEN');
    expectError(await call(request, admin, 'PUT', scopePath(PAGE, 'tier', 'PROFESSIONAL'), valueBody(25)), 403, 'FORBIDDEN');
  });

  test('scope not allowed is 400 SCOPE_NOT_ALLOWED', async ({ request }) => {
    // spec C4 — query.page-size.max-http allows platform and tier only
    const result = await call(request, admin, 'PUT', scopePath(HTTP_MAX, 'tenant'), valueBody(100));
    const error = expectError(result, 400, 'SCOPE_NOT_ALLOWED');
    expect(error.source?.parameter).toBe('scope');
  });

  test('unknown key is 404', async ({ request }) => {
    // spec C3
    expectError(await call(request, admin, 'GET', '/api/admin/settings/no.such-key'), 404, 'NOT_FOUND');
    expectError(await call(request, admin, 'PUT', scopePath('no.such-key', 'tenant'), valueBody(1)), 404, 'NOT_FOUND');
  });

  test('schema violation is 400 with pointer and constraint', async ({ request }) => {
    // spec C3; schema keyword → meta.constraint map
    const cases: Array<{ value: unknown; constraint: string }> = [
      { value: 'abc', constraint: 'type' },
      { value: 12.5, constraint: 'type' },
      { value: 0, constraint: 'minValue' },
      { value: 1001, constraint: 'maxValue' },
    ];
    for (const item of cases) {
      const result = await call(request, admin, 'PUT', scopePath(PAGE, 'tenant'), valueBody(item.value));
      const error = expectError(result, 400, 'VALIDATION_FAILED');
      expect(error.source?.pointer).toBe('/data/attributes/value');
      expect(error.meta?.constraint, JSON.stringify(item.value)).toBe(item.constraint);
      expect(error.meta?.setting).toBe(PAGE);
      expect(isRecord(error.meta) && typeof error.meta.requestId === 'string').toBe(true);
    }
    const body = await call(request, admin, 'PUT', scopePath(PAGE, 'tenant'), { data: { type: 'setting-values' } });
    expectError(body, 400, 'INVALID_PAYLOAD');
  });

  test('null is refused when the schema forbids it', async ({ request }) => {
    // spec C13
    const result = await call(request, admin, 'PUT', scopePath(PAGE, 'tenant'), valueBody(null));
    const error = expectError(result, 400, 'VALIDATION_FAILED');
    expect(error.meta?.constraint).toBe('nullable');
  });

  test('delete inherits and is idempotent', async ({ request }) => {
    // spec C13
    const inherited = await adminRead(request, admin, PAGE);
    await putValue(request, admin, PAGE, 'tenant', 77);
    await deleteValue(request, admin, PAGE, 'tenant');
    const after = await adminRead(request, admin, PAGE);
    expect(after.value).toEqual(inherited.value);
    expect(after.source).toEqual(inherited.source);
    await deleteValue(request, admin, PAGE, 'tenant');
  });

  test('oversized value is 400 maxBytes', async ({ request }) => {
    // spec C19 — the size check runs before the schema
    const result = await call(request, admin, 'PUT', scopePath(PAGE, 'tenant'), valueBody('x'.repeat(70 * 1024)));
    const error = expectError(result, 400, 'VALIDATION_FAILED');
    expect(error.meta?.constraint).toBe('maxBytes');
    expect(errorsOf(result)).toHaveLength(1);
  });

  test('concurrent writes to different rows both stick', async ({ request }) => {
    // spec C14
    test.skip(MEMBER_PROFILE_ID === null, 'needs MEMBER_PROFILE_ID');
    if (MEMBER_PROFILE_ID === null) return;
    const writes = await Promise.all([
      call(request, admin, 'PUT', scopePath(PAGE, 'tenant'), valueBody(41)),
      call(request, admin, 'PUT', scopePath(PAGE, 'profile', MEMBER_PROFILE_ID), valueBody(46)),
      call(request, member, 'PUT', `/api/me/settings/${PAGE}`, valueBody(51)),
    ]);
    for (const write of writes) expect(write.status, JSON.stringify(write.body)).toBe(200);
    const read = await adminRead(request, admin, PAGE, `?profileId=${encodeURIComponent(MEMBER_PROFILE_ID)}`);
    expect(read.chain?.find((entry) => entry.scope === 'tenant')).toMatchObject({ set: true, value: 41 });
    expect(read.chain?.find((entry) => entry.scope === 'profile')).toMatchObject({ set: true, value: 46 });
    expect((await meRead(request, member, PAGE)).value).toBe(51);
  });

  test('definitions are read-only', async ({ request }) => {
    // spec C20
    const create = await call(request, admin, 'POST', '/api/setting-definitions', {
      data: { type: 'setting-definitions', attributes: { key: 'acc.probe', label: 'x', category: 'x', schema: {}, default: 1 } },
    });
    expectError(create, 403, 'READ_ONLY_COLLECTION');
  });

  test('no definition is secret or restart-required', async ({ request }) => {
    // spec C8
    const result = await call(request, admin, 'GET', '/api/setting-definitions?page[size]=200');
    expect(result.status).toBe(200);
    const rows = resourcesOf(result);
    expect(rows.length).toBeGreaterThanOrEqual(3);
    for (const row of rows) {
      expect(row.attributes.secret, String(row.attributes.key)).toBe(false);
      expect(row.attributes.restartRequired, String(row.attributes.key)).toBe(false);
    }
  });

  test('generic CRUD refuses a platform row from a tenant admin', async ({ request }) => {
    // spec C20
    const result = await call(request, admin, 'POST', '/api/setting-values', {
      data: { type: 'setting-values', attributes: { scope: 'platform', scopeId: 'platform', key: PAGE, value: 25 } },
    });
    const error = expectError(result, 403, 'FORBIDDEN');
    expect(error.source?.pointer).toBe('/data/attributes/scope');
  });

  test('seeded defaults', async ({ request }) => {
    // spec R10 — every seeded definition's default, as the chain's last entry
    const visible = SEEDED.filter((item) => item.exposure !== 'platform' || platform !== null);
    for (const item of visible) {
      const client = item.exposure === 'platform' && platform !== null ? platform : admin;
      const read = await adminRead(request, client, item.key);
      expect(read.chain?.at(-1), item.key).toEqual({ scope: 'default', value: item.value });
      expect(read.definition?.exposure, item.key).toBe(item.exposure);
    }
    const hidden = await call(request, admin, 'GET', `/api/admin/settings/${PLATFORM_ONLY}`);
    expect(hidden.status, 'platform exposure is hidden from a tenant admin').toBe(404);
  });

  test('portal user cannot read admin settings', async ({ request }) => {
    // spec R13
    test.skip(portal === null, 'needs PORTAL_TOKEN');
    if (portal === null) return;
    const result = await call(request, portal, 'GET', '/api/admin/settings');
    expect(result.status).toBe(403);
    const me = await call(request, portal, 'GET', `/api/me/settings/${PAGE}`);
    expect(me.status, 'portal users read client settings').toBe(200);
  });

  test('map settings are client settings', async ({ request }) => {
    // spec C18, R12 (from Phase 2, when ui.map.* is seeded)
    test.skip(KN_PHASE < 2, 'ui.map.* lands in Phase 2; set KN_PHASE=2');
    const style = await meRead(request, member, 'ui.map.style');
    expect(style.value).toBe('mapbox/dark-v11');
    const token = await call(request, member, 'GET', '/api/me/settings/ui.map.access-token');
    expect(token.status).toBe(200);
  });
});
