import { credentialText, generatedPassword, registerGeneratedSecret, credentialRequest } from '../../support/credential-results';
/**
 * P1.06 — shared environment and helpers for the tenancy specs in ../tests (spec:
 * kn-dev/specs/p1/06-tenants-users-me.md). Not a test file.
 *
 * Kelta Next only. `/api/me`'s former `@contract` cases are
 * ../tests/me.spec.ts › /api/me identity and permissions.
 *
 * Status (2026-11-01): none has run. Every case needs slices 06 (tenants, users, /api/me), 08
 * (the generic record API), 09a (callers sign in) and 10 (the edge), and skips with "runs when 06
 * / 08 / 09a / 10 land" until KN_SLICES lists them (gateOnTenancySlices).
 *
 * Environment:
 *   API_BASE_URL       required. Base URL up to, not including, "/api", for tenant A: through
 *                      the edge "<edge>/<tenant A slug>".
 *   API_TOKEN          required. Bearer token of a tenant A user on the System Administrator
 *                      profile. It must not hold the platform-admin grant.
 *   MEMBER_TOKEN       optional. Bearer token of a tenant A user on the Standard User profile.
 *                      The member cases skip without it.
 *   NO_API_ACCESS_TOKEN optional. Bearer token of a tenant A user on a profile without
 *                      API_ACCESS (Minimum Access). The R26 403 case skips without it.
 *   PLATFORM_TOKEN     optional. Bearer token of a platform admin: a user with a `platform_admin`
 *                      row (spec C10), such as 09a's bootstrap admin. The platform cases skip
 *                      without it.
 *   PLATFORM_BASE_URL  optional. The base URL the platform admin signs in through (default
 *                      API_BASE_URL).
 *   EDGE_URL           optional. The edge's base URL without a slug (default: API_BASE_URL
 *                      without its last path segment). The cases that reach a newly created
 *                      tenant use it.
 *   OIDC_ISSUER_BASE   optional. The stack's KELTA_AUTH_ISSUER_URI, as this runner reaches it.
 *                      The case that claims a new tenant's first admin (slice 09a's claim link,
 *                      under the tenant issuer) and the reserved-slug case (the first segment of
 *                      its path is an edge segment) skip without it.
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
import { createHash } from 'node:crypto';
import { readFileSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { expect, test, type APIRequestContext, type PlaywrightWorkerArgs } from '@playwright/test';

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

/**
 * The Phase 1 slices every tenancy case needs: 06 (the routes), 08 (JSON:API on generic CRUD:
 * users, profiles, tenants), 09a (the callers' tokens) and 10 (the edge in front of core).
 */
export const TENANCY_SLICES = ['06', '08', '09a', '10'] as const;

/** Skips every case of the calling file until the stack has built TENANCY_SLICES. */
export function gateOnTenancySlices(): void {
  test.skip(!slicesBuilt(...TENANCY_SLICES), runsWhen(...TENANCY_SLICES));
}

/** Skip reasons, so every case that waits on the same thing says it the same way. */
export const WAITS = {
  member: 'needs MEMBER_TOKEN: a tenant A user on the Standard User profile',
  noApiAccess: 'needs NO_API_ACCESS_TOKEN: a tenant A user on a profile without API_ACCESS (Minimum Access)',
  platform: 'needs PLATFORM_TOKEN: a platform admin (spec C10)',
  tenantB: 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN',
  mutation: 'creates tenants or changes a platform setting; set ALLOW_MUTATION=1 on a throwaway stack',
  claimLink:
    "needs OIDC_ISSUER_BASE: the stack's KELTA_AUTH_ISSUER_URI, under which slice 09a's claim link is minted and opened (spec P2)",
  issuerBase:
    "needs OIDC_ISSUER_BASE: the stack's KELTA_AUTH_ISSUER_URI, whose first path segment the edge reserves (spec p1/10)",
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
// The token is read at each use, not once: see `useMemberToken`.
export const member: Client | null =
  memberToken === null
    ? null
    : {
        label: 'tenant A member',
        base: apiBase,
        get token(): string | null {
          return handedMemberToken(memberToken) ?? memberToken;
        },
      };

/** Where a replacement for this run's member token is kept: keyed by the token it replaces. */
function memberTokenFile(original: string): string {
  return join(tmpdir(), `kn-acceptance-member-${createHash('sha256').update(original).digest('hex').slice(0, 16)}`);
}

function handedMemberToken(original: string): string | null {
  try {
    const handed = readFileSync(memberTokenFile(original), 'utf8').trim();
    return handed === '' ? null : handed;
  } catch {
    return null;
  }
}

/**
 * Replaces the member's bearer token for the rest of the run. Deactivating the member (spec R17)
 * revokes every token minted before, and reactivation restores none: a case that does it hands the
 * member a new one, so the cases that run after it, in whatever file, still have a member to call
 * as. Playwright starts a new worker process when a case fails and loads each file in its own
 * module instance, so the token is kept in a file (mode 0600, named by the token it replaces)
 * that `member` reads at each use.
 */
export function useMemberToken(replacement: string): void {
  if (member === null || memberToken === null) throw new Error('no tenant A member to give a token to');
  registerGeneratedSecret(replacement);
  writeFileSync(memberTokenFile(memberToken), replacement, { mode: 0o600 });
}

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
  readonly headers: Record<string, string>;
  readonly body: Record<string, unknown>;
}

export interface Resource {
  readonly id: string;
  readonly type: string;
  readonly attributes: Record<string, unknown>;
  readonly relationships: Record<string, unknown>;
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
 * (malformed-body cases). Every API answer is `application/vnd.api+json` (spec p2/40 rule 1).
 * `extraHeaders` are sent as given (the forged-identity cases, spec C22); they never replace
 * Authorization.
 */
export async function call(
  request: APIRequestContext,
  client: Client,
  method: 'GET' | 'POST' | 'PUT' | 'PATCH' | 'DELETE',
  path: string,
  body?: unknown,
  extraHeaders: Record<string, string> = {},
  timeout?: number,
): Promise<ApiResult> {
  if (client.base === '') {
    throw new Error('API_BASE_URL is required (see ../README.md)');
  }
  const headers: Record<string, string> = {
    ...extraHeaders,
    Accept: 'application/vnd.api+json',
  };
  if (client.token !== null) {
    headers.Authorization = `Bearer ${client.token}`;
  }
  if (body !== undefined) {
    headers['Content-Type'] = 'application/vnd.api+json';
  }
  const response = await credentialRequest(`${client.base}${path}`, () => request.fetch(`${client.base}${path}`, {
    method,
    headers,
    data: body === undefined ? undefined : typeof body === 'string' ? body : JSON.stringify(body),
    failOnStatusCode: false,
    timeout,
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
  return {
    status: response.status(),
    headers: response.headers(),
    body: isRecord(parsed) ? parsed : { value: parsed },
  };
}

/** One JSON:API resource object as a Resource. */
export function toResource(item: Record<string, unknown>): Resource {
  return {
    id: String(item.id),
    type: String(item.type),
    attributes: isRecord(item.attributes) ? item.attributes : {},
    relationships: isRecord(item.relationships) ? item.relationships : {},
  };
}

export function resourceOf(result: ApiResult): Resource {
  const data = result.body.data;
  if (!isRecord(data) || typeof data.id !== 'string') {
    throw new Error(`expected one resource, got ${result.status}: ${JSON.stringify(result.body)}`);
  }
  return toResource(data);
}

export function resourcesOf(result: ApiResult): Resource[] {
  const data = result.body.data;
  if (!Array.isArray(data)) {
    throw new Error(`expected a resource list, got ${result.status}: ${JSON.stringify(result.body)}`);
  }
  return data.filter(isRecord).map(toResource);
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

/** The caller as `GET /api/me`'s `principals` resource (spec p2/40 → `/api/me`). */
export interface Principal {
  readonly userId: string;
  readonly email: string;
  readonly profileId: string | null;
  readonly tenantId: string | null;
  readonly attributes: Record<string, unknown>;
}

/** The id of the to-one relationship `name` of a resource, or null (no linkage, or `data: null`). */
export function relatedId(resource: Resource, name: string): string | null {
  const relationship = resource.relationships[name];
  if (!isRecord(relationship) || !isRecord(relationship.data)) return null;
  return typeof relationship.data.id === 'string' ? relationship.data.id : null;
}

/** `GET /api/me` of a client: the `principals` resource. */
export async function identityOf(request: APIRequestContext, client: Client): Promise<Principal> {
  const result = await call(request, client, 'GET', '/api/me');
  expect(result.status, `${client.label}: ${JSON.stringify(result.body)}`).toBe(200);
  const me = resourceOf(result);
  expect(me.type, JSON.stringify(result.body)).toBe('principals');
  return {
    userId: me.id,
    email: String(me.attributes.email),
    profileId: relatedId(me, 'profile'),
    tenantId: relatedId(me, 'tenant'),
    attributes: me.attributes,
  };
}

/** `/api/me/permissions` systemPermissions of a client (the `principal-permissions` resource). */
export async function systemPermissionsOf(request: APIRequestContext, client: Client): Promise<Record<string, unknown>> {
  const result = await call(request, client, 'GET', '/api/me/permissions');
  expect(result.status, `${client.label}: ${JSON.stringify(result.body)}`).toBe(200);
  const system = resourceOf(result).attributes.systemPermissions;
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

/**
 * Creates a tenant A user through the users API as the admin; returns its id. A `profileId` given
 * with the attributes is sent as the `profileId` relationship (spec p2/40 D6: references are
 * relationships only).
 */
export async function createUser(
  request: APIRequestContext,
  attributes: Record<string, unknown>,
): Promise<string> {
  const { profileId: profile, ...rest } = attributes;
  const data: Record<string, unknown> = { type: 'users', attributes: rest };
  if (profile !== undefined) {
    data.relationships = { profileId: { data: profile === null ? null : { type: 'profiles', id: String(profile) } } };
  }
  const result = await call(request, admin, 'POST', '/api/users', { data });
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

// ---------------------------------------------------------------------------------------------
// Slice 09a's claim link (kn-dev spec p1/09a, "Claim links"); acceptance/identity/ tests it in full
// ---------------------------------------------------------------------------------------------

const issuerBaseValue = optional('OIDC_ISSUER_BASE');
const issuerBase: string | null = issuerBaseValue === null ? null : trimBase(issuerBaseValue);

/** The issuer base this runner reaches, or a skip with WAITS.claimLink. */
export function needIssuerBase(): string {
  return need(issuerBase, WAITS.claimLink);
}

/**
 * The top-level segment the issuer base takes on the edge (spec p1/10 → Reserved top-level
 * segments): the first segment of OIDC_ISSUER_BASE's path (`auth` on kn-dev's all-in-one stack,
 * `http://localhost:8080/auth`), or null for an issuer on its own host with no path (the split
 * stack, `http://auth.app.localhost:8080`). Skips with WAITS.issuerBase without OIDC_ISSUER_BASE.
 */
export function issuerPathSegment(): string | null {
  const base = need(issuerBase, WAITS.issuerBase);
  return new URL(base).pathname.split('/').find((s) => s !== '') ?? null;
}

/** The last path segment of a base URL: the tenant slug of "<edge>/<slug>". */
function slugOf(base: string): string {
  return new URL(base).pathname.split('/').filter((s) => s !== '').at(-1) ?? '';
}

/** A URL under a tenant issuer, fetched on OIDC_ISSUER_BASE's origin (the link names the public one). */
function reachIssuer(url: string): string {
  const target = new URL(url);
  return `${new URL(needIssuerBase()).origin}${target.pathname}${target.search}`;
}

/**
 * `POST <issuer>/claim-links` through the minter's own tenant issuer with its bearer token; a
 * platform admin names another tenant with `tenantId`. The answer holds the link: never print
 * a successful one.
 */
export async function mintClaimLink(
  request: APIRequestContext,
  minter: Client,
  userId: string,
  tenantId?: string,
): Promise<ApiResult> {
  const attributes: Record<string, string> = tenantId === undefined ? { userId } : { userId, tenantId };
  const response = await credentialRequest(`${needIssuerBase()}/${slugOf(minter.base)}/claim-links`, () => request.post(`${needIssuerBase()}/${slugOf(minter.base)}/claim-links`, {
    data: JSON.stringify({ data: { type: 'claim-links', attributes } }),
    headers: {
      Accept: 'application/vnd.api+json',
      'Content-Type': 'application/vnd.api+json',
      ...(minter.token === null ? {} : { Authorization: `Bearer ${minter.token}` }),
    },
    failOnStatusCode: false,
    maxRedirects: 0,
  }), "POST");
  const text = await credentialText(response);
  let parsed: unknown = {};
  try {
    parsed = JSON.parse(text);
  } catch {
    parsed = {};
  }
  return { status: response.status(), headers: response.headers(), body: isRecord(parsed) ? parsed : {} };
}

/** An attribute of a tag, entity-decoded, or null. */
function attribute(tag: string, name: string): string | null {
  const match = tag.match(new RegExp(`(?:^|\\s)${name}\\s*=\\s*"([^"]*)"`, 'i'));
  return match === null
    ? null
    : match[1].replace(/&#x2F;|&#47;/gi, '/').replace(/&#x3D;|&#61;/gi, '=').replace(/&quot;/g, '"').replace(/&amp;/g, '&');
}

/**
 * Gives a user with no credential a password through a claim link `minter` mints, as a browser
 * does: opens the link's page, reads the token from the URL fragment (which never goes to the
 * server) and posts it with the new password. Returns the password and the claim post's status.
 */
export async function claimUser(
  playwright: PlaywrightWorkerArgs['playwright'],
  request: APIRequestContext,
  minter: Client,
  userId: string,
  tenantId?: string,
): Promise<{ password: string; status: number }> {
  // Identity answers 503 while core's admission of the minter is busy (the tenant converges after
  // a grant edit: gate 42859896247). A new mint supersedes any earlier link, so ask again for 15 s.
  const deadline = Date.now() + 15_000;
  let minted = await mintClaimLink(request, minter, userId, tenantId);
  while (minted.status === 503 && Date.now() < deadline) {
    await new Promise((resolve) => setTimeout(resolve, 250));
    minted = await mintClaimLink(request, minter, userId, tenantId);
  }
  expect(minted.status, `mint a claim link: ${minted.status === 201 ? '' : JSON.stringify(minted.body)}`).toBe(201);
  const data = isRecord(minted.body.data) ? minted.body.data : {};
  const url = new URL(String(isRecord(data.attributes) ? data.attributes.url : ''));
  const claimToken = url.hash.replace(/^#/, '');
  registerGeneratedSecret(claimToken);
  url.hash = '';
  const password = generatedPassword();
  const browser = await playwright.request.newContext();
  try {
    const open = () => credentialRequest(reachIssuer(url.toString()), () => browser.get(reachIssuer(url.toString()), { headers: { Accept: 'text/html' }, failOnStatusCode: false }), "GET");
    // The link was minted by one replica; another may not have the new tenant yet (config
    // changes broadcast, ROADMAP rule 3), so the page waits for it.
    let page = await open();
    for (let attempt = 0; attempt < 40 && page.status() === 404; attempt += 1) {
      await new Promise((resolve) => setTimeout(resolve, 250));
      page = await open();
    }
    expect(page.status(), 'the claim page').toBe(200);
    const html = await page.text();
    const form = [...html.matchAll(/<form\b([^>]*)>([\s\S]*?)<\/form>/gi)].find((m) => /name="newPassword"/.test(m[2]));
    if (form === undefined) {
      throw new Error('the claim page has no newPassword form');
    }
    const hidden: Record<string, string> = {};
    for (const input of form[2].matchAll(/<input\b[^>]*>/gi)) {
      const name = attribute(input[0], 'name');
      if (name !== null && attribute(input[0], 'type')?.toLowerCase() === 'hidden') {
        hidden[name] = attribute(input[0], 'value') ?? '';
      }
    }
    const action = new URL(attribute(` ${form[1]}`, 'action') ?? '', url).toString();
    const post = () => credentialRequest(reachIssuer(action), () => browser.post(reachIssuer(action), {
      form: { ...hidden, token: claimToken, newPassword: password, confirmPassword: password },
      headers: { Accept: 'text/html' },
      maxRedirects: 0,
      failOnStatusCode: false,
    }), "POST");
    // A full sign-in admission answers 503 (spec p2/11: an attempt holds its permit through the
    // failure floor, so parallel workers from one address can fill it). A 503 never sets the
    // password, so the same link is posted again.
    let posted = await post();
    for (let attempt = 0; attempt < 5 && posted.status() === 503; attempt += 1) {
      const wait = Number(posted.headers()['retry-after'] ?? '1');
      await new Promise((resolve) => setTimeout(resolve, (Number.isFinite(wait) && wait > 0 ? wait : 1) * 1000));
      posted = await post();
    }
    return { password, status: posted.status() };
  } finally {
    await browser.dispose();
  }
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

// ---------------------------------------------------------------------------------------------
// Stored setting values (spec p2/40 → Settings: `/api/admin/setting-values`)
// ---------------------------------------------------------------------------------------------

export type SettingScope = 'tenant' | 'tier' | 'platform';

/** The value of `key` stored at `scope` for the client's tenant: its id and value, or null. */
export async function findSettingValue(
  request: APIRequestContext,
  client: Client,
  key: string,
  scope: SettingScope = 'tenant',
): Promise<{ id: string; value: unknown } | null> {
  const result = await call(request, client, 'GET', `/api/admin/setting-values?filter%5Bkey%5D=${encodeURIComponent(key)}`);
  expect(result.status, JSON.stringify(result.body)).toBe(200);
  const row = resourcesOf(result).find((item) => item.attributes.key === key && item.attributes.scope === scope);
  return row === undefined ? null : { id: row.id, value: row.attributes.value };
}

/** Stores `value` for `key` at `scope`: PATCH of the stored value by id (200), else POST (201). */
export async function writeSettingValue(
  request: APIRequestContext,
  client: Client,
  key: string,
  value: unknown,
  scope: SettingScope = 'tenant',
): Promise<ApiResult> {
  const current = await findSettingValue(request, client, key, scope);
  if (current !== null) {
    return call(request, client, 'PATCH', `/api/admin/setting-values/${encodeURIComponent(current.id)}`, {
      data: { type: 'setting-values', id: current.id, attributes: { value } },
    });
  }
  return call(request, client, 'POST', '/api/admin/setting-values', {
    data: { type: 'setting-values', attributes: { key, scope, value } },
  });
}

/** Removes the value of `key` stored at `scope` (DELETE by id, 204); null when none is stored. */
export async function removeSettingValue(
  request: APIRequestContext,
  client: Client,
  key: string,
  scope: SettingScope = 'tenant',
): Promise<ApiResult | null> {
  const current = await findSettingValue(request, client, key, scope);
  if (current === null) return null;
  return call(request, client, 'DELETE', `/api/admin/setting-values/${encodeURIComponent(current.id)}`);
}

// ---------------------------------------------------------------------------------------------
// Another tenant's setting values, as the platform admin writes them (spec p2/40 → Settings:
// `/api/admin/tenants/{id}/setting-values`). A `platform`-exposure setting is hidden from a
// tenant admin (spec p1/04: `404`), so a limit such a setting holds is set this way.
// ---------------------------------------------------------------------------------------------

async function tenantValue(
  request: APIRequestContext,
  operator: Client,
  tenantId: string,
  key: string,
): Promise<{ id: string; value: unknown } | null> {
  const result = await call(request, operator, 'GET', `/api/admin/tenants/${encodeURIComponent(tenantId)}/setting-values?filter[key]=${key}`);
  expect(result.status, JSON.stringify(result.body)).toBe(200);
  const row = resourcesOf(result).find((item) => item.attributes.key === key);
  return row === undefined ? null : { id: row.id, value: row.attributes.value };
}

/** Stores `value` for `key` at the tenant scope of `tenantId`; the write's result (201 or 200). */
export async function writeTenantSettingValue(
  request: APIRequestContext,
  operator: Client,
  tenantId: string,
  key: string,
  value: unknown,
): Promise<ApiResult> {
  const base = `/api/admin/tenants/${encodeURIComponent(tenantId)}/setting-values`;
  const current = await tenantValue(request, operator, tenantId, key);
  if (current !== null) {
    return call(request, operator, 'PATCH', `${base}/${encodeURIComponent(current.id)}`, {
      data: { type: 'setting-values', id: current.id, attributes: { value } },
    });
  }
  return call(request, operator, 'POST', base, { data: { type: 'setting-values', attributes: { key, scope: 'tenant', value } } });
}

/** Removes the tenant-scope value of `key` for `tenantId`; null when none is stored. */
export async function removeTenantSettingValue(
  request: APIRequestContext,
  operator: Client,
  tenantId: string,
  key: string,
): Promise<ApiResult | null> {
  const current = await tenantValue(request, operator, tenantId, key);
  if (current === null) return null;
  return call(request, operator, 'DELETE', `/api/admin/tenants/${encodeURIComponent(tenantId)}/setting-values/${encodeURIComponent(current.id)}`);
}
