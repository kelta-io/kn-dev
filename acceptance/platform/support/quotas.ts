/**
 * P2.06 — shared helpers for the quota and tier specs in ../tests (spec:
 * kn-dev/specs/p2/06-quotas-tiers.md). Not a test file.
 *
 * Kelta Next only. The environment is support/settings.ts's: API_BASE_URL, ADMIN_TOKEN and
 * MEMBER_TOKEN for tenant A, PLATFORM_TOKEN (and PLATFORM_BASE_URL) for a platform admin, who
 * signs in to another tenant, TENANT_B_BASE_URL and TENANT_B_TOKEN for tenant B, ALLOW_MUTATION.
 *
 * The routes these helpers call are the slice's own (spec → Tier admin API, Another tenant's
 * settings): every write is a JSON:API 1.1 document (spec p2/40), so the platform admin changes
 * tenant A's values and edition without signing in to tenant A.
 */
import { expect, type APIRequestContext } from '@playwright/test';

import {
  call,
  isRecord,
  ownTenantId,
  resourceOf,
  resourcesOf,
  until,
  type ApiResult,
  type Client,
  type EffectiveSetting,
} from './settings';

/** The core quotas this slice seeds, with their tier values (spec → Seeded definitions). */
export const CORE_QUOTAS = {
  'quota.max-users': { counter: 'count', FREE: 5, PROFESSIONAL: 100, ENTERPRISE: 1000, UNLIMITED: null, default: 100 },
  'quota.max-portal-users': {
    counter: 'count',
    FREE: 25,
    PROFESSIONAL: 1000,
    ENTERPRISE: 10000,
    UNLIMITED: null,
    default: 1000,
  },
  'quota.max-collections': { counter: 'count', FREE: 10, PROFESSIONAL: 200, ENTERPRISE: 2000, UNLIMITED: null, default: 200 },
  'quota.max-fields-per-collection': {
    counter: 'count',
    FREE: 50,
    PROFESSIONAL: 500,
    ENTERPRISE: 1000,
    UNLIMITED: null,
    default: 500,
  },
  // Spec p2/18: unlimited until an operator sets a value, with no tier values.
  'quota.api-calls-per-day': { counter: 'period', default: null },
} as const;

/**
 * Guest budgets (spec p2/25 → Budget): `quota.` settings the edge debits at admission, with no
 * counter (their definitions' `quota` is null), so their reads carry no `meta.usage`.
 */
/**
 * Quota-category settings with no counter, so no `meta.usage`: the guest budgets (spec p2/25) and
 * the org tree's depth bound (kn-dev spec p9/01 R23, C8).
 */
export const COUNTERLESS_QUOTAS = [
  'quota.guest-api-calls-per-day',
  'quota.guest-records-per-day',
  'quota.guest-max-concurrent',
  'quota.max-tree-depth',
] as const;

export type QuotaKey = keyof typeof CORE_QUOTAS;
export const QUOTA_KEYS = Object.keys(CORE_QUOTAS) as QuotaKey[];

/** The seeded tier value of a quota, or undefined for a tier the slice does not seed. */
export function seededValue(key: QuotaKey, tier: string): number | null | undefined {
  const row = CORE_QUOTAS[key] as Record<string, unknown>;
  return tier in row && tier !== 'counter' && tier !== 'default' ? (row[tier] as number | null) : undefined;
}

/** `meta.usage` of an effective-settings resource (spec → Reads with usage). */
export interface Usage {
  readonly counter: 'count' | 'period';
  readonly used: number;
  readonly periodStart?: string;
  readonly periodEnd?: string;
  readonly per?: string;
  readonly parentId?: string;
}

export interface QuotaRead extends EffectiveSetting {
  readonly usage?: Usage;
}

function quotaOf(item: unknown): QuotaRead {
  if (!isRecord(item) || !isRecord(item.attributes)) {
    throw new Error(`expected an effective-settings resource, got ${JSON.stringify(item)}`);
  }
  expect(item.type).toBe('effective-settings');
  const meta = isRecord(item.meta) ? item.meta : {};
  const usage = isRecord(meta.usage) ? (meta.usage as unknown as Usage) : undefined;
  return { ...(item.attributes as unknown as EffectiveSetting), usage };
}

/** One setting from a read that answers one resource, with its usage. */
export function quotaReadOf(result: ApiResult): QuotaRead {
  expect(result.status, JSON.stringify(result.body)).toBe(200);
  return quotaOf(result.body.data);
}

/** Every setting from a read that answers a list, with their usage. */
export function quotaReadsOf(result: ApiResult): QuotaRead[] {
  expect(result.status, JSON.stringify(result.body)).toBe(200);
  const data = result.body.data;
  expect(Array.isArray(data), JSON.stringify(result.body)).toBe(true);
  return (data as unknown[]).map(quotaOf);
}

// ---------------------------------------------------------------------------------------------
// Tenant A, as the platform admin sees it (spec → Another tenant's settings).
// ---------------------------------------------------------------------------------------------

export function tenantPath(tenantId: string, rest: string): string {
  return `/api/admin/tenants/${encodeURIComponent(tenantId)}${rest}`;
}

/** Tenant A's id, read by its own admin (the one row of its tenant list). */
export async function tenantAId(request: APIRequestContext, admin: Client): Promise<string> {
  return ownTenantId(request, admin);
}

/** One setting of `tenantId`, read by the platform admin, with its chain and usage. */
export async function tenantSetting(
  request: APIRequestContext,
  operator: Client,
  tenantId: string,
  key: string,
): Promise<QuotaRead> {
  return quotaReadOf(await call(request, operator, 'GET', tenantPath(tenantId, `/settings/${encodeURIComponent(key)}`)));
}

/** The id of `tenantId`'s tenant value of `key`, or null when none is stored. */
export async function tenantValueId(
  request: APIRequestContext,
  operator: Client,
  tenantId: string,
  key: string,
): Promise<string | null> {
  const result = await call(
    request,
    operator,
    'GET',
    tenantPath(tenantId, `/setting-values?filter[key]=${encodeURIComponent(key)}`),
  );
  expect(result.status, JSON.stringify(result.body)).toBe(200);
  const rows = resourcesOf(result).filter((row) => row.attributes.key === key);
  expect(rows.length, `at most one tenant value of ${key}`).toBeLessThanOrEqual(1);
  return rows.length === 1 ? rows[0].id : null;
}

/** POSTs a tenant value of `key` for `tenantId`; returns the reply, asserting nothing. */
export function postTenantValue(
  request: APIRequestContext,
  operator: Client,
  tenantId: string,
  key: string,
  value: unknown,
  scope = 'tenant',
): Promise<ApiResult> {
  return call(request, operator, 'POST', tenantPath(tenantId, '/setting-values'), {
    data: { type: 'setting-values', attributes: { key, scope, value } },
  });
}

/** Sets `tenantId`'s tenant value of `key` (create or change) as the platform admin. */
export async function setTenantValue(
  request: APIRequestContext,
  operator: Client,
  tenantId: string,
  key: string,
  value: unknown,
): Promise<void> {
  const id = await tenantValueId(request, operator, tenantId, key);
  const result =
    id === null
      ? await postTenantValue(request, operator, tenantId, key, value)
      : await call(request, operator, 'PATCH', tenantPath(tenantId, `/setting-values/${id}`), {
          data: { type: 'setting-values', id, attributes: { value } },
        });
  expect(result.status, `set ${key} for ${tenantId}: ${JSON.stringify(result.body)}`).toBe(id === null ? 201 : 200);
  await until(
    () => tenantSetting(request, operator, tenantId, key),
    (seen) => seen.source.scope === 'tenant' && JSON.stringify(seen.value) === JSON.stringify(value),
  );
}

/** Removes `tenantId`'s tenant value of `key`, if any, as the platform admin. */
export async function clearTenantValue(
  request: APIRequestContext,
  operator: Client,
  tenantId: string,
  key: string,
): Promise<void> {
  const id = await tenantValueId(request, operator, tenantId, key);
  if (id === null) {
    return;
  }
  const result = await call(request, operator, 'DELETE', tenantPath(tenantId, `/setting-values/${id}`));
  expect(result.status, `clear ${key} for ${tenantId}: ${JSON.stringify(result.body)}`).toBe(204);
}

/** A tenant value as found, so a case can put it back with `restoreTenantValue`. */
export interface SavedTenantValue {
  readonly tenantId: string;
  readonly key: string;
  readonly set: boolean;
  readonly value?: unknown;
}

export async function saveTenantValue(
  request: APIRequestContext,
  operator: Client,
  tenantId: string,
  key: string,
): Promise<SavedTenantValue> {
  const id = await tenantValueId(request, operator, tenantId, key);
  if (id === null) {
    return { tenantId, key, set: false };
  }
  const result = await call(request, operator, 'GET', tenantPath(tenantId, `/setting-values/${id}`));
  expect(result.status, JSON.stringify(result.body)).toBe(200);
  return { tenantId, key, set: true, value: resourceOf(result).attributes.value };
}

export async function restoreTenantValue(
  request: APIRequestContext,
  operator: Client,
  saved: SavedTenantValue,
): Promise<void> {
  if (saved.set) {
    await setTenantValue(request, operator, saved.tenantId, saved.key, saved.value);
  } else {
    await clearTenantValue(request, operator, saved.tenantId, saved.key);
  }
}

// ---------------------------------------------------------------------------------------------
// A tenant's edition, through the platform tenant API (spec p1/06; spec → C7).
// ---------------------------------------------------------------------------------------------

export async function editionOf(request: APIRequestContext, operator: Client, tenantId: string): Promise<string> {
  const result = await call(request, operator, 'GET', `/api/admin/tenants/${encodeURIComponent(tenantId)}`);
  expect(result.status, JSON.stringify(result.body)).toBe(200);
  return String(resourceOf(result).attributes.edition);
}

export function patchEdition(
  request: APIRequestContext,
  operator: Client,
  tenantId: string,
  edition: unknown,
): Promise<ApiResult> {
  return call(request, operator, 'PATCH', `/api/admin/tenants/${encodeURIComponent(tenantId)}`, {
    data: { type: 'tenants', id: tenantId, attributes: { edition } },
  });
}

/** Moves `tenantId` to `edition` and waits until its settings resolve from that tier. */
export async function setEdition(
  request: APIRequestContext,
  operator: Client,
  tenantId: string,
  edition: string,
): Promise<void> {
  const result = await patchEdition(request, operator, tenantId, edition);
  expect(result.status, `edition ${edition}: ${JSON.stringify(result.body)}`).toBe(200);
  await until(
    () => tenantSetting(request, operator, tenantId, 'quota.max-users'),
    (seen) => (seen.chain ?? []).some((entry) => entry.scope === 'tier' && entry.scopeId === edition),
  );
}

// ---------------------------------------------------------------------------------------------
// Tiers (spec → Tier admin API).
// ---------------------------------------------------------------------------------------------

export function tierPath(code?: string): string {
  return code === undefined ? '/api/admin/tiers' : `/api/admin/tiers/${encodeURIComponent(code)}`;
}

export function postTier(
  request: APIRequestContext,
  operator: Client,
  attributes: Record<string, unknown>,
): Promise<ApiResult> {
  return call(request, operator, 'POST', tierPath(), { data: { type: 'tiers', attributes } });
}

/** A tier code no other run uses: upper-case letters, digits and `_`. */
export function uniqueTierCode(prefix = 'ACC_P206'): string {
  return `${prefix}_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 6)}`.toUpperCase();
}

/** Deletes a tier this case created, if it is still there; tolerates 404. */
export async function dropTier(request: APIRequestContext, operator: Client, code: string): Promise<void> {
  const result = await call(request, operator, 'DELETE', tierPath(code));
  expect([204, 404], `drop tier ${code}: ${JSON.stringify(result.body)}`).toContain(result.status);
}

/** Start of the current UTC day and of the next one, as RFC 3339 instants. */
export function utcDay(now = new Date()): { start: number; end: number } {
  const start = Date.UTC(now.getUTCFullYear(), now.getUTCMonth(), now.getUTCDate());
  return { start, end: start + 24 * 60 * 60 * 1000 };
}
