/**
 * Shared environment and JSON:API helpers for the specs in ../tests (Phase 5 identity: kn-dev
 * specs/p5/README.md, slices 01–11). Not a test file.
 *
 * Kelta Next only. Every route under `/{slug}/api/**` is JSON:API (spec p2/40). This suite is
 * installable on its own (acceptance/gate/README.md): it imports only framework-free files from
 * other suites (the module fixture, the run-secret inventory), never a file that imports
 * `@playwright/test`.
 *
 * Environment:
 *   API_BASE_URL       required once a slice lands. Base URL up to, not including, "/api", for
 *                      tenant A: through the edge "<edge>/<tenant A slug>".
 *   API_TOKEN          required once a slice lands. Bearer token (an access token of a signed-in
 *                      session, amr oidc) of a tenant A user on the System Administrator profile,
 *                      without the platform-admin grant.
 *   MEMBER_TOKEN       optional. Bearer token of a tenant A user on the Standard User profile. The
 *                      cases that need a caller with fewer grants skip without it.
 *   OIDC_ISSUER        optional. Tenant A's issuer, `{issuer base}/{tenant A slug}`. The userinfo
 *                      and revocation checks skip without it.
 *   SESSION_TOKEN      optional. An access token of a disposable tenant A user (any profile with
 *   SESSION_CLIENT_ID  API_ACCESS) from a fresh sign-in, and the public client it was issued to.
 *                      The session and deactivation case revokes that grant and deactivates the
 *                      user; it skips without both and OIDC_ISSUER.
 *   KN_PHASE, KN_SLICES  as in ./slices.ts.
 *   MODULE_FIXTURE_*   as in ../../modules/support/module-fixture.mjs.
 */
import { expect, test, type APIRequestContext } from '@playwright/test';

import { registerSecret } from '../../modules/support/run-secrets';

function optional(name: string): string | null {
  const value = process.env[name];
  return value === undefined || value.trim() === '' ? null : value.trim();
}

function trimBase(base: string): string {
  return base.replace(/\/+$/, '');
}

export interface Client {
  readonly label: string;
  readonly base: string;
  readonly token: string | null;
}

const apiBase = trimBase(optional('API_BASE_URL') ?? '');

export const admin: Client = { label: 'tenant A admin', base: apiBase, token: optional('API_TOKEN') ?? '' };
export const anonymous: Client = { label: 'anonymous', base: apiBase, token: null };
export const member: Client | null =
  optional('MEMBER_TOKEN') === null ? null : { label: 'tenant A member', base: apiBase, token: optional('MEMBER_TOKEN') };

export const oidcIssuer: string | null = optional('OIDC_ISSUER') === null ? null : trimBase(optional('OIDC_ISSUER') ?? '');

/** A disposable signed-in user's access token and its client, or null. */
export const session: { readonly client: Client; readonly clientId: string } | null =
  optional('SESSION_TOKEN') === null || optional('SESSION_CLIENT_ID') === null
    ? null
    : {
        client: { label: 'disposable session', base: apiBase, token: optional('SESSION_TOKEN') },
        clientId: optional('SESSION_CLIENT_ID') ?? '',
      };

/** A client that calls tenant A's API with `token` (a token the module fixture received). */
export function bearer(label: string, token: string): Client {
  return { label, base: apiBase, token: registerSecret(token) };
}

/** Skips the current case unless `value` is configured; returns it. */
export function need<T>(value: T | null, reason: string): T {
  test.skip(value === null, reason);
  return value as T;
}

export interface ApiResult {
  readonly status: number;
  readonly body: Record<string, unknown>;
  readonly headers: Record<string, string>;
}

export interface Resource {
  readonly id: string;
  readonly type: string;
  readonly attributes: Record<string, unknown>;
  readonly relationships?: Record<string, { data?: unknown }>;
}

export interface ApiError {
  readonly code?: string;
  readonly detail?: string;
  readonly source?: { pointer?: string };
  readonly meta?: Record<string, unknown>;
}

export type Json = Record<string, unknown>;

export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

const JSON_API = 'application/vnd.api+json';

/** One HTTP call to tenant A's API; asserts nothing. Every bearer token is a run secret. */
export async function call(
  request: APIRequestContext,
  client: Client,
  method: 'GET' | 'POST' | 'PATCH' | 'DELETE',
  path: string,
  body?: unknown,
): Promise<ApiResult> {
  if (client.base === '' || client.token === '') {
    throw new Error(`${client.label}: API_BASE_URL and API_TOKEN are required (see README.md)`);
  }
  const headers: Record<string, string> = { Accept: JSON_API };
  if (client.token !== null) headers.Authorization = `Bearer ${registerSecret(client.token)}`;
  if (body !== undefined) headers['Content-Type'] = JSON_API;
  const response = await request.fetch(`${client.base}${path}`, {
    method,
    headers,
    data: body === undefined ? undefined : JSON.stringify(body),
    failOnStatusCode: false,
    maxRedirects: 0,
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
  return { status: response.status(), body: isRecord(parsed) ? parsed : { value: parsed }, headers: response.headers() };
}

/** POST a JSON:API resource of `type` to `path`. */
export function create(
  request: APIRequestContext,
  client: Client,
  path: string,
  type: string,
  attributes: Json,
  relationships?: Json,
): Promise<ApiResult> {
  const data: Json = { type, attributes };
  if (relationships !== undefined) data.relationships = relationships;
  return call(request, client, 'POST', path, { data });
}

/** PATCH a JSON:API resource. */
export function update(
  request: APIRequestContext,
  client: Client,
  path: string,
  type: string,
  id: string,
  attributes: Json,
): Promise<ApiResult> {
  return call(request, client, 'PATCH', path, { data: { type, id, attributes } });
}

export function show(result: ApiResult): string {
  return `${result.status} ${JSON.stringify(result.body)}`;
}

export function resourceOf(result: ApiResult): Resource {
  const data = result.body.data;
  if (!isRecord(data) || typeof data.id !== 'string') throw new Error(`expected one resource, got ${show(result)}`);
  return {
    id: data.id,
    type: String(data.type),
    attributes: isRecord(data.attributes) ? data.attributes : {},
    relationships: isRecord(data.relationships) ? (data.relationships as Resource['relationships']) : undefined,
  };
}

export function resourcesOf(result: ApiResult): Resource[] {
  const data = result.body.data;
  if (!Array.isArray(data)) throw new Error(`expected a resource list, got ${show(result)}`);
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

/** Asserts the status and that some error carries `code`; returns it. */
export function expectError(result: ApiResult, status: number, code: string): ApiError {
  expect(result.status, show(result)).toBe(status);
  const match = errorsOf(result).find((error) => error.code === code);
  expect(match, `${code} in ${show(result)}`).toBeDefined();
  return match as ApiError;
}

/** The id of a related resource, or null. */
export function relatedId(resource: Resource, name: string): string | null {
  const related = resource.relationships?.[name];
  const data = isRecord(related) ? related.data : null;
  return isRecord(data) && typeof data.id === 'string' ? data.id : null;
}

export async function sleep(ms: number): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, ms));
}

/** Reads until `accept` holds or `timeoutMs` passes; returns the last read. The caller asserts. */
export async function until<T>(read: () => Promise<T>, accept: (value: T) => boolean, timeoutMs: number): Promise<T> {
  const deadline = Date.now() + timeoutMs;
  let last = await read();
  while (!accept(last) && Date.now() < deadline) {
    await sleep(250);
    last = await read();
  }
  return last;
}

/** A name no other case or run uses: lower case, a prefix, then a random suffix. */
export function uniqueName(prefix: string): string {
  return `${prefix}_${Date.now().toString(36)}${Math.random().toString(36).slice(2, 7)}`;
}

/** The caller's own user id, from `GET /api/me`. */
export async function meId(request: APIRequestContext, client: Client): Promise<string> {
  const me = await call(request, client, 'GET', '/api/me');
  expect(me.status, show(me)).toBe(200);
  return resourceOf(me).id;
}
