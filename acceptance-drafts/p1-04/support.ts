/**
 * P1.04 — shared environment and helpers for the HTTP drafts in this folder
 * (spec: kn-dev/specs/p1/04-settings.md). Not a test file.
 *
 * Status: not yet run.
 *
 * Environment:
 *   API_BASE_URL        required. Base URL up to, not including, "/api", for tenant A. Through
 *                       the gateway that is "<gateway>/<tenant A slug>". Tenant A must not be
 *                       the system tenant.
 *   ADMIN_TOKEN         required. Bearer token of a tenant A user with the System Administrator
 *                       profile (VIEW_SETUP, CUSTOMIZE_APPLICATION, MANAGE_USERS; not
 *                       MANAGE_TENANTS).
 *   MEMBER_TOKEN        required. Bearer token of a tenant A user with the Standard User
 *                       profile (none of VIEW_SETUP, CUSTOMIZE_APPLICATION, MANAGE_USERS,
 *                       MANAGE_TENANTS).
 *   MEMBER_USER_ID      optional. That member's user id. The user-scope cases skip without it.
 *   MEMBER_PROFILE_ID   optional. That member's profile id. The profile-scope cases skip
 *                       without it.
 *   PLATFORM_BASE_URL   optional. Base URL for the system tenant ("<gateway>/<system slug>").
 *   PLATFORM_TOKEN      optional. Bearer token of a platform admin: a system-tenant user whose
 *                       profile grants MANAGE_TENANTS. The platform cases skip without both.
 *   PORTAL_TOKEN        optional. Bearer token of a tenant A portal user (user type PORTAL).
 *   TENANT_B_BASE_URL   optional. Same as API_BASE_URL for a second tenant B; the
 *   TENANT_B_TOKEN      cross-tenant cases skip without both. TENANT_B_TOKEN is a tenant B admin.
 *   STACK               "today" (default) or "kn". "kn" runs the new-stack-only cases.
 *   SHOW_TODAY          optional. "1" runs the new-stack-only cases on today's stack as well,
 *                       so their expected failures show. Never set it in CI.
 *   ALLOW_MUTATION      optional. "1" runs the cases that change a tenant's tier, governor
 *                       limits or settings bag, or a platform or tier setting value. Each such
 *                       case restores what it changed, but other suites running at the same
 *                       time can see the change. Use a throwaway stack.
 *   KN_PHASE            optional. The highest kn phase the stack under test has built
 *                       (default 1). Cases for Phase 2 settings and endpoints need 2.
 */
import { expect, type APIRequestContext } from '@playwright/test';

export const STACK: 'today' | 'kn' = process.env.STACK === 'kn' ? 'kn' : 'today';
export const SHOW_TODAY = process.env.SHOW_TODAY === '1';
export const ALLOW_MUTATION = process.env.ALLOW_MUTATION === '1';
export const KN_PHASE = Number(process.env.KN_PHASE ?? '1');

/** True when a new-stack-only case should run. */
export const RUN_KN_ONLY = STACK === 'kn' || SHOW_TODAY;

/** The system tenant (spec 02 Terms, spec 03 R33). */
export const SYSTEM_TENANT_ID = '00000000-0000-0000-0000-000000000001';

/** Today's four tiers, in order (spec R5). */
export const TIERS = ['FREE', 'PROFESSIONAL', 'ENTERPRISE', 'UNLIMITED'] as const;
export type Tier = (typeof TIERS)[number];

export interface Client {
  readonly label: string;
  readonly base: string;
  readonly token: string | null;
}

function trimBase(value: string): string {
  return value.trim().replace(/\/+$/, '');
}

function required(name: string): string {
  const value = process.env[name];
  if (value === undefined || value.trim() === '') {
    throw new Error(`${name} is required (see README.md)`);
  }
  return value.trim();
}

function optional(name: string): string | null {
  const value = process.env[name];
  return value === undefined || value.trim() === '' ? null : value.trim();
}

const apiBase = trimBase(required('API_BASE_URL'));

export const admin: Client = { label: 'tenant admin', base: apiBase, token: required('ADMIN_TOKEN') };
export const member: Client = { label: 'member', base: apiBase, token: required('MEMBER_TOKEN') };
export const anonymous: Client = { label: 'anonymous', base: apiBase, token: null };

export const MEMBER_USER_ID = optional('MEMBER_USER_ID');
export const MEMBER_PROFILE_ID = optional('MEMBER_PROFILE_ID');

const platformBase = optional('PLATFORM_BASE_URL');
const platformToken = optional('PLATFORM_TOKEN');
export const platform: Client | null =
  platformBase !== null && platformToken !== null
    ? { label: 'platform admin', base: trimBase(platformBase), token: platformToken }
    : null;

const portalToken = optional('PORTAL_TOKEN');
export const portal: Client | null =
  portalToken !== null ? { label: 'portal user', base: apiBase, token: portalToken } : null;

const tenantBBase = optional('TENANT_B_BASE_URL');
const tenantBToken = optional('TENANT_B_TOKEN');
export const tenantB: Client | null =
  tenantBBase !== null && tenantBToken !== null
    ? { label: 'tenant B admin', base: trimBase(tenantBBase), token: tenantBToken }
    : null;

export interface ApiResult {
  readonly status: number;
  readonly body: Record<string, unknown>;
}

export interface Resource {
  readonly id: string;
  readonly type: string;
  readonly attributes: Record<string, unknown>;
}

export interface ApiError {
  readonly status?: string;
  readonly code?: string;
  readonly title?: string;
  readonly detail?: string;
  readonly source?: { readonly pointer?: string; readonly parameter?: string };
  readonly meta?: Record<string, unknown>;
}

export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

type Method = 'GET' | 'POST' | 'PUT' | 'PATCH' | 'DELETE';

/**
 * One HTTP call. `media` picks the request body type: JSON:API for collection and settings
 * endpoints, plain JSON for today's governor-limits controller (a `@RequestBody Map`).
 */
export async function call(
  request: APIRequestContext,
  client: Client,
  method: Method,
  path: string,
  body?: unknown,
  media: 'jsonapi' | 'json' = 'jsonapi',
): Promise<ApiResult> {
  const type = media === 'jsonapi' ? 'application/vnd.api+json' : 'application/json';
  const headers: Record<string, string> = { Accept: `${type}, application/json` };
  if (client.token !== null) {
    headers.Authorization = `Bearer ${client.token}`;
  }
  if (body !== undefined) {
    headers['Content-Type'] = type;
  }
  const response = await request.fetch(`${client.base}${path}`, {
    method,
    headers,
    data: body === undefined ? undefined : typeof body === 'string' ? body : JSON.stringify(body),
    failOnStatusCode: false,
  });
  const text = await response.text();
  let parsed: unknown = {};
  if (text.trim() !== '') {
    try {
      parsed = JSON.parse(text);
    } catch {
      parsed = { raw: text };
    }
  }
  return { status: response.status(), body: isRecord(parsed) ? parsed : { value: parsed } };
}

export function resourceOf(result: ApiResult): Resource {
  const data = result.body.data;
  if (!isRecord(data) || typeof data.id !== 'string') {
    throw new Error(`expected one resource, got ${result.status}: ${JSON.stringify(result.body)}`);
  }
  return { id: data.id, type: String(data.type), attributes: isRecord(data.attributes) ? data.attributes : {} };
}

export function resourcesOf(result: ApiResult): Resource[] {
  const data = result.body.data;
  if (!Array.isArray(data)) {
    throw new Error(`expected a resource list, got ${result.status}: ${JSON.stringify(result.body)}`);
  }
  return data.filter(isRecord).map((item) => ({
    id: String(item.id),
    type: String(item.type),
    attributes: isRecord(item.attributes) ? item.attributes : {},
  }));
}

export function errorsOf(result: ApiResult): ApiError[] {
  const errors = result.body.errors;
  return Array.isArray(errors) ? (errors.filter(isRecord) as ApiError[]) : [];
}

/** Asserts the status and that some error carries the code; returns that error. */
export function expectError(result: ApiResult, status: number, code: string): ApiError {
  expect(result.status, JSON.stringify(result.body)).toBe(status);
  const match = errorsOf(result).find((error) => error.code === code);
  expect(match, `${code} in ${JSON.stringify(result.body)}`).toBeDefined();
  return match as ApiError;
}

/** Tenant A's id: the one row an admin's tenant list is narrowed to (spec R4). */
export async function ownTenantId(request: APIRequestContext, client: Client): Promise<string> {
  const result = await call(request, client, 'GET', '/api/tenants');
  expect(result.status, JSON.stringify(result.body)).toBe(200);
  const rows = resourcesOf(result);
  expect(rows.length, 'a non-platform caller sees exactly its own tenant').toBe(1);
  return rows[0].id;
}

export function randomUuid(): string {
  return crypto.randomUUID();
}

export async function sleep(ms: number): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, ms));
}

/** Today's tier defaults that the drafts check (spec R11, `TenantTierQuotas.java:62-141`). */
export const TIER_DEFAULTS: Record<Tier, { maxReports: number; maxWorkflows: number; aiEnabled: boolean }> = {
  FREE: { maxReports: 10, maxWorkflows: 5, aiEnabled: false },
  PROFESSIONAL: { maxReports: 200, maxWorkflows: 50, aiEnabled: true },
  ENTERPRISE: { maxReports: 2000, maxWorkflows: 500, aiEnabled: true },
  UNLIMITED: { maxReports: 2147483647, maxWorkflows: 2147483647, aiEnabled: true },
};

// ---------------------------------------------------------------------------------------------
// New-stack settings API (spec §1 "Read and write API contract").
// ---------------------------------------------------------------------------------------------

export type Scope = 'platform' | 'tier' | 'tenant' | 'profile' | 'user';

export interface ChainEntry {
  readonly scope: Scope | 'default';
  readonly scopeId?: string;
  readonly set?: boolean;
  readonly value?: unknown;
}

export interface EffectiveSetting {
  readonly key: string;
  readonly value: unknown;
  readonly source: { readonly scope: Scope | 'default'; readonly scopeId?: string };
  readonly chain?: ChainEntry[];
  readonly definition?: Record<string, unknown>;
}

export function effectiveOf(result: ApiResult): EffectiveSetting {
  const resource = resourceOf(result);
  expect(resource.type).toBe('effective-settings');
  return resource.attributes as unknown as EffectiveSetting;
}

export function valueBody(value: unknown): unknown {
  return { data: { type: 'setting-values', attributes: { value } } };
}

/** Path of one scope's value under `/api/admin/settings/{key}`. */
export function scopePath(key: string, scope: Scope, scopeId?: string): string {
  const base = `/api/admin/settings/${encodeURIComponent(key)}`;
  switch (scope) {
    case 'platform':
      return `${base}/platform`;
    case 'tenant':
      return `${base}/tenant`;
    case 'tier':
      return `${base}/tiers/${encodeURIComponent(scopeId ?? '')}`;
    case 'profile':
      return `${base}/profiles/${encodeURIComponent(scopeId ?? '')}`;
    case 'user':
      return `${base}/users/${encodeURIComponent(scopeId ?? '')}`;
  }
}

/** Writes one scope's value and expects 200. */
export async function putValue(
  request: APIRequestContext,
  client: Client,
  key: string,
  scope: Scope,
  value: unknown,
  scopeId?: string,
): Promise<EffectiveSetting> {
  const result = await call(request, client, 'PUT', scopePath(key, scope, scopeId), valueBody(value));
  expect(result.status, `${client.label} PUT ${scope} ${key}: ${JSON.stringify(result.body)}`).toBe(200);
  return effectiveOf(result);
}

/** Removes one scope's value; 204 whether or not one was stored (spec C13). */
export async function deleteValue(
  request: APIRequestContext,
  client: Client,
  key: string,
  scope: Scope,
  scopeId?: string,
): Promise<void> {
  const result = await call(request, client, 'DELETE', scopePath(key, scope, scopeId));
  expect(result.status, `${client.label} DELETE ${scope} ${key}: ${JSON.stringify(result.body)}`).toBe(204);
}

/** The effective value an admin sees at tenant level, with its chain. */
export async function adminRead(
  request: APIRequestContext,
  client: Client,
  key: string,
  query = '',
): Promise<EffectiveSetting> {
  const result = await call(request, client, 'GET', `/api/admin/settings/${encodeURIComponent(key)}${query}`);
  expect(result.status, JSON.stringify(result.body)).toBe(200);
  return effectiveOf(result);
}

/** The effective value the caller sees through `/api/me/settings/{key}`. */
export async function meRead(request: APIRequestContext, client: Client, key: string): Promise<EffectiveSetting> {
  const result = await call(request, client, 'GET', `/api/me/settings/${encodeURIComponent(key)}`);
  expect(result.status, JSON.stringify(result.body)).toBe(200);
  return effectiveOf(result);
}

/** The core definitions slice 04 seeds (spec §1 "Seeded definitions"): key → default, exposure. */
export const SEEDED: ReadonlyArray<{ key: string; value: unknown; exposure: 'client' | 'admin' | 'platform' }> = [
  { key: 'db.tenant-tx.statement-timeout-ms', value: 30000, exposure: 'admin' },
  { key: 'db.platform-tx.statement-timeout-ms', value: 120000, exposure: 'platform' },
  { key: 'db.idle-in-transaction-timeout-ms', value: 60000, exposure: 'platform' },
  { key: 'db.migrate.lock-timeout-ms', value: 10000, exposure: 'platform' },
  { key: 'db.pool.acquire-timeout-ms', value: 20000, exposure: 'platform' },
  { key: 'service.shutdown.drain-delay-ms', value: 5000, exposure: 'platform' },
  { key: 'service.shutdown.deadline-ms', value: 30000, exposure: 'platform' },
  { key: 'service.health.check-timeout-ms', value: 2000, exposure: 'platform' },
  { key: 'service.startup.backoff-initial-ms', value: 1000, exposure: 'platform' },
  { key: 'service.startup.backoff-max-ms', value: 30000, exposure: 'platform' },
  { key: 'service.log-filter', value: 'info', exposure: 'platform' },
  { key: 'telemetry.traces.sample-ratio', value: 1.0, exposure: 'platform' },
  { key: 'cache.backstop-ttl-seconds', value: 600, exposure: 'platform' },
  { key: 'query.page-size.default', value: 20, exposure: 'client' },
  { key: 'query.page-size.max-http', value: 200, exposure: 'client' },
  { key: 'query.page-size.max-internal', value: 1000, exposure: 'platform' },
  { key: 'settings.value-max-bytes', value: 65536, exposure: 'platform' },
  { key: 'settings.cache.max-tenants', value: 10000, exposure: 'platform' },
  { key: 'settings.cache.max-users', value: 100000, exposure: 'platform' },
];
