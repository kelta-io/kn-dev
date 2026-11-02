/**
 * P1.10 — shared environment and helpers for the edge specs in ../tests (spec:
 * kn-dev/specs/p1/10-edge.md, reviewed 2026-11-01). Not a test file.
 *
 * Kelta Next only.
 *
 * Status (2026-11-01): none has run. The edge is not in kn-dev's stack until kn-edge merges.
 * Every case needs slices 06 (tenants, users, /api/me), 08 (users and profiles through the
 * generic record API), 09a (callers sign in) and 10 (the edge), and skips with "runs when 06 / 08
 * / 09a / 10 land" until KN_SLICES lists them (gateOnEdgeSlices).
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
 *   TENANT_B_BASE_URL   optional, with TENANT_B_TOKEN: a second tenant and an admin token of
 *   TENANT_B_TOKEN      it. The cross-tenant cases skip without both.
 *   NO_API_ACCESS_TOKEN optional. A tenant A user whose profile lacks API_ACCESS.
 *   ID_TOKEN            optional. An ID token of a tenant A user, from the same sign-in as an
 *                       access token (spec R5, C8).
 *   OIDC_ISSUER         optional. Tenant A's issuer, "<issuer base>/<slug>"; the
 *                       algorithm-confusion case reads its JWKS, the audience case expects
 *                       "<OIDC_ISSUER>/api" in `aud` (spec check 6a).
 *   EXPIRED_TOKEN       optional. An access token of tenant A that expired more than two
 *                       minutes ago.
 *   REVOCABLE_TOKEN     optional. An access token of tenant A from its own sign-in with a public
 *                       client, used by nothing else: the revocation case revokes its grant.
 *   REVOCATION_BOUND_MS optional. How long a revoked access token may still pass the edge
 *                       (default 1500: spec 09b's 1 s plus a margin, as in ../../identity).
 *   PLATFORM_BASE_URL   optional, with PLATFORM_TOKEN and ALLOW_MUTATION=1: the cases that
 *   PLATFORM_TOKEN      create and suspend a tenant (spec C3). Throwaway stack only: Kelta Next
 *   ALLOW_MUTATION      has no tenant delete.
 *   CORS_ORIGIN         optional. One origin that edge.cors.allowed-origin-patterns allows for
 *                       tenant A. The CORS cases skip without it.
 *   MAX_BODY_BYTES      optional. edge.request.max-body-bytes of the stack (default 10485760).
 *   KN_PHASE            optional. The highest phase the stack under test has built (default 1).
 *   KN_SLICES           optional. Comma-separated Phase 1 slices the stack has built, e.g.
 *                       "01,02,03,04,05,06,07,08,09a,10". A case that needs a slice not listed
 *                       skips with "runs when … lands" (spec §6). Unset, or KN_PHASE 2 or later,
 *                       means every Phase 1 slice: the gate run, where nothing skips for this
 *                       reason.
 *   SETTLE_MS           optional. How long a new or suspended tenant may take to reach the edge
 *                       (default 2000).
 */
import { request as httpRequest, type IncomingHttpHeaders } from 'node:http';
import { request as httpsRequest } from 'node:https';
import { connect as netConnect, type Socket } from 'node:net';
import { connect as tlsConnect } from 'node:tls';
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
export const MAX_BODY_BYTES = Number(optional('MAX_BODY_BYTES') ?? '10485760');
export const REVOCATION_BOUND_MS = Number(optional('REVOCATION_BOUND_MS') ?? '1500');

// ---------------------------------------------------------------------------------------------
// What the stack has built (same rules as ../../api/support/tenancy.ts)
// ---------------------------------------------------------------------------------------------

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
  if (KN_PHASE >= 2 || builtSlices === null) {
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
 * The Phase 1 slices every edge case needs: 06 (tenants, /api/me), 08 (users and profiles through
 * the generic record API), 09a (the callers' tokens) and 10 (the edge).
 */
export const EDGE_SLICES = ['06', '08', '09a', '10'] as const;

/** Skips every case of the calling file until the stack has built EDGE_SLICES. */
export function gateOnEdgeSlices(): void {
  test.skip(!slicesBuilt(...EDGE_SLICES), runsWhen(...EDGE_SLICES));
}

/** Skip reasons, so every case that waits on the same thing says it the same way. */
export const WAITS = {
  tenantB: 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN',
  noApiAccess: 'needs NO_API_ACCESS_TOKEN: a tenant A user whose profile lacks API_ACCESS',
  idToken: 'needs ID_TOKEN: an ID token of a tenant A user',
  issuer: 'needs OIDC_ISSUER: tenant A issuer',
  expired: 'needs EXPIRED_TOKEN: an expired tenant A access token',
  revocable: 'needs REVOCABLE_TOKEN: a tenant A access token from its own sign-in with a public client',
  mutation: 'creates and suspends a tenant; set PLATFORM_BASE_URL, PLATFORM_TOKEN and ALLOW_MUTATION=1 on a throwaway stack',
  cors: 'needs CORS_ORIGIN: an origin edge.cors.allowed-origin-patterns allows',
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
    throw new Error('API_BASE_URL is required (see ../README.md)');
  }
  const headers: Record<string, string> = { Accept: 'application/vnd.api+json' };
  if (client.token !== null) {
    headers.Authorization = `Bearer ${client.token}`;
  }
  if (options.body !== undefined) {
    headers['Content-Type'] = options.contentType ?? 'application/vnd.api+json';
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
  /** Sent as given; a header given as '' is not sent at all (a request without `Accept`). */
  readonly headers?: Record<string, string>;
  /**
   * (review 2026-11-01, finding 3) The whole request target, sent as given instead of the base's
   * path plus `path`: for an absolute-form target (`http://host/…`) or another non-origin form.
   */
  readonly rawTarget?: string;
  /** The body, written chunk by chunk with `Transfer-Encoding: chunked` (no `Content-Length`). */
  readonly chunks?: readonly Buffer[];
  /**
   * The body, sent whole with its `Content-Length` and `Expect: 100-continue`: it is written only
   * after the edge's `100 Continue`. The edge answers a declared length over the limit before it
   * reads the body and closes the connection; a client that writes the body at once (the
   * Playwright client) fails with `EPIPE` before it reads that answer, so the `413` cases send it
   * with this, as curl does for a large body.
   */
  readonly body?: Buffer;
}

/**
 * One request whose path goes on the wire byte for byte. The Playwright client parses the URL,
 * and the URL standard removes `.`, `..`, `%2e` and `%2e%2e` segments, so the dot-segment,
 * ambiguous-path, absolute-form, chunked and body-limit cases use this (Node's `http`). Resolves with the
 * first response; a write error after it (the edge closed the connection after answering) is
 * ignored.
 */
export async function sendRaw(client: Client, method: Method, path: string, options: RawOptions = {}): Promise<Reply> {
  if (client.base === '') {
    throw new Error('API_BASE_URL is required (see ../README.md)');
  }
  const base = new URL(client.base);
  const target = options.rawTarget ?? `${base.pathname.replace(/\/+$/, '')}${path}`;
  const headers: Record<string, string> = { Accept: 'application/vnd.api+json' };
  if (client.token !== null) {
    headers.Authorization = `Bearer ${client.token}`;
  }
  if (options.body !== undefined) {
    if (options.chunks !== undefined) {
      throw new Error('sendRaw: body and chunks are exclusive');
    }
    headers['Content-Length'] = String(options.body.length);
    headers.Expect = '100-continue';
  }
  Object.assign(headers, options.headers ?? {});
  for (const [name, value] of Object.entries(headers)) {
    if (value === '') {
      delete headers[name];
    }
  }
  const open = base.protocol === 'https:' ? httpsRequest : httpRequest;
  return new Promise<Reply>((resolve, reject) => {
    let answered = false;
    const outgoing = open(
      { protocol: base.protocol, hostname: base.hostname, port: base.port === '' ? undefined : base.port, method, path: target, headers, timeout: 30_000 },
      (incoming) => {
        answered = true;
        const parts: Buffer[] = [];
        incoming.on('data', (part: Buffer) => parts.push(part));
        incoming.on('end', () => {
          resolve(replyOf(incoming.statusCode ?? 0, incoming.headers, Buffer.concat(parts).toString('utf8')));
          if (options.body !== undefined) {
            // an answer before `100 Continue` leaves the body unsent: drop the connection
            outgoing.destroy();
          }
        });
        incoming.on('error', reject);
      },
    );
    outgoing.on('timeout', () => outgoing.destroy(new Error(`${method} ${target}: no answer in 30 s`)));
    outgoing.on('error', (error) => {
      if (!answered) {
        reject(error);
      }
    });
    const body = options.body;
    if (body !== undefined) {
      outgoing.on('continue', () => outgoing.end(body));
      return;
    }
    for (const chunk of options.chunks ?? []) {
      outgoing.write(chunk);
    }
    outgoing.end();
  });
}

/** `Host` for a raw head to the client's base: its host and port. */
export function hostOf(client: Client): string {
  return new URL(client.base).host;
}

/** The base's path without a trailing slash ("/<slug>"), for a raw head's target. */
export function pathOf(client: Client): string {
  return new URL(client.base).pathname.replace(/\/+$/, '');
}

/** The response in `bytes`, once its head and its `Content-Length` body (or, `atEnd`, every byte) arrived. */
function parseResponse(bytes: Buffer, atEnd: boolean): Reply | null {
  const end = bytes.indexOf('\r\n\r\n');
  if (end < 0) {
    return null;
  }
  const [statusLine = '', ...lines] = bytes.subarray(0, end).toString('latin1').split('\r\n');
  const headers: Record<string, string> = {};
  for (const line of lines) {
    const colon = line.indexOf(':');
    if (colon > 0) {
      const name = line.slice(0, colon).trim().toLowerCase();
      const value = line.slice(colon + 1).trim();
      headers[name] = headers[name] === undefined ? value : `${headers[name]}, ${value}`;
    }
  }
  const body = bytes.subarray(end + 4);
  const length = headers['content-length'] === undefined ? Number.NaN : Number(headers['content-length']);
  if (!Number.isNaN(length) && body.length >= length) {
    return replyOf(Number(statusLine.split(' ')[1] ?? 0), headers, body.subarray(0, length).toString('utf8'));
  }
  return atEnd ? replyOf(Number(statusLine.split(' ')[1] ?? 0), headers, body.toString('utf8')) : null;
}

/**
 * (2026-11-01 acceptance run) Raw bytes on a new connection to the client's base, for heads no
 * HTTP client sends: a malformed line, two `Host` headers, `CONNECT`, a head over 64 KiB. Resolves
 * with the first response, once its body arrived or the edge closed the connection (every early
 * refusal closes it). The edge must be the first HTTP parser (spec A2): a proxy in front would
 * answer these itself.
 */
export async function sendBytes(client: Client, bytes: Buffer): Promise<Reply> {
  if (client.base === '') {
    throw new Error('API_BASE_URL is required (see ../README.md)');
  }
  const base = new URL(client.base);
  const port = Number(base.port === '' ? (base.protocol === 'https:' ? 443 : 80) : base.port);
  return new Promise<Reply>((resolve, reject) => {
    const parts: Buffer[] = [];
    let settled = false;
    const settle = (atEnd: boolean, error?: Error): void => {
      if (settled) {
        return;
      }
      const reply = parseResponse(Buffer.concat(parts), atEnd);
      if (reply !== null) {
        settled = true;
        resolve(reply);
        socket.destroy();
      } else if (atEnd) {
        settled = true;
        reject(error ?? new Error(`no response: ${JSON.stringify(Buffer.concat(parts).toString('latin1').slice(0, 200))}`));
        socket.destroy();
      }
    };
    const send = (): void => {
      socket.write(bytes);
    };
    const socket: Socket =
      base.protocol === 'https:'
        ? tlsConnect({ host: base.hostname, port, servername: base.hostname }, send)
        : netConnect({ host: base.hostname, port }, send);
    socket.setTimeout(30_000, () => socket.destroy(new Error(`${base.host}: no answer in 30 s`)));
    socket.on('data', (part: Buffer) => {
      parts.push(part);
      settle(false);
    });
    socket.on('end', () => settle(true));
    socket.on('close', () => settle(true));
    // A reset after the answer (the edge closed with bytes unread) still resolves with the answer.
    socket.on('error', (error) => settle(true, error));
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

/**
 * Kelta Next's edge errors (spec Responses → Edge errors): envelope, reason-phrase title, meta, and
 * (2026-11-01 acceptance run) no `Server` header: never Pingora's own answer.
 */
export function expectEdgeError(reply: Reply, status: number, code: string, detail?: string): ApiError {
  const error = expectError(reply, status, code, detail);
  expect(reply.headers.server, `Server header: ${show(reply)}`).toBeUndefined();
  expect(typeof error.title, show(reply)).toBe('string');
  expect(error.meta?.requestId, show(reply)).toBe(reply.headers['x-request-id']);
  expect(typeof error.meta?.path, show(reply)).toBe('string');
  expect(reply.headers['content-type'] ?? '', show(reply)).toMatch(/^application\/(vnd\.api\+)?json/);
  return error;
}

/** The caller's user id in a `GET /api/me` answer (the `principals` resource, spec p2/40). */
export function meId(reply: Reply): string {
  const data = isRecord(reply.body.data) ? reply.body.data : {};
  return typeof data.id === 'string' ? data.id : '';
}

/** The caller's profile id in a `GET /api/me` answer (relationship `profile`; '' without one). */
export function meProfileId(reply: Reply): string {
  const data = isRecord(reply.body.data) ? reply.body.data : {};
  const relationships = isRecord(data.relationships) ? data.relationships : {};
  const profile = isRecord(relationships.profile) ? relationships.profile : {};
  const linkage = isRecord(profile.data) ? profile.data : {};
  return typeof linkage.id === 'string' ? linkage.id : '';
}

/** A stored setting value: one `setting-values` resource (spec p2/40 → Settings). */
export interface StoredSettingValue {
  readonly id: string;
  readonly value: unknown;
}

/** What `writeSettingValue` changed, for `restoreSettingValue`. */
export interface WrittenSettingValue {
  readonly id: string;
  /** The value stored before the write; null when there was none (the write created it). */
  readonly previous: StoredSettingValue | null;
}

/** The value of `key` stored at `scope` (`tenant` or `platform`), from `GET /api/admin/setting-values?filter[key]=…`. */
export async function findSettingValue(
  request: APIRequestContext,
  client: Client,
  key: string,
  scope: 'tenant' | 'platform',
): Promise<StoredSettingValue | null> {
  const reply = await send(request, client, 'GET', `/api/admin/setting-values?filter%5Bkey%5D=${encodeURIComponent(key)}`);
  expect(reply.status, show(reply)).toBe(200);
  const rows = Array.isArray(reply.body.data) ? reply.body.data.filter(isRecord) : [];
  for (const row of rows) {
    const attributes = isRecord(row.attributes) ? row.attributes : {};
    if (attributes.key === key && attributes.scope === scope && typeof row.id === 'string') {
      return { id: row.id, value: attributes.value };
    }
  }
  return null;
}

/** Stores `value` for `key` at `scope`: a `PATCH` of the stored value, else a `POST` (201). */
export async function writeSettingValue(
  request: APIRequestContext,
  client: Client,
  key: string,
  scope: 'tenant' | 'platform',
  value: unknown,
): Promise<WrittenSettingValue> {
  const previous = await findSettingValue(request, client, key, scope);
  if (previous !== null) {
    const patched = await send(request, client, 'PATCH', `/api/admin/setting-values/${encodeURIComponent(previous.id)}`, {
      body: { data: { type: 'setting-values', id: previous.id, attributes: { value } } },
    });
    expect(patched.status, show(patched)).toBe(200);
    return { id: previous.id, previous };
  }
  const created = await send(request, client, 'POST', '/api/admin/setting-values', {
    body: { data: { type: 'setting-values', attributes: { key, scope, value } } },
  });
  expect(created.status, show(created)).toBe(201);
  const data = isRecord(created.body.data) ? created.body.data : {};
  expect(typeof data.id, show(created)).toBe('string');
  return { id: String(data.id), previous: null };
}

/** Puts back what `writeSettingValue` found: the previous value, or no stored value (`DELETE`, 204). */
export async function restoreSettingValue(request: APIRequestContext, client: Client, written: WrittenSettingValue): Promise<void> {
  const path = `/api/admin/setting-values/${encodeURIComponent(written.id)}`;
  if (written.previous !== null) {
    const patched = await send(request, client, 'PATCH', path, {
      body: { data: { type: 'setting-values', id: written.id, attributes: { value: written.previous.value } } },
    });
    expect(patched.status, show(patched)).toBe(200);
    return;
  }
  const removed = await send(request, client, 'DELETE', path);
  expect(removed.status, show(removed)).toBe(204);
}

export const UUID_V7_PATTERN = /^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;

export function unique(prefix: string): string {
  return `${prefix}-${Date.now().toString(36)}${Math.random().toString(36).slice(2, 6)}`;
}

/** A slug-shaped segment no tenant has. */
export function unknownSlug(): string {
  return unique('acc-p110-nosuch');
}

export async function sleep(ms: number): Promise<void> {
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
// Tenants (spec 06's platform tenant API)
// ---------------------------------------------------------------------------------------------

export interface CreatedTenant {
  readonly id: string;
  readonly slug: string;
}

/** Creates a tenant `acc-p110-…` through the platform tenant API (spec 06 Tenant lifecycle contract). */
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
