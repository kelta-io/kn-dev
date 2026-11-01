/**
 * P1.10 — shared environment and helpers for the drafts in this folder
 * (spec: kn-dev/specs/p1/10-edge.md, reviewed 2026-11-01). Not a test file.
 *
 * Status: not yet run.
 *
 * `api/*.spec.ts` are `@contract`: they run on today's Kelta first, then on Kelta Next. Every
 * draft under `kn/` is a Kelta Next suite (spec §6) and runs on Kelta Next only.
 *
 * Nothing install-specific is written in a test: slugs, hosts, origins and accounts come from
 * the environment (agent guide rule 0).
 *
 * Environment:
 *   API_BASE_URL        required. "<edge>/<tenant A slug>": the base URL up to, not including,
 *                       "/api".
 *   API_TOKEN           required. An access token of a tenant A admin (System Administrator,
 *                       not a platform admin).
 *   EDGE_URL            optional. The edge without a slug (default: API_BASE_URL without its
 *                       last path segment).
 *   KN_TARGET           optional. "reference" on today's Kelta, "kelta-next" (default) on Kelta
 *                       Next. Only the PAT cases read it (spec Q1).
 *   TENANT_B_BASE_URL   optional, with TENANT_B_TOKEN: a second tenant and an admin token of
 *   TENANT_B_TOKEN      it. The cross-tenant cases skip without both.
 *   NO_API_ACCESS_TOKEN optional. A tenant A user whose profile lacks API_ACCESS.
 *   ID_TOKEN            optional, Kelta Next. An ID token of a tenant A user, from the same
 *                       sign-in as an access token (spec R5, C8).
 *   OIDC_ISSUER         optional, Kelta Next. Tenant A's issuer, "<issuer base>/<slug>"; the
 *                       algorithm-confusion case reads its JWKS, the audience case expects
 *                       "<OIDC_ISSUER>/api" in `aud` (spec check 6a).
 *   EXPIRED_TOKEN       optional. An access token of tenant A that expired more than two
 *                       minutes ago (the `@contract` and the Kelta Next expired cases).
 *   PLATFORM_BASE_URL   optional, with PLATFORM_TOKEN and ALLOW_MUTATION=1: the cases that
 *   PLATFORM_TOKEN      create and suspend a tenant (spec C3). Throwaway stack only: Kelta Next
 *   ALLOW_MUTATION      has no tenant delete.
 *   CORS_ORIGIN         optional, Kelta Next. One origin that edge.cors.allowed-origin-patterns
 *                       allows for tenant A. The CORS cases skip without it.
 *   KN_PATS             optional, Kelta Next. "1" when the stack has the PAT slice (spec Q1).
 *   MAX_BODY_BYTES      optional. edge.request.max-body-bytes of the stack (default 10485760).
 *   KN_PHASE, KN_SLICES, SETTLE_MS
 *                       as in the P1.06 drafts.
 */
import { createHash } from 'node:crypto';
import { request as httpRequest, type IncomingHttpHeaders } from 'node:http';
import { request as httpsRequest } from 'node:https';
import { expect, test, type APIRequestContext } from '@playwright/test';

export function optional(name: string): string | null {
  const value = process.env[name];
  return value === undefined || value.trim() === '' ? null : value.trim();
}

function trimBase(value: string): string {
  return value.replace(/\/+$/, '');
}

export const KN_PHASE = Number(optional('KN_PHASE') ?? '1');
export const SETTLE_MS = Number(optional('SETTLE_MS') ?? '2000');
export const ALLOW_MUTATION = optional('ALLOW_MUTATION') === '1';
export const ON_REFERENCE = optional('KN_TARGET') === 'reference';
export const MAX_BODY_BYTES = Number(optional('MAX_BODY_BYTES') ?? '10485760');

// ---------------------------------------------------------------------------------------------
// What the stack has built (same rules as the P1.06 drafts)
// ---------------------------------------------------------------------------------------------

function sliceId(value: string): string {
  const id = value.trim().toLowerCase();
  return /^\d[a-z]?$/.test(id) ? `0${id}` : id;
}

const KN_SLICES = optional('KN_SLICES');
const builtSlices: ReadonlySet<string> | null =
  KN_SLICES === null ? null : new Set(KN_SLICES.split(',').map(sliceId).filter((id) => id !== ''));

/** True when the stack has built every named Phase 1 slice. Unset KN_SLICES or KN_PHASE ≥ 2: all. */
export function slicesBuilt(...slices: string[]): boolean {
  if (KN_PHASE >= 2 || builtSlices === null) {
    return true;
  }
  return slices.every((slice) => builtSlices.has(sliceId(slice)));
}

export function runsWhen(...slices: string[]): string {
  const verb = slices.length === 1 ? 'lands' : 'land';
  return `runs when ${slices.join(' / ')} ${verb} (KN_SLICES=${KN_SLICES ?? ''})`;
}

/** PATs exist on today's Kelta, and on Kelta Next once the PAT slice lands (spec Q1). */
export const PATS_BUILT = ON_REFERENCE || KN_PHASE >= 2 || optional('KN_PATS') === '1';

export const WAITS = {
  tenantB: 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN',
  noApiAccess: 'needs NO_API_ACCESS_TOKEN: a tenant A user whose profile lacks API_ACCESS',
  idToken: 'needs ID_TOKEN: an ID token of a tenant A user',
  issuer: 'needs OIDC_ISSUER: tenant A issuer',
  expired: 'needs EXPIRED_TOKEN: an expired tenant A access token',
  mutation: 'creates and suspends a tenant; set PLATFORM_BASE_URL, PLATFORM_TOKEN and ALLOW_MUTATION=1 on a throwaway stack',
  cors: 'needs CORS_ORIGIN: an origin edge.cors.allowed-origin-patterns allows',
  pats: 'runs when the PAT slice lands on Kelta Next (spec Q1); set KN_PATS=1',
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

/** The edge without a slug. */
export const edgeUrl: string = trimBase(optional('EDGE_URL') ?? apiBase.replace(/\/[^/]+$/, ''));

/** Tenant A's slug: the last path segment of API_BASE_URL. */
export const slugA: string = apiBase.replace(/^.*\//, '');

function client(label: string, baseVar: string, tokenVar: string): Client | null {
  const base = optional(baseVar);
  const token = optional(tokenVar);
  return base === null || token === null ? null : { label, base: trimBase(base), token };
}

export const tenantB: Client | null = client('tenant B admin', 'TENANT_B_BASE_URL', 'TENANT_B_TOKEN');
export const platform: Client | null = client('platform admin', 'PLATFORM_BASE_URL', 'PLATFORM_TOKEN');

const noApiAccessToken = optional('NO_API_ACCESS_TOKEN');
export const noApiAccess: Client | null =
  noApiAccessToken === null ? null : { label: 'tenant A user without API_ACCESS', base: apiBase, token: noApiAccessToken };

/** The same base as `of`, another credential. */
export function withToken(of: Client, token: string | null, label = `${of.label} (other token)`): Client {
  return { label, base: of.base, token };
}

/** A client at another slug of the same edge. */
export function at(slug: string, token: string | null = null): Client {
  return { label: `at /${slug}`, base: `${edgeUrl}/${slug}`, token };
}

/** The edge root, no slug. */
export const edgeRoot: Client = { label: 'edge root', base: edgeUrl, token: null };

export function need<T>(value: T | null, reason: string): T {
  test.skip(value === null, reason);
  return value as T;
}

// ---------------------------------------------------------------------------------------------
// HTTP
// ---------------------------------------------------------------------------------------------

export type Method = 'GET' | 'HEAD' | 'POST' | 'PUT' | 'PATCH' | 'DELETE' | 'OPTIONS' | 'TRACE';

export interface Reply {
  readonly status: number;
  /** Header names in lower case. */
  readonly headers: Record<string, string>;
  readonly text: string;
  readonly body: Record<string, unknown>;
}

export interface ApiError {
  readonly status?: string;
  readonly code?: string;
  readonly title?: string;
  readonly detail?: string;
  readonly meta?: Record<string, unknown>;
}

export interface SendOptions {
  readonly body?: unknown;
  /** Sent as given. `Authorization` here replaces the client's bearer token. */
  readonly headers?: Record<string, string>;
  readonly contentType?: string;
}

export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

/** One request. The path is appended to the client's base as given (no normalization). */
export async function send(
  request: APIRequestContext,
  client: Client,
  method: Method,
  path: string,
  options: SendOptions = {},
): Promise<Reply> {
  if (client.base === '') {
    throw new Error('API_BASE_URL is required (see README.md)');
  }
  const headers: Record<string, string> = { Accept: 'application/vnd.api+json, application/json' };
  if (client.token !== null) {
    headers.Authorization = `Bearer ${client.token}`;
  }
  if (options.body !== undefined) {
    headers['Content-Type'] = options.contentType ?? 'application/json';
  }
  Object.assign(headers, options.headers ?? {});
  const response = await request.fetch(`${client.base}${path}`, {
    method,
    headers,
    data:
      options.body === undefined
        ? undefined
        : typeof options.body === 'string' || Buffer.isBuffer(options.body)
          ? options.body
          : JSON.stringify(options.body),
    failOnStatusCode: false,
    maxRedirects: 0,
  });
  const text = method === 'HEAD' ? '' : await response.text();
  return replyOf(response.status(), response.headers(), text);
}

function replyOf(status: number, headers: Record<string, string> | IncomingHttpHeaders, text: string): Reply {
  let parsed: unknown = {};
  if (text.trim() !== '') {
    try {
      parsed = JSON.parse(text);
    } catch {
      parsed = { raw: text };
    }
  }
  const lower: Record<string, string> = {};
  for (const [name, value] of Object.entries(headers)) {
    if (value !== undefined) {
      lower[name.toLowerCase()] = Array.isArray(value) ? value.join(', ') : String(value);
    }
  }
  return { status, headers: lower, text, body: isRecord(parsed) ? parsed : { value: parsed } };
}

export interface RawOptions {
  readonly headers?: Record<string, string>;
  /**
   * (review 2026-11-01, finding 3) The whole request target, sent as given instead of the base's
   * path plus `path`: for an absolute-form target (`http://host/…`) or another non-origin form.
   */
  readonly rawTarget?: string;
  /** The body, written chunk by chunk with `Transfer-Encoding: chunked` (no `Content-Length`). */
  readonly chunks?: readonly Buffer[];
}

/**
 * One request whose path goes on the wire byte for byte. The Playwright client parses the URL,
 * and the URL standard removes `.`, `..`, `%2e` and `%2e%2e` segments, so the dot-segment cases
 * use this. Resolves with the first response; a write error after it (the edge closed the
 * connection after answering) is ignored.
 */
export async function sendRaw(client: Client, method: Method, path: string, options: RawOptions = {}): Promise<Reply> {
  if (client.base === '') {
    throw new Error('API_BASE_URL is required (see README.md)');
  }
  const base = new URL(client.base);
  const target = options.rawTarget ?? `${base.pathname.replace(/\/+$/, '')}${path}`;
  const headers: Record<string, string> = { Accept: 'application/vnd.api+json, application/json' };
  if (client.token !== null) {
    headers.Authorization = `Bearer ${client.token}`;
  }
  Object.assign(headers, options.headers ?? {});
  const open = base.protocol === 'https:' ? httpsRequest : httpRequest;
  return new Promise<Reply>((resolve, reject) => {
    let answered = false;
    const outgoing = open(
      { protocol: base.protocol, hostname: base.hostname, port: base.port === '' ? undefined : base.port, method, path: target, headers, timeout: 30_000 },
      (incoming) => {
        answered = true;
        const parts: Buffer[] = [];
        incoming.on('data', (part: Buffer) => parts.push(part));
        incoming.on('end', () => resolve(replyOf(incoming.statusCode ?? 0, incoming.headers, Buffer.concat(parts).toString('utf8'))));
        incoming.on('error', reject);
      },
    );
    outgoing.on('timeout', () => outgoing.destroy(new Error(`${method} ${target}: no answer in 30 s`)));
    outgoing.on('error', (error) => {
      if (!answered) {
        reject(error);
      }
    });
    for (const chunk of options.chunks ?? []) {
      outgoing.write(chunk);
    }
    outgoing.end();
  });
}

export function show(reply: Reply): string {
  return `${reply.status} ${reply.text.slice(0, 600)}`;
}

export function errorsOf(reply: Reply): ApiError[] {
  const errors = reply.body.errors;
  return Array.isArray(errors) ? (errors.filter(isRecord) as ApiError[]) : [];
}

/** The status, and the envelope's first error with `code` when given. */
export function expectError(reply: Reply, status: number, code?: string, detail?: string): ApiError {
  expect(reply.status, show(reply)).toBe(status);
  const first = errorsOf(reply)[0];
  if (code !== undefined) {
    expect(first?.code, show(reply)).toBe(code);
    expect(first?.status, show(reply)).toBe(String(status));
  }
  if (detail !== undefined) {
    expect(first?.detail, show(reply)).toBe(detail);
  }
  return first ?? {};
}

/** Kelta Next's edge errors (spec Responses → Edge errors): envelope, reason-phrase title, meta. */
export function expectEdgeError(reply: Reply, status: number, code: string, detail?: string): ApiError {
  const error = expectError(reply, status, code, detail);
  expect(typeof error.title, show(reply)).toBe('string');
  expect(error.meta?.requestId, show(reply)).toBe(reply.headers['x-request-id']);
  expect(typeof error.meta?.path, show(reply)).toBe('string');
  expect(reply.headers['content-type'] ?? '', show(reply)).toMatch(/^application\/(vnd\.api\+)?json/);
  return error;
}

export const UUID_PATTERN = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;
export const UUID_V7_PATTERN = /^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;

export function unique(prefix: string): string {
  return `${prefix}-${Date.now().toString(36)}${Math.random().toString(36).slice(2, 6)}`;
}

/** A slug-shaped segment no tenant has. */
export function unknownSlug(): string {
  return unique('acc-p110-nosuch');
}

export function sha256Hex(value: string): string {
  return createHash('sha256').update(value).digest('hex');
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
// Tokens
// ---------------------------------------------------------------------------------------------

export interface Jwt {
  readonly header: Record<string, unknown>;
  readonly claims: Record<string, unknown>;
  readonly signature: string;
}

function b64url(value: unknown): string {
  return Buffer.from(JSON.stringify(value)).toString('base64url');
}

export function decodeJwt(token: string): Jwt {
  const [header, claims, signature] = token.split('.');
  return {
    header: JSON.parse(Buffer.from(header ?? '', 'base64url').toString('utf8')) as Record<string, unknown>,
    claims: JSON.parse(Buffer.from(claims ?? '', 'base64url').toString('utf8')) as Record<string, unknown>,
    signature: signature ?? '',
  };
}

/** A compact JWS with the given header and claims and the given (possibly empty) signature. */
export function encodeJwt(header: Record<string, unknown>, claims: Record<string, unknown>, signature = ''): string {
  return `${b64url(header)}.${b64url(claims)}.${signature}`;
}

/** The token with one signature character changed: same header and claims, a bad signature. */
export function breakSignature(token: string): string {
  const parts = token.split('.');
  const signature = parts[2] ?? '';
  const last = signature.slice(-2, -1) === 'A' ? 'B' : 'A';
  return `${parts[0]}.${parts[1]}.${signature.slice(0, -2)}${last}${signature.slice(-1)}`;
}

// ---------------------------------------------------------------------------------------------
// PATs (today's API, `KA/api/tests/endpoints/apps-me.spec.ts`; the PAT slice keeps it, spec Q1)
// ---------------------------------------------------------------------------------------------

export interface MintedPat {
  readonly id: string;
  readonly token: string;
}

export async function mintPat(request: APIRequestContext, owner: Client): Promise<MintedPat> {
  const name = unique('acc-p110-pat');
  const minted = await send(request, owner, 'POST', '/api/me/tokens', { body: { name, expiresInDays: 1 } });
  expect([200, 201], show(minted)).toContain(minted.status);
  const token = String(minted.body.token ?? '');
  expect(token, show(minted)).toMatch(/^klt_/);
  const listed = await send(request, owner, 'GET', '/api/me/tokens');
  expect(listed.status, show(listed)).toBe(200);
  const data = Array.isArray(listed.body.data) ? listed.body.data.filter(isRecord) : [];
  const id = data.find((row) => row.name === name)?.id;
  expect(typeof id, show(listed)).toBe('string');
  return { id: String(id), token };
}

export async function revokePat(request: APIRequestContext, owner: Client, id: string): Promise<Reply> {
  return send(request, owner, 'DELETE', `/api/me/tokens/${id}`);
}

// ---------------------------------------------------------------------------------------------
// Tenants (spec 06's platform tenant API; Kelta Next only)
// ---------------------------------------------------------------------------------------------

export interface CreatedTenant {
  readonly id: string;
  readonly slug: string;
}

export async function createTenant(request: APIRequestContext, client: Client): Promise<CreatedTenant> {
  const slug = unique('acc-p110');
  const created = await send(request, client, 'POST', '/api/admin/tenants', {
    body: { data: { type: 'tenants', attributes: { slug, name: `Acceptance ${slug}`, adminEmail: `${slug}@example.com` } } },
    contentType: 'application/vnd.api+json',
  });
  expect(created.status, show(created)).toBe(201);
  const data = isRecord(created.body.data) ? created.body.data : {};
  return { id: String(data.id), slug };
}

export async function setTenantStatus(request: APIRequestContext, client: Client, id: string, status: string): Promise<Reply> {
  return send(request, client, 'PATCH', `/api/admin/tenants/${id}`, {
    body: { data: { type: 'tenants', id, attributes: { status } } },
    contentType: 'application/vnd.api+json',
  });
}
