import { credentialText, credentialRequest } from '../../support/credential-results';
/**
 * P1.04 — shared environment and helpers for the settings specs in ../tests
 * (spec: kn-dev/specs/p1/04-settings.md). Not a test file.
 *
 * Kelta Next only (spec Q15, §6): settings, governor limits and the tenants admin API are outside
 * the external contract.
 *
 * Status (2026-11-01): slice 04 is built (kn-core v0.6.0), but its HTTP routes are mounted by
 * slice 06 (which resolves the caller), and the callers sign in through slices 09a and 10. Every
 * case skips with "runs when 04 / 06 / 08 / 09a / 10 land" until KN_SLICES lists them; none has
 * run yet. kn-core's `settings::it::api_*` tests cover the same rules in-process meanwhile.
 *
 * Environment (KN_PHASE, KN_SLICES and SETTLE_MS as in support/events.ts):
 *   API_BASE_URL         required once the slices land. Base URL up to, not including, "/api",
 *                        for tenant A. Through the edge that is "<edge>/<tenant A slug>".
 *   ADMIN_TOKEN          required once the slices land. Bearer token of a tenant A user with the System Administrator
 *                        profile (VIEW_SETUP, CUSTOMIZE_APPLICATION, MANAGE_USERS). It must not
 *                        hold the platform-admin grant; the settings suite checks this first.
 *   MEMBER_TOKEN         required. Bearer token of a tenant A user with the Standard User profile
 *                        (none of VIEW_SETUP, CUSTOMIZE_APPLICATION, MANAGE_USERS).
 *   PLATFORM_TOKEN       optional. Bearer token of a principal that holds the platform-admin
 *                        grant (spec Terms). Slice 06 decides what confers it (spec Q23); until
 *                        then nobody holds it (spec Q16), and the cases that need it skip.
 *   PLATFORM_BASE_URL    optional. The base URL the platform admin signs in through
 *                        (default API_BASE_URL).
 *   PORTAL_TOKEN         optional. Bearer token of a tenant A portal user (R13).
 *   TENANT_B_BASE_URL    optional. Same as API_BASE_URL for a second tenant B; the
 *   TENANT_B_TOKEN       cross-tenant cases skip without both. TENANT_B_TOKEN is a tenant B admin.
 *   ALLOW_MUTATION       optional. "1" runs the cases that write a platform or tier value, or a
 *                        governor-limits value. Platform and tier values apply to every tenant
 *                        on the stack. Each case restores what it changed, but other suites
 *                        running at the same time can see the change: use a stack nothing else
 *                        uses.
 *   KN_PHASE             optional. The highest phase the stack under test has built (default 1).
 *                        The governor-limits cases and the `ui.map.*` case need 2.
 *   KN_PROFILE_USER_VALUES
 *                        optional. "1" on a platform with profile and user values (spec p2/23):
 *                        the cases and steps that write them skip without it. Needs
 *                        MEMBER_USER_ID and MEMBER_PROFILE_ID.
 *   MEMBER_USER_ID       the member's user id, with KN_PROFILE_USER_VALUES.
 *   MEMBER_PROFILE_ID    the member's profile id, with KN_PROFILE_USER_VALUES.
 *   SETTLE_MS            optional. How long a read after a write may wait for the value
 *                        (default 2000). The edge can route the read to a replica that did not
 *                        take the write; every replica sees it within 1 s (spec C16).
 */
import { expect, test, type APIRequestContext } from '@playwright/test';

import { KN_PHASE, SETTLE_MS, runsWhen, slicesBuilt } from './events';

export { KN_PHASE, SETTLE_MS };

export const ALLOW_MUTATION = process.env.ALLOW_MUTATION === '1';
export const PROFILE_USER_VALUES = process.env.KN_PROFILE_USER_VALUES === '1';

/**
 * The Phase 1 slices a settings HTTP case needs: 04 (settings), 06 (mounts the routes and
 * resolves the caller, the platform-admin grant), 08 (JSON:API on generic CRUD), 09a (tokens),
 * 10 (the edge).
 */
export const SETTINGS_SLICES = ['04', '06', '08', '09a', '10'] as const;

/** Skips every case of the calling file until the stack has built SETTINGS_SLICES. */
export function gateOnSettingsSlices(): void {
  test.skip(!slicesBuilt(...SETTINGS_SLICES), runsWhen(...SETTINGS_SLICES));
}

/** Skip reasons, so every case that waits on the same thing says it the same way. */
export const WAITS = {
  platformAdmin:
    "needs PLATFORM_TOKEN: a platform admin. The grant is slice 06's (spec Q23); until it lands nobody holds it (spec Q16)",
  profileUser:
    'needs a platform with profile and user values (spec p2/23); set KN_PROFILE_USER_VALUES=1 on one',
  mutation: 'writes a platform or tier value, which every tenant sees; set ALLOW_MUTATION=1 on a throwaway stack',
} as const;

/** The four tiers `migrate` seeds as `tier` rows (spec R5, Q28). */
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

function optional(name: string): string | null {
  const value = process.env[name];
  return value === undefined || value.trim() === '' ? null : value.trim();
}

// Read when a case runs, not at import: the file loads (and skips) on a stack without them.
const apiBase = trimBase(optional('API_BASE_URL') ?? '');

export const admin: Client = { label: 'tenant admin', base: apiBase, token: optional('ADMIN_TOKEN') ?? '' };
export const member: Client = { label: 'member', base: apiBase, token: optional('MEMBER_TOKEN') ?? '' };
export const anonymous: Client = { label: 'anonymous', base: apiBase, token: null };

const platformToken = optional('PLATFORM_TOKEN');
export const platform: Client | null =
  platformToken !== null
    ? { label: 'platform admin', base: trimBase(optional('PLATFORM_BASE_URL') ?? apiBase), token: platformToken }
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

const memberUserId = optional('MEMBER_USER_ID');
const memberProfileId = optional('MEMBER_PROFILE_ID');

/** The member's user and profile ids, when profile and user values are under test (spec Q29). */
export const PROFILE_USER_IDS: { readonly userId: string; readonly profileId: string } | null =
  PROFILE_USER_VALUES && memberUserId !== null && memberProfileId !== null
    ? { userId: memberUserId, profileId: memberProfileId }
    : null;

// ---------------------------------------------------------------------------------------------
// Preconditions inside a case: each skips the case with its reason, or returns what it needs.
// ---------------------------------------------------------------------------------------------

export function needPlatform(): Client {
  if (platform === null) {
    test.skip(true, WAITS.platformAdmin);
    throw new Error('unreachable: test.skip ends the case');
  }
  return platform;
}

export function needTenantB(): Client {
  if (tenantB === null) {
    test.skip(true, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN');
    throw new Error('unreachable: test.skip ends the case');
  }
  return tenantB;
}

export function needPortal(): Client {
  if (portal === null) {
    test.skip(true, 'needs PORTAL_TOKEN');
    throw new Error('unreachable: test.skip ends the case');
  }
  return portal;
}

export function needMutation(): void {
  test.skip(!ALLOW_MUTATION, WAITS.mutation);
}

/** The member's user and profile ids, once profile and user values exist (spec Q29). */
export function needProfileUser(): { readonly userId: string; readonly profileId: string } {
  test.skip(!PROFILE_USER_VALUES, WAITS.profileUser);
  if (PROFILE_USER_IDS === null) {
    throw new Error('KN_PROFILE_USER_VALUES=1 needs MEMBER_USER_ID and MEMBER_PROFILE_ID (see README.md)');
  }
  return PROFILE_USER_IDS;
}

// ---------------------------------------------------------------------------------------------
// HTTP
// ---------------------------------------------------------------------------------------------

export interface ApiResult {
  readonly status: number;
  readonly body: Record<string, unknown>;
}

export interface Resource {
  readonly id: string;
  readonly type: string;
  readonly attributes: Record<string, unknown>;
  readonly relationships?: Record<string, { readonly data?: { readonly id?: string } | null }>;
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
 * One HTTP call. Every request and answer is JSON:API (spec p2/40 D2: `application/json` writes
 * are 415).
 */
export async function call(
  request: APIRequestContext,
  client: Client,
  method: Method,
  path: string,
  body?: unknown,
): Promise<ApiResult> {
  if (client.base === '' || client.token === '') {
    throw new Error(`${client.label}: API_BASE_URL, ADMIN_TOKEN and MEMBER_TOKEN are required (see README.md)`);
  }
  const type = 'application/vnd.api+json';
  const headers: Record<string, string> = { Accept: type };
  if (client.token !== null) {
    headers.Authorization = `Bearer ${client.token}`;
  }
  if (body !== undefined) {
    headers['Content-Type'] = type;
  }
  const response = await credentialRequest(`${client.base}${path}`, () => request.fetch(`${client.base}${path}`, {
    method,
    headers,
    data: body === undefined ? undefined : typeof body === 'string' ? body : JSON.stringify(body),
    failOnStatusCode: false,
  }), method);
  const text = await credentialText(response);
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
    relationships: isRecord(item.relationships) ? (item.relationships as Resource['relationships']) : undefined,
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

/** Tenant A's id: the one row a tenant caller's tenant list is narrowed to (spec R4). */
export async function ownTenantId(request: APIRequestContext, client: Client): Promise<string> {
  const result = await call(request, client, 'GET', '/api/tenants');
  expect(result.status, JSON.stringify(result.body)).toBe(200);
  const rows = resourcesOf(result);
  expect(rows.length, 'a tenant caller sees exactly its own tenant').toBe(1);
  return rows[0].id;
}

export function randomUuid(): string {
  return crypto.randomUUID();
}

export async function sleep(ms: number): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, ms));
}

/**
 * Reads until `accept` holds or SETTLE_MS passes, and returns the last read. The caller asserts
 * on it. Use it for a read that follows a write: the edge may send the read to a replica that
 * did not take the write.
 */
export async function until<T>(read: () => Promise<T>, accept: (value: T) => boolean): Promise<T> {
  const deadline = Date.now() + SETTLE_MS;
  let last = await read();
  while (!accept(last) && Date.now() < deadline) {
    await sleep(50);
    last = await read();
  }
  return last;
}

// ---------------------------------------------------------------------------------------------
// Settings API (spec §1 "Read and write API contract").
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

export function effectivesOf(result: ApiResult): EffectiveSetting[] {
  return resourcesOf(result).map((row) => {
    expect(row.type).toBe('effective-settings');
    return row.attributes as unknown as EffectiveSetting;
  });
}

export function chainEntry(setting: EffectiveSetting, scope: ChainEntry['scope']): ChainEntry | undefined {
  return setting.chain?.find((entry) => entry.scope === scope);
}

export function valueBody(value: unknown): unknown {
  return { data: { type: 'setting-values', attributes: { value } } };
}

/**
 * The stored values (spec p2/40 → Settings): one `setting-values` resource per key and scope,
 * under `/api/admin/setting-values`. A write finds the stored value of its key and scope, then
 * PATCHes it, or POSTs a new one; a delete finds it, then DELETEs it by id.
 */
export const VALUES_PATH = '/api/admin/setting-values';

/** The stored value's attributes (`setting-value.v1`). */
export interface StoredValue {
  readonly key: string;
  readonly scope: Scope;
  readonly tier?: string;
  readonly value: unknown;
}

/**
 * The attributes that name a scope's value: `key`, `scope` and, for `tier`, the tier code. A
 * `profile` value names its profile by the `profileId` relationship (spec p2/23); a `user` value
 * is written through OWN_VALUES_PATH, never here.
 */
function scopeAttributes(key: string, scope: Scope, scopeId?: string): Record<string, unknown> {
  return scope === 'tier' ? { key, scope, tier: scopeId ?? '' } : { key, scope };
}

/** The `profileId` relationship of a `profile` value (spec p2/23), or nothing for other scopes. */
function scopeRelationships(scope: Scope, scopeId?: string): Record<string, unknown> {
  return scope === 'profile'
    ? { relationships: { profileId: { data: { type: 'profiles', id: scopeId ?? '' } } } }
    : {};
}

/**
 * The id of `key`'s stored value at `scope`, as `lookup` lists it, or null when none is stored.
 * A refused list (a member: 403) is null too, so the write that follows shows the refusal.
 */
export async function findValue(
  request: APIRequestContext,
  lookup: Client,
  key: string,
  scope: Scope,
  scopeId?: string,
): Promise<string | null> {
  const query = `?filter%5Bkey%5D=${encodeURIComponent(key)}&filter%5Bscope%5D=${encodeURIComponent(scope)}`;
  const result = await call(request, lookup, 'GET', `${VALUES_PATH}${query}`);
  if (result.status !== 200 || !Array.isArray(result.body.data)) {
    return null;
  }
  const tier = scope === 'tier' ? (scopeId ?? '').trim().toUpperCase() : undefined;
  const match = resourcesOf(result).find(
    (row) =>
      row.attributes.key === key &&
      row.attributes.scope === scope &&
      (tier === undefined || String(row.attributes.tier ?? '').toUpperCase() === tier) &&
      (scope !== 'profile' || row.relationships?.profileId?.data?.id === scopeId),
  );
  return match?.id ?? null;
}

function conflictId(result: ApiResult): string | null {
  if (result.status !== 409) return null;
  for (const error of errorsOf(result)) {
    if (error.code === 'CONFLICT' && isRecord(error.meta) && typeof error.meta.id === 'string') return error.meta.id;
  }
  const meta = result.body.meta;
  return isRecord(meta) && typeof meta.id === 'string' ? meta.id : null;
}

/**
 * Writes one scope's value from `body` (a `valueBody` document, or any body a refusal case
 * sends): PATCH of the stored value when `client` can find one, else POST with the scope's
 * attributes added (a `409` `CONFLICT` falls back to PATCH of its `meta.id`). A body without a
 * `data` object is sent as it is. Returns the last answer, asserting nothing.
 */
export async function writeValue(
  request: APIRequestContext,
  client: Client,
  key: string,
  scope: Scope,
  body: unknown,
  scopeId?: string,
): Promise<ApiResult> {
  const data = isRecord(body) && isRecord(body.data) ? body.data : null;
  const patch = (id: string) => {
    const attributes = data !== null && isRecord(data.attributes) ? { value: data.attributes.value } : undefined;
    const doc = data === null ? body : { data: { ...data, id, ...(attributes === undefined ? {} : { attributes }) } };
    return call(request, client, 'PATCH', `${VALUES_PATH}/${encodeURIComponent(id)}`, doc);
  };
  const id = await findValue(request, client, key, scope, scopeId);
  if (id !== null) {
    return patch(id);
  }
  const attributes = { ...scopeAttributes(key, scope, scopeId), ...(data !== null && isRecord(data.attributes) ? data.attributes : {}) };
  const created = await call(request, client, 'POST', VALUES_PATH, data === null ? body : { data: { ...data, attributes, ...scopeRelationships(scope, scopeId) } });
  const existing = conflictId(created);
  return existing === null ? created : patch(existing);
}

/**
 * Removes one scope's value by id, found as `lookup` lists it (default `client`). Null when none
 * is stored: there is nothing to delete.
 */
export async function removeValue(
  request: APIRequestContext,
  client: Client,
  key: string,
  scope: Scope,
  scopeId?: string,
  lookup: Client = client,
): Promise<ApiResult | null> {
  const id = await findValue(request, lookup, key, scope, scopeId);
  return id === null ? null : call(request, client, 'DELETE', `${VALUES_PATH}/${encodeURIComponent(id)}`);
}

/** Writes one scope's value and expects `201` (created) or `200` (changed) with the stored value. */
export async function putValue(
  request: APIRequestContext,
  client: Client,
  key: string,
  scope: Scope,
  value: unknown,
  scopeId?: string,
): Promise<StoredValue> {
  const result = await writeValue(request, client, key, scope, valueBody(value), scopeId);
  expect([200, 201], `${client.label} write ${scope} ${key}: ${JSON.stringify(result.body)}`).toContain(result.status);
  const resource = resourceOf(result);
  expect(resource.type).toBe('setting-values');
  return resource.attributes as unknown as StoredValue;
}

/** Removes one scope's value, if one is stored; a delete answers 204 (spec C13). */
export async function deleteValue(
  request: APIRequestContext,
  client: Client,
  key: string,
  scope: Scope,
  scopeId?: string,
): Promise<void> {
  const result = await removeValue(request, client, key, scope, scopeId);
  if (result !== null) {
    expect(result.status, `${client.label} DELETE ${scope} ${key}: ${JSON.stringify(result.body)}`).toBe(204);
  }
}

/**
 * The caller's own values (spec p2/23): a `setting-values` resource per key, under
 * `/api/me/setting-values`, with the owner set by the server.
 */
export const OWN_VALUES_PATH = '/api/me/setting-values';

async function findOwnValue(request: APIRequestContext, client: Client, key: string): Promise<string | null> {
  const result = await call(request, client, 'GET', `${OWN_VALUES_PATH}?filter%5Bkey%5D=${encodeURIComponent(key)}`);
  if (result.status !== 200 || !Array.isArray(result.body.data)) return null;
  return resourcesOf(result).find((row) => row.attributes.key === key)?.id ?? null;
}

/**
 * Writes the caller's own value of `key`: PATCH of the stored value when there is one, else POST
 * (a `409` `CONFLICT` falls back to PATCH of its `meta.id`). Returns the last answer, asserting nothing.
 */
export async function writeOwnValue(
  request: APIRequestContext,
  client: Client,
  key: string,
  value: unknown,
): Promise<ApiResult> {
  const patch = (id: string) =>
    call(request, client, 'PATCH', `${OWN_VALUES_PATH}/${encodeURIComponent(id)}`, {
      data: { type: 'setting-values', id, attributes: { value } },
    });
  const id = await findOwnValue(request, client, key);
  if (id !== null) return patch(id);
  const created = await call(request, client, 'POST', OWN_VALUES_PATH, {
    data: { type: 'setting-values', attributes: { key, value } },
  });
  const existing = conflictId(created);
  return existing === null ? created : patch(existing);
}

/** Removes the caller's own value of `key`. Null when none is stored. */
export async function removeOwnValue(
  request: APIRequestContext,
  client: Client,
  key: string,
): Promise<ApiResult | null> {
  const id = await findOwnValue(request, client, key);
  return id === null ? null : call(request, client, 'DELETE', `${OWN_VALUES_PATH}/${encodeURIComponent(id)}`);
}

/** The effective value an admin sees at tenant level, with its chain and definition. */
export async function adminRead(
  request: APIRequestContext,
  client: Client,
  key: string,
  query = '',
): Promise<EffectiveSetting> {
  const result = await call(request, client, 'GET', `/api/admin/settings/${encodeURIComponent(key)}${query}`);
  expect(result.status, `${client.label} GET ${key}: ${JSON.stringify(result.body)}`).toBe(200);
  return effectiveOf(result);
}

/** The effective value the caller sees through `/api/me/settings/{key}`. */
export async function meRead(request: APIRequestContext, client: Client, key: string): Promise<EffectiveSetting> {
  const result = await call(request, client, 'GET', `/api/me/settings/${encodeURIComponent(key)}`);
  expect(result.status, `${client.label} GET me ${key}: ${JSON.stringify(result.body)}`).toBe(200);
  return effectiveOf(result);
}

/**
 * A scope's stored value, read from the chain, so a case that overwrites it can put it back.
 * Restore with `restoreValue`.
 */
export interface Saved {
  readonly key: string;
  readonly scope: Scope;
  readonly scopeId?: string;
  readonly set: boolean;
  readonly value?: unknown;
}

export async function saveValue(
  request: APIRequestContext,
  client: Client,
  key: string,
  scope: Scope,
  scopeId?: string,
): Promise<Saved> {
  const entry = chainEntry(await adminRead(request, client, key), scope);
  return { key, scope, scopeId, set: entry?.set === true, value: entry?.value };
}

export async function restoreValue(request: APIRequestContext, client: Client, saved: Saved): Promise<void> {
  if (saved.set) {
    await putValue(request, client, saved.key, saved.scope, saved.value, saved.scopeId);
  } else {
    await deleteValue(request, client, saved.key, saved.scope, saved.scopeId);
  }
}

/**
 * The caller split the suite relies on: the tenant admin does not hold the platform-admin grant,
 * and PLATFORM_TOKEN, when set, does. A platform-exposure setting answers 404 to anyone but a
 * platform admin (spec error table).
 */
export async function checkCallers(request: APIRequestContext): Promise<void> {
  const probe = '/api/admin/settings/settings.value-max-bytes';
  const asAdmin = await call(request, admin, 'GET', probe);
  if (asAdmin.status !== 404) {
    throw new Error(`ADMIN_TOKEN must not be a platform admin: ${probe} answered ${asAdmin.status}, want 404`);
  }
  if (platform !== null) {
    const asPlatform = await call(request, platform, 'GET', probe);
    if (asPlatform.status !== 200) {
      throw new Error(`PLATFORM_TOKEN must be a platform admin: ${probe} answered ${asPlatform.status}, want 200`);
    }
  }
}

// ---------------------------------------------------------------------------------------------
// Seeded definitions (spec §1 "Seeded definitions").
// ---------------------------------------------------------------------------------------------

export type Exposure = 'client' | 'admin' | 'platform';

export interface SeededSetting {
  readonly key: string;
  readonly value: unknown;
  readonly scopes: readonly Scope[];
  readonly exposure: Exposure;
  readonly protected?: boolean;
}

const P: readonly Scope[] = ['platform'];
const PT: readonly Scope[] = ['platform', 'tier'];
const PN: readonly Scope[] = ['platform', 'tenant'];
const PTN: readonly Scope[] = ['platform', 'tier', 'tenant'];

/**
 * `query.page-size.default` has scopes P T N in Phase 1, and P T N R U once profile and user
 * values land (spec Q29).
 */
export const PAGE_SIZE_SCOPES: readonly Scope[] = PROFILE_USER_VALUES ? [...PTN, 'profile', 'user'] : PTN;

/**
 * Every core definition slice 04 seeds: key, default, allowed scopes, exposure. Keys that later
 * slices seed (`edge.*`, `history.retention.*`, `events.consumer.*`, `ui.map.*`, `quota.*`) are
 * tested with them; `ui.map.*` has its own case here.
 */
export const SEEDED: readonly SeededSetting[] = [
  { key: 'db.tenant-tx.statement-timeout-ms', value: 30000, scopes: PTN, exposure: 'admin', protected: true },
  { key: 'db.platform-tx.statement-timeout-ms', value: 120000, scopes: P, exposure: 'platform' },
  { key: 'db.idle-in-transaction-timeout-ms', value: 60000, scopes: P, exposure: 'platform' },
  { key: 'db.migrate.lock-timeout-ms', value: 10000, scopes: P, exposure: 'platform' },
  { key: 'db.pool.acquire-timeout-ms', value: 20000, scopes: P, exposure: 'platform' },
  { key: 'service.shutdown.drain-delay-ms', value: 5000, scopes: P, exposure: 'platform' },
  { key: 'service.shutdown.deadline-ms', value: 30000, scopes: P, exposure: 'platform' },
  { key: 'service.health.check-timeout-ms', value: 2000, scopes: P, exposure: 'platform' },
  { key: 'service.startup.backoff-initial-ms', value: 1000, scopes: P, exposure: 'platform' },
  { key: 'service.startup.backoff-max-ms', value: 30000, scopes: P, exposure: 'platform' },
  { key: 'service.log-filter', value: 'info', scopes: P, exposure: 'platform' },
  { key: 'telemetry.traces.sample-ratio', value: 1.0, scopes: P, exposure: 'platform' },
  { key: 'cache.backstop-ttl-seconds', value: 600, scopes: P, exposure: 'platform' },
  { key: 'query.page-size.default', value: 20, scopes: PAGE_SIZE_SCOPES, exposure: 'client' },
  { key: 'query.page-size.max-http', value: 200, scopes: PT, exposure: 'client' },
  { key: 'query.page-size.max-internal', value: 1000, scopes: P, exposure: 'platform' },
  { key: 'settings.value-max-bytes', value: 65536, scopes: P, exposure: 'platform' },
  { key: 'settings.cache.max-tenants', value: 10000, scopes: P, exposure: 'platform' },
  ...(PROFILE_USER_VALUES
    ? [{ key: 'settings.cache.max-users', value: 100000, scopes: P, exposure: 'platform' as const }]
    : []),
  { key: 'tenancy.default-tier', value: 'PROFESSIONAL', scopes: P, exposure: 'platform' },
  { key: 'users.locale.default', value: 'en_US', scopes: PN, exposure: 'admin' },
  { key: 'users.timezone.default', value: 'UTC', scopes: PN, exposure: 'admin' },
  { key: 'metadata.validation.regex-backtrack-limit', value: 1000000, scopes: P, exposure: 'platform' },
  { key: 'events.max-payload-bytes', value: 0, scopes: P, exposure: 'platform' },
  { key: 'events.outbox.relay.tasks', value: 4, scopes: P, exposure: 'platform' },
  { key: 'events.outbox.relay.batch-size', value: 500, scopes: P, exposure: 'platform' },
  { key: 'events.outbox.relay.poll-ms', value: 100, scopes: P, exposure: 'platform' },
  { key: 'events.outbox.relay.ack-timeout-ms', value: 5000, scopes: P, exposure: 'platform' },
  { key: 'events.outbox.relay.idle-in-transaction-timeout-ms', value: 15000, scopes: P, exposure: 'platform' },
  { key: 'events.broadcast.idle-heartbeat-ms', value: 5000, scopes: P, exposure: 'platform' },
  { key: 'events.subscribe.retry-ms', value: 5000, scopes: P, exposure: 'platform' },
  { key: 'events.stale-filter.max-records', value: 100000, scopes: P, exposure: 'platform' },
  { key: 'events.stream.kelta-records.max-age-ms', value: 86400000, scopes: P, exposure: 'platform' },
  { key: 'events.stream.kelta-records.duplicate-window-ms', value: 120000, scopes: P, exposure: 'platform' },
  { key: 'events.stream.kn-config.max-age-ms', value: 86400000, scopes: P, exposure: 'platform' },
  { key: 'events.stream.kn-config.duplicate-window-ms', value: 120000, scopes: P, exposure: 'platform' },
  { key: 'events.stream.kn-inval.max-age-ms', value: 300000, scopes: P, exposure: 'platform' },
  { key: 'events.stream.kn-inval.duplicate-window-ms', value: 120000, scopes: P, exposure: 'platform' },
];
