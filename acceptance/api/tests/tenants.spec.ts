/**
 * P1.06 — tenants: the read-only `tenants` collection, the platform tenant API, provisioning,
 * slugs, statuses and platform-admin grants (spec: kn-dev/specs/p1/06-tenants-users-me.md,
 * R1–R6, R9, R10, C1–C6, C9–C11; reviewed 2026-11-01: C4, C10 and the negative cases of
 * review finding 13).
 *
 * Kelta Next suite (spec §6: the tenants admin API is outside the external contract). Status:
 * not yet run; every case waits for 06 / 08 / 09a / 10 (gateOnTenancySlices). Environment: see ../support/tenancy.ts.
 *
 * The cases that create a tenant need ALLOW_MUTATION=1 and PLATFORM_TOKEN. Kelta Next has no
 * tenant delete (spec 02 Q11): each created tenant is decommissioned at the end.
 */
import { test, expect, type APIRequestContext } from '@playwright/test';
import { storedId, wire } from '../../support/wire';
import {
  gateOnTenancySlices,
  ALLOW_MUTATION,
  SETTLE_MS,
  WAITS,
  admin,
  anonymousAt,
  call,
  claimUser,
  createTenant,
  createUser,
  deactivateUser,
  errorsOf,
  eventually,
  expectError,
  findSettingValue,
  grantPlatformAdmin,
  identityOf,
  issuerPathSegment,
  member,
  mintClaimLink,
  need,
  needIssuerBase,
  ownTenantId,
  platform,
  resourceOf,
  removeSettingValue,
  resourcesOf,
  revokePlatformAdmin,
  runsWhen,
  setTenantStatus,
  slicesBuilt,
  uniqueEmail,
  uniqueSlug,
  writeSettingValue,
  type Client,
  type CreatedTenant,
} from '../support/tenancy';

gateOnTenancySlices();

/** A UUID no row has: the 403 cases must answer before any lookup. */
const NO_SUCH_ID = wire('tnt', '00000000-0000-7000-8000-000000000000');

const created: CreatedTenant[] = [];
const madeUsers: string[] = [];

function platformForMutation(): Client {
  test.skip(!ALLOW_MUTATION, WAITS.mutation);
  return need(platform, WAITS.platform);
}

async function newTenant(request: APIRequestContext, attributes: Record<string, unknown> = {}): Promise<CreatedTenant> {
  const tenant = await createTenant(request, platformForMutation(), attributes);
  created.push(tenant);
  return tenant;
}

async function createWithSlug(request: APIRequestContext, client: Client, slug: string) {
  return call(request, client, 'POST', '/api/admin/tenants', {
    data: { type: 'tenants', attributes: { slug, name: `Acceptance ${slug}`, adminEmail: uniqueEmail() } },
  });
}

/** The anonymous tenant view through the edge answers 200 for a routable tenant, 404 otherwise. */
async function routableStatus(request: APIRequestContext, slug: string): Promise<number> {
  return (await call(request, anonymousAt(slug), 'GET', '/api/tenants')).status;
}

test.afterAll(async ({ request }) => {
  for (const id of madeUsers) {
    await deactivateUser(request, id);
  }
  if (platform === null) {
    return;
  }
  for (const tenant of created) {
    await setTenantStatus(request, platform, tenant.id, 'DECOMMISSIONED');
  }
});

test.use({trace: 'off'});

test.describe('the tenants collection', () => {
  test('tenants is read-only through the generic API', async ({ request }) => {
    // spec C2: every write answers 403 READ_ONLY_COLLECTION, platform admins included
    const id = await ownTenantId(request, admin);
    const callers = platform === null ? [admin] : [admin, platform];
    for (const client of callers) {
      expectError(
        await call(request, client, 'POST', '/api/tenants', { data: { type: 'tenants', attributes: { slug: uniqueSlug(), name: 'x' } } }),
        403,
        'READ_ONLY_COLLECTION',
      );
      expectError(
        await call(request, client, 'PATCH', `/api/tenants/${id}`, { data: { type: 'tenants', id, attributes: { name: 'x' } } }),
        403,
        'READ_ONLY_COLLECTION',
      );
      expectError(await call(request, client, 'DELETE', `/api/tenants/${id}`), 403, 'READ_ONLY_COLLECTION');
    }
  });
});

test.describe('the platform tenant API', () => {
  test('a tenant admin cannot use the platform tenant API', async ({ request }) => {
    // spec R9, C2: 403 before the body is read
    expectError(await call(request, admin, 'GET', '/api/admin/tenants'), 403, 'FORBIDDEN');
    expectError(await call(request, admin, 'POST', '/api/admin/tenants', '{"data":'), 403, 'FORBIDDEN');
    expectError(await call(request, admin, 'GET', '/api/admin/platform-admins'), 403, 'FORBIDDEN');
  });

  test('a tenant admin cannot change its own tenant through the platform API', async ({ request }) => {
    // spec R9, C2 (review finding 13): edition and status of its own tenant, admin and member
    const id = await ownTenantId(request, admin);
    const callers = member === null ? [admin] : [admin, member];
    for (const client of callers) {
      for (const attributes of [{ edition: 'ENTERPRISE' }, { status: 'SUSPENDED' }, { name: 'x' }]) {
        const result = await call(request, client, 'PATCH', `/api/admin/tenants/${id}`, {
          data: { type: 'tenants', id, attributes },
        });
        expectError(result, 403, 'FORBIDDEN');
      }
      expectError(await call(request, client, 'GET', `/api/admin/tenants/${id}`), 403, 'FORBIDDEN');
    }
  });

  test('a platform admin lists every tenant', async ({ request }) => {
    // spec R5: the platform list is not narrowed to the caller's tenant
    const client = need(platform, WAITS.platform);
    const result = await call(request, client, 'GET', '/api/admin/tenants?page[size]=200');
    expect(result.status, JSON.stringify(result.body)).toBe(200);
    const ids = resourcesOf(result).map((row) => row.id);
    expect(ids).toContain(await ownTenantId(request, admin));
    const slugs = resourcesOf(result).map((row) => String(row.attributes.slug));
    expect([...slugs].sort(), 'ordered by slug').toEqual(slugs);
  });

  test('create answers an ACTIVE tenant', async ({ request }) => {
    // spec R3, C1: 201, ACTIVE at once; C11: the edge serves it within SETTLE_MS
    const tenant = await newTenant(request);
    const one = await call(request, platformForMutation(), 'GET', `/api/admin/tenants/${tenant.id}`);
    expect(one.status, JSON.stringify(one.body)).toBe(200);
    expect(resourceOf(one).attributes.status).toBe('ACTIVE');
    expect(typeof resourceOf(one).attributes.edition, 'edition filled from tenancy.default-tier').toBe('string');
    await eventually(`the edge serves ${tenant.slug}`, async () => (await routableStatus(request, tenant.slug)) === 200);
  });

  test('create ignores status and parentTenantId', async ({ request }) => {
    // spec Tenant lifecycle contract (review finding 16): the write is built from an allow-list
    const client = platformForMutation();
    const parent = await ownTenantId(request, admin);
    const tenant = await newTenant(request, { status: 'SUSPENDED', parentTenantId: parent });
    const one = await call(request, client, 'GET', `/api/admin/tenants/${tenant.id}`);
    expect(one.status, JSON.stringify(one.body)).toBe(200);
    expect(resourceOf(one).attributes.status).toBe('ACTIVE');
    expect(resourceOf(one).attributes.parentTenantId ?? null).toBeNull();
  });

  test('create trims and lower-cases the slug', async ({ request }) => {
    // spec R1
    const client = platformForMutation();
    const slug = uniqueSlug();
    const result = await createWithSlug(request, client, `  ${slug.toUpperCase()}  `);
    expect(result.status, JSON.stringify(result.body)).toBe(201);
    const row = resourceOf(result);
    created.push({ id: row.id, slug, adminUserId: '' });
    expect(row.attributes.slug).toBe(slug);
  });

  test('create refuses a slug outside the pattern', async ({ request }) => {
    // spec R2: ^[a-z][a-z0-9-]{1,61}[a-z0-9]$
    const client = platformForMutation();
    const tooLong = `a${'b'.repeat(63)}`;
    for (const slug of ['ab', '1abc', 'abc-', 'ab_c', 'a.bc', tooLong]) {
      const result = await createWithSlug(request, client, slug);
      expect(result.status, `${slug}: ${JSON.stringify(result.body)}`).toBe(400);
      const atSlug = errorsOf(result).some((error) => error.source?.pointer === '/data/attributes/slug');
      expect(atSlug, `${slug}: an error at the slug in ${JSON.stringify(result.body)}`).toBe(true);
    }
  });

  test('create refuses a duplicate slug', async ({ request }) => {
    // spec R2: unique across all tenants
    const tenant = await newTenant(request);
    expectError(await createWithSlug(request, platformForMutation(), tenant.slug), 400, 'unique', 'slug');
  });

  test('create refuses a reserved slug', async ({ request }) => {
    // spec C6 (review finding 14) and spec p1/10 → Reserved top-level segments: the edge's own
    // segments are refused by mechanism, from the route registry (`actuator`, `api`, `internal`,
    // the shell's `ui`: every topology) and the first segment of the issuer base's path, if it has
    // one (`auth` on kn-dev's all-in-one stack). An issuer on its own host with no path (the split
    // stack) takes no segment, so there `auth` is an ordinary slug: nothing keeps a list of it.
    // `tenancy.reserved-slugs` is seeded `[]` and only adds an operator's words (rule 1), so a
    // word such as `platform` is reserved only once the platform value lists it.
    const client = platformForMutation();
    const issuerSegment = issuerPathSegment();
    for (const slug of ['actuator', 'api', 'internal', 'ui', ...(issuerSegment === null ? [] : [issuerSegment])]) {
      expectError(await createWithSlug(request, client, slug), 400, 'reserved', 'slug');
    }
    if (issuerSegment === null) {
      const result = await createWithSlug(request, client, 'auth');
      expect(errorsOf(result).map((error) => error.code), JSON.stringify(result.body)).not.toContain('reserved');
      if (result.status === 201) {
        created.push({ id: resourceOf(result).id, slug: 'auth', adminUserId: String((result.body.meta as Record<string, unknown> | undefined)?.adminUserId) });
      } else {
        // a tenant `auth` from an earlier run on this stack: a decommissioned tenant keeps its slug
        expectError(result, 400, 'unique', 'slug');
      }
    }
    const word = uniqueSlug();
    // The platform value of tenancy.reserved-slugs, through setting-values (spec p2/40 → Settings).
    const before = await findSettingValue(request, client, 'tenancy.reserved-slugs', 'platform');
    const put = await writeSettingValue(request, client, 'tenancy.reserved-slugs', [word], 'platform');
    expect([200, 201], JSON.stringify(put.body)).toContain(put.status);
    try {
      await new Promise((resolve) => setTimeout(resolve, SETTLE_MS));
      expectError(await createWithSlug(request, client, word), 400, 'reserved', 'slug');
    } finally {
      if (before === null) {
        const removed = await removeSettingValue(request, client, 'tenancy.reserved-slugs', 'platform');
        expect(removed?.status, JSON.stringify(removed?.body)).toBe(204);
      } else {
        const restored = await writeSettingValue(request, client, 'tenancy.reserved-slugs', before.value, 'platform');
        expect(restored.status, JSON.stringify(restored.body)).toBe(200);
      }
    }
  });

  test('the slug cannot change', async ({ request }) => {
    // spec C5
    const tenant = await newTenant(request);
    const result = await call(request, platformForMutation(), 'PATCH', `/api/admin/tenants/${tenant.id}`, {
      data: { type: 'tenants', id: tenant.id, attributes: { slug: uniqueSlug() } },
    });
    expectError(result, 400, 'immutable', 'slug');
  });

  test('a platform admin changes name and edition', async ({ request }) => {
    // spec R5
    const client = platformForMutation();
    const tenant = await newTenant(request);
    const result = await call(request, client, 'PATCH', `/api/admin/tenants/${tenant.id}`, {
      data: { type: 'tenants', id: tenant.id, attributes: { name: `Renamed ${tenant.slug}`, edition: 'ENTERPRISE' } },
    });
    expect(result.status, JSON.stringify(result.body)).toBe(200);
    expect(resourceOf(result).attributes).toMatchObject({ name: `Renamed ${tenant.slug}`, edition: 'ENTERPRISE' });
  });

  test('suspend and reactivate', async ({ request }) => {
    // spec R5, C4
    const client = platformForMutation();
    const tenant = await newTenant(request);
    expect((await setTenantStatus(request, client, tenant.id, 'SUSPENDED')).status).toBe(200);
    expect((await setTenantStatus(request, client, tenant.id, 'ACTIVE')).status).toBe(200);
  });

  test('a suspended tenant is not routable', async ({ request }) => {
    // spec C3 (P1): a suspended tenant answers like an unknown slug
    const client = platformForMutation();
    const tenant = await newTenant(request);
    await eventually('the new tenant is served', async () => (await routableStatus(request, tenant.slug)) === 200);
    expect((await setTenantStatus(request, client, tenant.id, 'SUSPENDED')).status).toBe(200);
    await eventually('the suspended tenant is 404', async () => (await routableStatus(request, tenant.slug)) === 404);
    const reply = await call(request, anonymousAt(tenant.slug), 'GET', '/api/tenants');
    expectError(reply, 404, 'TENANT_NOT_FOUND');
    expect((await setTenantStatus(request, client, tenant.id, 'ACTIVE')).status).toBe(200);
    await eventually('the reactivated tenant is served', async () => (await routableStatus(request, tenant.slug)) === 200);
  });

  test('status transitions are checked', async ({ request }) => {
    // spec C4: DECOMMISSIONED is terminal; PROVISIONING is the converter's alone
    const client = platformForMutation();
    const tenant = await newTenant(request);
    expectError(await setTenantStatus(request, client, tenant.id, 'PROVISIONING'), 409, 'INVALID_STATUS_TRANSITION');
    expect((await setTenantStatus(request, client, tenant.id, 'DECOMMISSIONED')).status).toBe(200);
    for (const status of ['ACTIVE', 'SUSPENDED', 'PROVISIONING']) {
      expectError(await setTenantStatus(request, client, tenant.id, status), 409, 'INVALID_STATUS_TRANSITION');
    }
  });

  test('a decommissioned tenant cannot be changed', async ({ request }) => {
    // spec C4 (review finding 16): any PATCH of a DECOMMISSIONED tenant is 409
    const client = platformForMutation();
    const tenant = await newTenant(request);
    expect((await setTenantStatus(request, client, tenant.id, 'DECOMMISSIONED')).status).toBe(200);
    for (const attributes of [{ name: `Renamed ${tenant.slug}` }, { edition: 'ENTERPRISE' }]) {
      const result = await call(request, client, 'PATCH', `/api/admin/tenants/${tenant.id}`, {
        data: { type: 'tenants', id: tenant.id, attributes },
      });
      expectError(result, 409, 'INVALID_STATUS_TRANSITION');
    }
  });

  test('a decommissioned tenant is not routable', async ({ request }) => {
    // spec R6
    const client = platformForMutation();
    const tenant = await newTenant(request);
    expect((await setTenantStatus(request, client, tenant.id, 'DECOMMISSIONED')).status).toBe(200);
    await eventually('the decommissioned tenant is 404', async () => (await routableStatus(request, tenant.slug)) === 404);
  });

  test('a decommissioned tenant keeps its slug', async ({ request }) => {
    // spec R10
    const client = platformForMutation();
    const tenant = await newTenant(request);
    expect((await setTenantStatus(request, client, tenant.id, 'DECOMMISSIONED')).status).toBe(200);
    expectError(await createWithSlug(request, client, tenant.slug), 400, 'unique', 'slug');
  });

  test('the first admin can claim the tenant', async ({ playwright, request }) => {
    // spec R4, C9 (P2): the admin has no credential until 09a's claim link sets one
    test.skip(!slicesBuilt('09a'), runsWhen('09a'));
    needIssuerBase();
    const client = platformForMutation();
    const tenant = await newTenant(request);
    expect(tenant.adminUserId).toMatch(/^usr_[0-9A-Za-z]{22}$/);
    // a platform admin mints the first admin's link in the new tenant (09a "Claim links")
    const claimed = await claimUser(playwright, request, client, tenant.adminUserId, tenant.id);
    expect(claimed.status, 'the claim post').toBe(200);
    // the admin now has a credential: another link is refused, so the claim set it
    const again = await mintClaimLink(request, client, tenant.adminUserId, tenant.id);
    expect(again.status, 'a second link for the claimed admin').toBe(409);
    expect(errorsOf(again).map((error) => error.code)).toContain('CREDENTIAL_EXISTS');
  });
});

test.describe('platform-admin grants', () => {
  test('a tenant admin cannot grant itself platform admin', async ({ request }) => {
    // spec C10 (review finding 13): POST and DELETE are 403 for a tenant admin and a member
    const tenantId = await ownTenantId(request, admin);
    const callers = member === null ? [admin] : [admin, member];
    for (const client of callers) {
      const self = await identityOf(request, client);
      expectError(await grantPlatformAdmin(request, client, tenantId, self.userId), 403, 'FORBIDDEN');
      expectError(await revokePlatformAdmin(request, client, NO_SUCH_ID), 403, 'FORBIDDEN');
      expectError(await call(request, client, 'GET', '/api/admin/platform-admins'), 403, 'FORBIDDEN');
      expectError(await call(request, client, 'GET', `/api/admin/platform-admins/${wire('pad', crypto.randomUUID())}`), 403, 'FORBIDDEN');
    }
    const permissions = await call(request, admin, 'GET', '/api/me/permissions');
    expect((resourceOf(permissions).attributes.systemPermissions as Record<string, unknown>).MANAGE_TENANTS).toBe(false);
  });

  test('platform admins are granted and revoked', async ({ request }) => {
    // spec C10: a grant is a platform_admin row; MANAGE_TENANTS follows it
    const client = platformForMutation();
    const adminIdentity = await identityOf(request, admin);
    const tenantId = await ownTenantId(request, admin);
    const granted = await grantPlatformAdmin(request, client, tenantId, adminIdentity.userId);
    expect(granted.status, JSON.stringify(granted.body)).toBe(201);
    const grantId = resourceOf(granted).id;
    expect(grantId).toMatch(/^pad_[0-9A-Za-z]{22}$/);

    try {
      const listed = resourcesOf(await call(request, client, 'GET', '/api/admin/platform-admins'));
      const row = listed.find((item) => item.id === grantId);
      expect(row).toBeDefined();
      const read = await call(request, client, 'GET', `/api/admin/platform-admins/${grantId}`);
      expect(read.status, JSON.stringify(read.body)).toBe(200);
      expect(resourceOf(read)).toEqual(row);
      const raw = storedId('pad', grantId);
      for (const [invalid, reason] of [[raw, 'bareUuid'], [wire('usr', raw), 'wrongIdPrefix'], ['not-a-grant', 'malformed']]) {
        const refused = await call(request, client, 'GET', `/api/admin/platform-admins/${invalid}`);
        expectError(refused, 404, 'NOT_FOUND');
        expect(errorsOf(refused)[0]?.meta).toMatchObject({ reason, expectedPrefix: 'pad' });
      }

      const permissions = await call(request, admin, 'GET', '/api/me/permissions');
      expect((resourceOf(permissions).attributes.systemPermissions as Record<string, unknown>).MANAGE_TENANTS).toBe(true);
      expectError(await grantPlatformAdmin(request, client, tenantId, adminIdentity.userId), 409, 'DUPLICATE');
    } finally {
      expect((await revokePlatformAdmin(request, client, grantId)).status).toBe(204);
    }
    const after = await call(request, admin, 'GET', '/api/me/permissions');
    expect((resourceOf(after).attributes.systemPermissions as Record<string, unknown>).MANAGE_TENANTS).toBe(false);
    // spec C26: a revoked grant keeps its row, is no longer listed, and cannot be revoked twice
    const listed = resourcesOf(await call(request, client, 'GET', '/api/admin/platform-admins')).map((row) => row.id);
    expect(listed).not.toContain(grantId);
    expect((await revokePlatformAdmin(request, client, grantId)).status).toBe(404);
  });

  test('a grant needs an ACTIVE INTERNAL user of a routable tenant', async ({ request }) => {
    // spec platform tenant API, C10 (review finding 13): each case answers 400
    const client = platformForMutation();
    const tenantId = await ownTenantId(request, admin);

    const portal = await createUser(request, { email: uniqueEmail(), userType: 'PORTAL' });
    madeUsers.push(portal);
    expectError(await grantPlatformAdmin(request, client, tenantId, portal), 400);

    const inactive = await createUser(request, { email: uniqueEmail() });
    madeUsers.push(inactive);
    await deactivateUser(request, inactive);
    expectError(await grantPlatformAdmin(request, client, tenantId, inactive), 400);

    const suspended = await newTenant(request);
    expect((await setTenantStatus(request, client, suspended.id, 'SUSPENDED')).status).toBe(200);
    expectError(await grantPlatformAdmin(request, client, suspended.id, suspended.adminUserId), 400);
  });

  test('suspending the tenant of the last platform admin is refused', async ({ request }) => {
    // spec C10 (review finding 7): LAST_PLATFORM_ADMIN counts effective grants, not rows.
    // Runs only when every grant lives in the platform admin's own tenant. If the stack is
    // wrong, this case locks its platform admins out: recover with 09a's bootstrap grant
    // command. Throwaway stack only.
    const client = platformForMutation();
    const own = await ownTenantId(request, client);
    const grants = resourcesOf(await call(request, client, 'GET', '/api/admin/platform-admins'));
    const elsewhere = grants.filter((row) => row.attributes.granteeTenantId !== own).length;
    test.skip(
      grants.length === 0 || elsewhere > 0,
      `${elsewhere} grants live in another tenant; this case needs every grant in the platform admin's own tenant`,
    );
    for (const status of ['SUSPENDED', 'DECOMMISSIONED']) {
      const result = await setTenantStatus(request, client, own, status);
      if (result.status === 200 && status === 'SUSPENDED') {
        await setTenantStatus(request, client, own, 'ACTIVE');
      }
      expectError(result, 409, 'LAST_PLATFORM_ADMIN');
    }
  });

  test('the last platform admin cannot be removed', async ({ request }) => {
    // spec C10: LAST_PLATFORM_ADMIN. Only runs when the stack has exactly one grant.
    const client = platformForMutation();
    const grants = resourcesOf(await call(request, client, 'GET', '/api/admin/platform-admins'));
    test.skip(grants.length !== 1, `the stack has ${grants.length} grants; this case needs exactly one`);
    expectError(await call(request, client, 'DELETE', `/api/admin/platform-admins/${grants[0].id}`), 409, 'LAST_PLATFORM_ADMIN');
  });
});
