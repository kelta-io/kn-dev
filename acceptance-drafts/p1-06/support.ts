/**
 * P1.06 — shared environment and helpers for the drafts in this folder
 * (spec: kn-dev/specs/p1/06-tenants-users-me.md, reviewed 2026-11-01). Not a test file.
 *
 * Status: not yet run.
 *
 * `api/me.spec.ts` is `@contract`: it runs on today's Kelta first, then on Kelta Next. Every
 * other draft here is a Kelta Next suite (spec §6) and runs on Kelta Next only.
 *
 * Environment:
 *   API_BASE_URL       required. Base URL up to, not including, "/api", for tenant A: through
 *                      the edge "<edge>/<tenant A slug>".
 *   API_TOKEN          required. Bearer token of a tenant A user on the System Administrator
 *                      profile. It must not hold the platform-admin grant (on today's Kelta: an
 *                      admin of a provisioned tenant, not the default tenant's admin).
 *   MEMBER_TOKEN       optional. Bearer token of a tenant A user on the Standard User profile.
 *                      The member cases skip without it.
 *   NO_API_ACCESS_TOKEN optional. Bearer token of a tenant A user on a profile without
 *                      API_ACCESS (today's Minimum Access profile; kn-acceptance's claimMember
 *                      makes one). The R26 403 case skips without it (review 2026-11-01).
 *   PLATFORM_TOKEN     optional. Bearer token of a platform admin. On today's Kelta that is the
 *                      default tenant's admin (its profile grants MANAGE_TENANTS); on Kelta Next
 *                      a user with a `platform_admin` row (spec C10). The platform cases skip
 *                      without it.
 *   PLATFORM_BASE_URL  optional. The base URL the platform admin signs in through (default
 *                      API_BASE_URL).
 *   EDGE_URL           optional. The edge's base URL without a slug (default: API_BASE_URL
 *                      without its last path segment). The cases that reach a newly created
 *                      tenant use it.
 *   TENANT_B_BASE_URL  optional. Same as API_BASE_URL for a second tenant B; the cross-tenant
 *   TENANT_B_TOKEN     cases skip without both. TENANT_B_TOKEN is a tenant B admin.
 *   ALLOW_MUTATION     optional. "1" runs the cases that create tenants or change a platform
 *                      setting. Kelta Next has no tenant delete (spec 02 Q11): each created
 *                      tenant is decommissioned at the end and its row stays. Use a stack nothing
 *                      else depends on.
 *   KN_PHASE           optional. The highest phase the stack under test has built (default 1).
 *   KN_SLICES          optional. Comma-separated Phase 1 slices the stack has built, e.g.
 *                      "01,02,03,04,05,06". A case that needs a slice not listed skips with
 *                      "runs when … lands" (spec §6). Unset, or KN_PHASE 2 or later, means every
 *                      Phase 1 slice: the gate run, where nothing skips for this reason.
 *   SETTLE_MS          optional. How long a change may take to reach every replica and the edge
 *                      (default 2000; spec C11).
 */
import { expect, test, type APIRequestContext } from '@playwright/test';

function optional(name: string): string | null {
  const value = process.env[name];
  return value === undefined || value.trim() === '' ? null : value.trim();
}

function trimBase(value: string): string {
  return value.replace(/\/+$/, '');
}

export const KN_PHASE = Number(optional('KN_PHASE') ?? '1');
export const SETTLE_MS = Number(optional('SETTLE_MS') ?? '2000');
export const ALLOW_MUTATION = optional('ALLOW_MUTATION') === '1';

// ---------------------------------------------------------------------------------------------
// What the stack has built (same rules as the P1.05 drafts)
// ---------------------------------------------------------------------------------------------

/** True when the stack under test has built `phase` (KN_PHASE). */
export function builtBy(phase: number): boolean {
  return KN_PHASE >= phase;
}

/** "6" and "06" name the same slice; "9a" is "09a". */
function sliceId(value: string): string {
  const id = value.trim().toLowerCase();
  return /^\d[a-z]?$/.test(id) ? `0${id}` : id;
}

const KN_SLICES = optional('KN_SLICES');
const builtSlices: ReadonlySet<string> | null =
  KN_SLICES === null ? null : new Set(KN_SLICES.split(',').map(sliceId).filter((id) => id !== ''));

/** True when the stack has built every named Phase 1 slice. Unset KN_SLICES or KN_PHASE ≥ 2: all. */
export function slicesBuilt(...slices: string[]): boolean {
  if (builtBy(2) || builtSlices === null) {
    return true;
  }
  return slices.every((slice) => builtSlices.has(sliceId(slice)));
}

/** The skip reason of a case the spec marks "runs when … lands" (spec §6). */
export function runsWhen(...slices: string[]): string {
  const verb = slices.length === 1 ? 'lands' : 'land';
  return `runs when ${slices.join(' / ')} ${verb} (KN_SLICES=${KN_SLICES ?? ''})`;
}

/** Skip reasons, so every case that waits on the same thing says it the same way. */
export const WAITS = {
  member: 'needs MEMBER_TOKEN: a tenant A user on the Standard User profile',
  noApiAccess: 'needs NO_API_ACCESS_TOKEN: a tenant A user on a profile without API_ACCESS (Minimum Access)',
  platform: 'needs PLATFORM_TOKEN: a platform admin (spec C10)',
  tenantB: 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN',
  mutation: 'creates tenants or changes a platform setting; set ALLOW_MUTATION=1 on a throwaway stack',
  claimLink:
    "needs slice 09a's claim link (spec P2) to sign a new user in; claimUser() is written when 09a's spec names its API",
} as const;

// ---------------------------------------------------------------------------------------------
// Clients
// ---------------------------------------------------------------------------------------------

export interface Client {
  readonly label: string;
  readonly base: string;
  /** Null for the anonymous client. */
  readonly token: string | null;
}

const apiBase = trimBase(optional('API_BASE_URL') ?? '');

export const admin: Client = { label: 'tenant A admin', base: apiBase, token: optional('API_TOKEN') ?? '' };
export const anonymous: Client = { label: 'anonymous', base: apiBase, token: null };

const memberToken = optional('MEMBER_TOKEN');
export const member: Client | null =
  memberToken === null ? null : { label: 'tenant A member', base: apiBase, token: memberToken };

const noApiAccessToken = optional('NO_API_ACCESS_TOKEN');
export const noApiAccess: Client | null =
  noApiAccessToken === null ? null : { label: 'tenant A user without API_ACCESS', base: apiBase, token: noApiAccessToken };

const platformToken = optional('PLATFORM_TOKEN');
export const platform: Client | null =
  platformToken === null
    ? null
    : { label: 'platform admin', base: trimBase(optional('PLATFORM_BASE_URL') ?? apiBase), token: platformToken };

const tenantBBase = optional('TENANT_B_BASE_URL');
const tenantBToken = optional('TENANT_B_TOKEN');
export const tenantB: Client | null =
  tenantBBase !== null && tenantBToken !== null
    ? { label: 'tenant B admin', base: trimBase(tenantBBase), token: tenantBToken }
    : null;

/** The edge without a slug: EDGE_URL, or API_BASE_URL without its last path segment. */
export const edgeUrl: string = trimBase(optional('EDGE_URL') ?? apiBase.replace(/\/[^/]+$/, ''));

/** An anonymous client for the tenant at `slug`, through the edge. */
export function anonymousAt(slug: string): Client {
  return { label: `anonymous at ${slug}`, base: `${edgeUrl}/${slug}`, token: null };
}

/** An anonymous client at the edge's root, without a slug (spec: the edge never routes /internal). */
export const edgeRoot: Client = { label: 'anonymous at the edge root', base: edgeUrl, token: null };

export function need<T>(client: T | null, reason: string): T {
  test.skip(client === null, reason);
  return client as T;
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
}

export interface ApiError {
  readonly status?: string;
  readonly code?: string;
  readonly title?: string;
  readonly detail?: string;
  readonly source?: { readonly pointer?: string };
  readonly meta?: Record<string, unknown>;
}

export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

/**
 * One call. A JSON:API body is sent as `application/vnd.api+json`; a string body is sent as is
 * (malformed-body cases). `/api/me/**` answers plain JSON, which is parsed the same way.
 * `extraHeaders` are sent as given (the forged-identity cases, spec C22); they never replace
 * Authorization.
 */
export async function call(
  request: APIRequestContext,
  client: Client,
  method: 'GET' | 'POST' | 'PATCH' | 'DELETE',
  path: string,
  body?: unknown,
  extraHeaders: Record<string, string> = {},
): Promise<ApiResult> {
  if (client.base === '') {
    throw new Error('API_BASE_URL is required (see README.md)');
  }
  const headers: Record<string, string> = {
    ...extraHeaders,
    Accept: 'application/vnd.api+json, application/json',
  };
  if (client.token !== null) {
    headers.Authorization = `Bearer ${client.token}`;
  }
  if (body !== undefined) {
    headers['Content-Type'] = 'application/vnd.api+json';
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

/** Expects `status` and, when given, one error with `code` (and `field` as its pointer). */
export function expectError(result: ApiResult, status: number, code?: string, field?: string): void {
  expect(result.status, JSON.stringify(result.body)).toBe(status);
  if (code === undefined) {
    return;
  }
  const match = errorsOf(result).find(
    (error) => error.code === code && (field === undefined || error.source?.pointer === `/data/attributes/${field}`),
  );
  expect(match, `${code}${field === undefined ? '' : ` at ${field}`} in ${JSON.stringify(result.body)}`).toBeDefined();
}

export const UUID_PATTERN = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;

/** A short random token: lower-case letters and digits. */
export function token(): string {
  return `${Date.now().toString(36)}${Math.random().toString(36).slice(2, 6)}`;
}

/** A slug no other run uses: `acc-p106-<token>` (within the 63-character limit). */
export function uniqueSlug(): string {
  return `acc-p106-${token()}`;
}

/** An email no other run uses, at the reserved `example.com` domain (RFC 2606). */
export function uniqueEmail(prefix = 'acc-p106'): string {
  return `${prefix}-${token()}@example.com`;
}

async function sleep(ms: number): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, ms));
}

/** Calls `check` every 200 ms until it returns true or SETTLE_MS passes. */
export async function eventually(what: string, check: () => Promise<boolean>): Promise<void> {
  const deadline = Date.now() + SETTLE_MS;
  while (!(await check())) {
    if (Date.now() > deadline) {
      throw new Error(`${what}: not within ${SETTLE_MS} ms`);
    }
    await sleep(200);
  }
}

// ---------------------------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------------------------

/** `/api/me/identity` of a client. */
export async function identityOf(
  request: APIRequestContext,
  client: Client,
): Promise<{ userId: string; email: string; profileId: string | null }> {
  const result = await call(request, client, 'GET', '/api/me/identity');
  expect(result.status, `${client.label}: ${JSON.stringify(result.body)}`).toBe(200);
  return result.body as { userId: string; email: string; profileId: string | null };
}

/** `/api/me/permissions` systemPermissions of a client. */
export async function systemPermissionsOf(request: APIRequestContext, client: Client): Promise<Record<string, unknown>> {
  const result = await call(request, client, 'GET', '/api/me/permissions');
  expect(result.status, `${client.label}: ${JSON.stringify(result.body)}`).toBe(200);
  const system = result.body.systemPermissions;
  expect(isRecord(system), JSON.stringify(result.body)).toBe(true);
  return system as Record<string, unknown>;
}

/** The id of the tenant's profile named `name` (profiles are readable in Phase 1). */
export async function profileId(request: APIRequestContext, client: Client, name: string): Promise<string> {
  const result = await call(request, client, 'GET', `/api/profiles?filter[name][eq]=${encodeURIComponent(name)}`);
  expect(result.status, JSON.stringify(result.body)).toBe(200);
  const rows = resourcesOf(result);
  expect(rows.length, `one profile named ${name}`).toBe(1);
  return rows[0].id;
}

/** Tenant id of a tenant admin: the one row its tenant list is narrowed to (spec R7). */
export async function ownTenantId(request: APIRequestContext, client: Client): Promise<string> {
  const result = await call(request, client, 'GET', '/api/tenants');
  expect(result.status, JSON.stringify(result.body)).toBe(200);
  const rows = resourcesOf(result);
  expect(rows.length, `${client.label} sees exactly its own tenant`).toBe(1);
  return rows[0].id;
}

/** Creates a tenant A user through the users API as the admin; returns its id. */
export async function createUser(
  request: APIRequestContext,
  attributes: Record<string, unknown>,
): Promise<string> {
  const result = await call(request, admin, 'POST', '/api/users', { data: { type: 'users', attributes } });
  expect(result.status, JSON.stringify(result.body)).toBe(201);
  return resourceOf(result).id;
}

/** Deactivates a user made by a case (Kelta Next has no user delete, spec C12). */
export async function deactivateUser(request: APIRequestContext, id: string): Promise<void> {
  await call(request, admin, 'PATCH', `/api/users/${id}`, {
    data: { type: 'users', id, attributes: { status: 'INACTIVE' } },
  });
}

export interface CreatedTenant {
  readonly id: string;
  readonly slug: string;
  readonly adminUserId: string;
}

/** Creates a tenant through the platform tenant API (spec Tenant lifecycle contract). */
export async function createTenant(
  request: APIRequestContext,
  client: Client,
  attributes: Record<string, unknown> = {},
): Promise<CreatedTenant> {
  const slug = uniqueSlug();
  const result = await call(request, client, 'POST', '/api/admin/tenants', {
    data: { type: 'tenants', attributes: { slug, name: `Acceptance ${slug}`, adminEmail: uniqueEmail(), ...attributes } },
  });
  expect(result.status, JSON.stringify(result.body)).toBe(201);
  const created = resourceOf(result);
  const meta = isRecord(result.body.meta) ? result.body.meta : {};
  expect(typeof meta.adminUserId, JSON.stringify(result.body)).toBe('string');
  return { id: created.id, slug: String(created.attributes.slug), adminUserId: String(meta.adminUserId) };
}

/** Sets a tenant's status through the platform tenant API. */
export async function setTenantStatus(
  request: APIRequestContext,
  client: Client,
  id: string,
  status: string,
): Promise<ApiResult> {
  return call(request, client, 'PATCH', `/api/admin/tenants/${id}`, { data: { type: 'tenants', id, attributes: { status } } });
}

/** Asks for the platform-admin grant of a user (spec platform tenant API); the caller checks the answer. */
export async function grantPlatformAdmin(
  request: APIRequestContext,
  client: Client,
  granteeTenantId: string,
  granteeUserId: string,
): Promise<ApiResult> {
  return call(request, client, 'POST', '/api/admin/platform-admins', {
    data: { type: 'platform-admins', attributes: { granteeTenantId, granteeUserId } },
  });
}

/** Revokes a grant (spec C26: the row is kept with revoked_at). */
export async function revokePlatformAdmin(request: APIRequestContext, client: Client, grantId: string): Promise<ApiResult> {
  return call(request, client, 'DELETE', `/api/admin/platform-admins/${grantId}`);
}

/** Expects one error whose detail is `detail` (the fixed details of the spec's Users contract). */
export function expectDetail(result: ApiResult, detail: string): void {
  const match = errorsOf(result).find((error) => error.detail === detail);
  expect(match, `detail "${detail}" in ${JSON.stringify(result.body)}`).toBeDefined();
}
