/**
 * P2.06 — quotas are enforced where they are consumed (spec:
 * kn-dev/specs/p2/06-quotas-tiers.md → Enforcement: the quota stage; R6–R8, R15, C2–C4, C6, C10).
 *
 * Kelta Next suite. Every case is `forSlice('p2/06')` (tag `@p2-06`) and needs the Phase 1
 * collection and tenancy slices. Black-box: HTTP only. Environment: support/tenancy.ts
 * (API_BASE_URL, API_TOKEN, PLATFORM_TOKEN, ALLOW_MUTATION).
 *
 * Each case reads tenant A's current usage of one quota (`meta.usage`), then has the platform
 * admin set tenant A's limit to exactly that usage through `/api/admin/tenants/{id}/setting-values`
 * (the quotas are protected: tenant A's admin cannot), so one more consume is refused without
 * creating many rows. Every case puts the tenant value back and deactivates or deletes what it
 * made. They need PLATFORM_TOKEN and ALLOW_MUTATION=1.
 */
import { test, expect, type APIRequestContext } from '@playwright/test';
import { withCollectionPrefix } from '../../support/wire';
import {
  createUserCollection,
  deleteCollection,
  fieldRows,
  gateOnCollectionSlices,
  postCollection,
  postField,
  show,
  tenantA,
  uniqueName,
} from '../support/collections';
import {
  ALLOW_MUTATION,
  WAITS,
  admin,
  call,
  createUser,
  deactivateUser,
  errorsOf,
  isRecord,
  need,
  ownTenantId,
  platform,
  resourceOf,
  resourcesOf,
  uniqueEmail,
  type ApiError,
  type ApiResult,
  type Client,
} from '../support/tenancy';
import { forSlice } from '../support/slices';

gateOnCollectionSlices();

// ---------------------------------------------------------------------------------------------
// Tenant A's limits, as the platform admin sets them (spec → Another tenant's settings).
// ---------------------------------------------------------------------------------------------

interface Fixture {
  readonly operator: Client;
  readonly tenantId: string;
}

async function fixture(request: APIRequestContext): Promise<Fixture> {
  const operator = need(platform, WAITS.platform);
  test.skip(!ALLOW_MUTATION, WAITS.mutation);
  return { operator, tenantId: await ownTenantId(request, admin) };
}

function nested(fx: Fixture, rest: string): string {
  return `/api/admin/tenants/${encodeURIComponent(fx.tenantId)}${rest}`;
}

/** `meta.usage.used` of a quota for tenant A, as its own admin reads it. */
async function used(request: APIRequestContext, key: string): Promise<number> {
  const result = await call(request, admin, 'GET', `/api/admin/settings/${key}`);
  expect(result.status, JSON.stringify(result.body)).toBe(200);
  const data = result.body.data;
  const meta = isRecord(data) && isRecord(data.meta) ? data.meta : {};
  const usage = isRecord(meta.usage) ? meta.usage : {};
  expect(typeof usage.used, `${key} meta.usage.used`).toBe('number');
  return usage.used as number;
}

/** The stored tenant value of `key` for tenant A: its id and value, or null. */
async function stored(request: APIRequestContext, fx: Fixture, key: string): Promise<{ id: string; value: unknown } | null> {
  const result = await call(request, fx.operator, 'GET', nested(fx, `/setting-values?filter[key]=${key}`));
  expect(result.status, JSON.stringify(result.body)).toBe(200);
  const row = resourcesOf(result).find((item) => item.attributes.key === key);
  return row === undefined ? null : { id: row.id, value: row.attributes.value };
}

/** Sets tenant A's limit; waits until tenant A's own read resolves it from the tenant value. */
async function setLimit(request: APIRequestContext, fx: Fixture, key: string, value: number | null): Promise<void> {
  const current = await stored(request, fx, key);
  const result =
    current === null
      ? await call(request, fx.operator, 'POST', nested(fx, '/setting-values'), {
          data: { type: 'setting-values', attributes: { key, scope: 'tenant', value } },
        })
      : await call(request, fx.operator, 'PATCH', nested(fx, `/setting-values/${current.id}`), {
          data: { type: 'setting-values', id: current.id, attributes: { value } },
        });
  expect(result.status, `${key} = ${value}: ${JSON.stringify(result.body)}`).toBe(current === null ? 201 : 200);
  const deadline = Date.now() + 5000;
  for (;;) {
    const read = await call(request, admin, 'GET', `/api/admin/settings/${key}`);
    const attributes = isRecord(read.body.data) && isRecord(read.body.data.attributes) ? read.body.data.attributes : {};
    const source = isRecord(attributes.source) ? attributes.source : {};
    if (source.scope === 'tenant' && attributes.value === value) {
      return;
    }
    if (Date.now() > deadline) {
      throw new Error(`${key} did not resolve to ${value} for tenant A: ${JSON.stringify(read.body)}`);
    }
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
}

/** Runs `body` with tenant A's limit of `key` at `value`, then puts the stored value back. */
async function withLimit(
  request: APIRequestContext,
  fx: Fixture,
  key: string,
  value: number | null,
  body: () => Promise<void>,
): Promise<void> {
  const before = await stored(request, fx, key);
  try {
    await setLimit(request, fx, key, value);
    await body();
  } finally {
    if (before === null) {
      const now = await stored(request, fx, key);
      if (now !== null) {
        await call(request, fx.operator, 'DELETE', nested(fx, `/setting-values/${now.id}`));
      }
    } else {
      await setLimit(request, fx, key, before.value as number | null);
    }
  }
}

/** The `QUOTA_EXCEEDED` refusal (spec C6): 409, the key, the limit and the usage in `meta`. */
function expectQuotaExceeded(result: ApiResult, key: string, limit: number): ApiError {
  expect(result.status, JSON.stringify(result.body)).toBe(409);
  const error = errorsOf(result).find((item) => item.code === 'QUOTA_EXCEEDED');
  expect(error, JSON.stringify(result.body)).toBeDefined();
  expect(error?.meta).toMatchObject({ quota: key, limit });
  expect(Number(error?.meta?.used)).toBeGreaterThanOrEqual(limit);
  return error as ApiError;
}

function postQuotaCollection(request: APIRequestContext): Promise<ApiResult> {
  const name = uniqueName('acc_p206');
  return withCollectionPrefix(name, (idPrefix) => postCollection(request, tenantA, { name, displayName: 'Quota', idPrefix }));
}

function postUser(request: APIRequestContext, attributes: Record<string, unknown>): Promise<ApiResult> {
  return call(request, admin, 'POST', '/api/users', { data: { type: 'users', attributes } });
}

function setStatus(request: APIRequestContext, id: string, status: string): Promise<ApiResult> {
  return call(request, admin, 'PATCH', `/api/users/${id}`, { data: { type: 'users', id, attributes: { status } } });
}

test.describe('P2.06 quota enforcement', forSlice('p2/06'), () => {
  test('a collection create at the limit is 409 QUOTA_EXCEEDED', async ({ request }) => {
    // spec R6, C6: active non-system collections; the next create succeeds once the limit allows
    const fx = await fixture(request);
    const made: string[] = [];
    try {
      const inUse = await used(request, 'quota.max-collections');
      await withLimit(request, fx, 'quota.max-collections', inUse, async () => {
        const refused = await postQuotaCollection(request);
        expectQuotaExceeded(refused, 'quota.max-collections', inUse);
        expect(await used(request, 'quota.max-collections'), 'a refused create adds nothing').toBe(inUse);
      });
      const allowed = await postQuotaCollection(request);
      expect(allowed.status, show(allowed)).toBe(201);
      made.push(resourceOf(allowed).id);
    } finally {
      for (const id of made) {
        await deleteCollection(request, tenantA, id);
      }
    }
  });

  test('a field create at the per-collection limit is refused', async ({ request }) => {
    // spec R7, C10: active fields of that collection only; another collection is not affected
    const fx = await fixture(request);
    const target = await createUserCollection(request, tenantA, [{ name: 'first', type: 'STRING' }], {}, {deferRecordRouteUntilAuthorized: true});
    const other = await createUserCollection(request, tenantA, [], {}, {deferRecordRouteUntilAuthorized: true});
    try {
      const active = (await fieldRows(request, tenantA, target.id)).filter((row) => row.attributes.active !== false);
      await withLimit(request, fx, 'quota.max-fields-per-collection', active.length, async () => {
        const refused = await postField(request, tenantA, target.id, { name: 'second', type: 'STRING' });
        const error = expectQuotaExceeded(refused, 'quota.max-fields-per-collection', active.length);
        expect(error.meta?.parentId).toBe(target.id);
        const otherActive = (await fieldRows(request, tenantA, other.id)).filter((row) => row.attributes.active !== false);
        if (otherActive.length < active.length) {
          const elsewhere = await postField(request, tenantA, other.id, { name: 'elsewhere', type: 'STRING' });
          expect(elsewhere.status, `the limit is per collection: ${show(elsewhere)}`).toBe(201);
        }
      });
    } finally {
      await deleteCollection(request, tenantA, target);
      await deleteCollection(request, tenantA, other);
    }
  });

  test('a user create at the seat limit is refused', async ({ request }) => {
    // spec C3, C6: INTERNAL users in ACTIVE, LOCKED or PENDING_ACTIVATION take seats
    const fx = await fixture(request);
    const inUse = await used(request, 'quota.max-users');
    await withLimit(request, fx, 'quota.max-users', inUse, async () => {
      const refused = await postUser(request, { email: uniqueEmail('acc-p206') });
      expectQuotaExceeded(refused, 'quota.max-users', inUse);
    });
  });

  test('a reactivation at the seat limit is refused', async ({ request }) => {
    // spec C4: an update that makes a row count is checked like a create
    const fx = await fixture(request);
    const first = await createUser(request, { email: uniqueEmail('acc-p206') });
    const second: string[] = [];
    try {
      const inUse = await used(request, 'quota.max-users');
      await withLimit(request, fx, 'quota.max-users', inUse, async () => {
        const off = await setStatus(request, first, 'INACTIVE');
        expect(off.status, 'a deactivation frees a seat and is never checked').toBe(200);
        const filled = await postUser(request, { email: uniqueEmail('acc-p206') });
        expect(filled.status, `the freed seat: ${JSON.stringify(filled.body)}`).toBe(201);
        second.push(resourceOf(filled).id);
        const back = await setStatus(request, first, 'ACTIVE');
        expectQuotaExceeded(back, 'quota.max-users', inUse);
      });
    } finally {
      await deactivateUser(request, first);
      for (const id of second) {
        await deactivateUser(request, id);
      }
    }
  });

  test('a portal user create at the portal seat limit is refused', async ({ request }) => {
    // spec R8, C3: portal seats are their own quota; a staff seat is still free
    const fx = await fixture(request);
    const portalInUse = await used(request, 'quota.max-portal-users');
    await withLimit(request, fx, 'quota.max-portal-users', portalInUse, async () => {
      const refused = await postUser(request, { email: uniqueEmail('acc-p206'), userType: 'PORTAL' });
      expectQuotaExceeded(refused, 'quota.max-portal-users', portalInUse);
    });
  });

  test('a limit below usage keeps every row', async ({ request }) => {
    // spec R15: lowering a limit removes nothing; existing rows stay readable and writable
    const fx = await fixture(request);
    const existing = await createUserCollection(request, tenantA, [], {}, {deferRecordRouteUntilAuthorized: true});
    try {
      await withLimit(request, fx, 'quota.max-collections', 0, async () => {
        const read = await call(request, admin, 'GET', `/api/collections/${existing.id}`);
        expect(read.status, show(read)).toBe(200);
        const renamed = await call(request, admin, 'PATCH', `/api/collections/${existing.id}`, {
          data: { type: 'collections', id: existing.id, attributes: { displayName: 'Still here' } },
        });
        expect(renamed.status, `an update adds nothing: ${show(renamed)}`).toBe(200);
        const refused = await postQuotaCollection(request);
        expectQuotaExceeded(refused, 'quota.max-collections', 0);
      });
    } finally {
      await deleteCollection(request, tenantA, existing);
    }
  });

  test('a null limit lets every create through', async ({ request }) => {
    // spec C2: `null` is no limit
    const fx = await fixture(request);
    const made: string[] = [];
    try {
      await withLimit(request, fx, 'quota.max-collections', null, async () => {
        const created = await postQuotaCollection(request);
        expect(created.status, show(created)).toBe(201);
        made.push(resourceOf(created).id);
      });
    } finally {
      for (const id of made) {
        await deleteCollection(request, tenantA, id);
      }
    }
  });
});
