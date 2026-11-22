/**
 * Shared environment and helpers for the platform-modules specs in ../tests (Phase 5: kn-dev
 * specs/p5/README.md, slices 12–18). Not a test file.
 *
 * Kelta Next only. Every route under `/api` is JSON:API (spec p2/40): requests and answers are
 * `application/vnd.api+json`. The public mail routes of spec p5/13 (`/{slug}/notify/…`) are not, and
 * are called with `raw`.
 *
 * Status (2026-11-14): written with spec p5/12. Every case is declared with `forSlice('p5/NN')`
 * and skips until its slice lands.
 *
 * Environment:
 *   API_BASE_URL          required once the slices land. Base URL up to, not including, "/api",
 *                         for tenant A: through the edge "<edge>/<tenant A slug>".
 *   API_TOKEN             required once the slices land. Bearer token of a tenant A user on the
 *                         System Administrator profile, without the platform-admin grant.
 *   MEMBER_TOKEN          optional. Bearer token of a tenant A user on the Standard User profile.
 *                         The member cases skip without it.
 *   TENANT_B_BASE_URL     optional. Same as API_BASE_URL for a second tenant B, and a System
 *   TENANT_B_TOKEN        Administrator of it; the cross-tenant cases skip without both.
 *   API_PAT               optional. A personal access token of the API_TOKEN user. The PAT cases
 *                         skip without it.
 *   RELAY_TENANT_BASE_URL required by the tenant relay cases (spec p5/12). Same as API_BASE_URL
 *   RELAY_TENANT_TOKEN    for a tenant no other case writes (the gate's `gate-relay`), and a
 *                         System Administrator of it. The relay cases change its relay settings.
 *   KN_PHASE, KN_SLICES   as in ./slices.ts.
 */
import { expect, test, type APIRequestContext } from '@playwright/test';

import { registerSecret } from './run-secrets';

export function optional(name: string): string | null {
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
export const member: Client | null =
  optional('MEMBER_TOKEN') === null ? null : { label: 'tenant A member', base: apiBase, token: optional('MEMBER_TOKEN') };
/** Tenant A with no token: the edge answers it. */
export const anonymous: Client = { label: 'anonymous', base: apiBase, token: null };

/** Tenant B's admin (TENANT_B_*), or null. */
export const tenantB: Client | null =
  optional('TENANT_B_BASE_URL') === null || optional('TENANT_B_TOKEN') === null
    ? null
    : { label: 'tenant B admin', base: trimBase(optional('TENANT_B_BASE_URL') ?? ''), token: optional('TENANT_B_TOKEN') };

export const pat: Client | null =
  optional('API_PAT') === null ? null : { label: 'tenant A admin PAT', base: apiBase, token: optional('API_PAT') };

/** The relay tenant's admin (RELAY_TENANT_*); the relay cases fail without it, never skip. */
export function relayAdmin(): Client {
  const base = optional('RELAY_TENANT_BASE_URL');
  const token = optional('RELAY_TENANT_TOKEN');
  if (base === null || token === null) {
    throw new Error('RELAY_TENANT_BASE_URL and RELAY_TENANT_TOKEN are required for the tenant relay cases (see README.md)');
  }
  return { label: 'relay tenant admin', base: trimBase(base), token };
}

/** Skips the current case unless `client` is configured; returns it. */
export function need(client: Client | null, reason: string): Client {
  test.skip(client === null, reason);
  return client as Client;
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
  readonly meta?: Record<string, unknown>;
}

export interface ApiError {
  readonly status?: string;
  readonly code?: string;
  readonly detail?: string;
  readonly source?: { pointer?: string; parameter?: string };
  readonly meta?: Record<string, unknown>;
}

export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

type Method = 'GET' | 'POST' | 'PATCH' | 'DELETE';

const JSON_API = 'application/vnd.api+json';

/** One HTTP call; asserts nothing. */
export async function call(
  request: APIRequestContext,
  client: Client,
  method: Method,
  path: string,
  body?: unknown,
): Promise<ApiResult> {
  if (client.base === '' || client.token === '') {
    throw new Error(`${client.label}: API_BASE_URL and API_TOKEN are required (see README.md)`);
  }
  const headers: Record<string, string> = { Accept: JSON_API };
  // Every bearer token a case sends is in the run's secret inventory (support/run-secrets.ts).
  if (client.token !== null) headers.Authorization = `Bearer ${registerSecret(client.token)}`;
  if (body !== undefined) headers['Content-Type'] = JSON_API;
  const response = await request.fetch(`${client.base}${path}`, {
    method,
    headers,
    data: body === undefined ? undefined : JSON.stringify(body),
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
  return { status: response.status(), body: isRecord(parsed) ? parsed : { value: parsed }, headers: response.headers() };
}

/**
 * Sends `send` again while it answers `503` with `Retry-After`, after that delay (250 ms to 5 s),
 * for up to `windowMs` from the first refusal; answers the last result. A `503` with `Retry-After`
 * is the platform refusing an attempt while a replica converges after a config change (core's
 * `DATABASE_BUSY` "Authorization is converging"): the attempt changed nothing. The fixtures retry
 * it the same way (#433). Only for a case that does not expect a `503`.
 */
export async function whileBusy(send: () => Promise<ApiResult>, windowMs = 30_000): Promise<ApiResult> {
  let result = await send();
  const deadline = Date.now() + windowMs;
  while (result.status === 503 && result.headers['retry-after'] !== undefined && Date.now() < deadline) {
    const seconds = Number(result.headers['retry-after']);
    await sleep(Number.isFinite(seconds) && seconds > 0 ? Math.min(seconds * 1000, 5_000) : 250);
    result = await send();
  }
  return result;
}

export interface RawResult {
  readonly status: number;
  readonly text: string;
  readonly headers: Record<string, string>;
}

/**
 * One call without a credential to `url` (an absolute URL, or a path below `base`), with the
 * given headers and body bytes, as a mail client or Amazon SNS sends it; asserts nothing.
 */
export async function raw(
  request: APIRequestContext,
  method: 'GET' | 'HEAD' | 'POST',
  url: string,
  options: { readonly headers?: Record<string, string>; readonly body?: string | Buffer; readonly base?: string } = {},
): Promise<RawResult> {
  const absolute = /^https?:\/\//.test(url) ? url : `${options.base ?? apiBase}${url}`;
  const response = await request.fetch(absolute, {
    method,
    headers: options.headers ?? {},
    data: options.body,
    failOnStatusCode: false,
    maxRedirects: 0,
  });
  return { status: response.status(), text: method === 'HEAD' ? '' : await response.text(), headers: response.headers() };
}

export function show(result: ApiResult): string {
  return `${result.status} ${JSON.stringify(result.body)}`;
}

export function resourceOf(result: ApiResult): Resource {
  const data = result.body.data;
  if (!isRecord(data) || typeof data.id !== 'string') {
    throw new Error(`expected one resource, got ${show(result)}`);
  }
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

/** Asserts the status and that some error carries `code` (and `pointer`, when given); returns it. */
export function expectError(result: ApiResult, status: number, code: string, pointer?: string): ApiError {
  expect(result.status, show(result)).toBe(status);
  const match = errorsOf(result).find(
    (error) => error.code === code && (pointer === undefined || error.source?.pointer === pointer),
  );
  expect(match, `${code}${pointer === undefined ? '' : ` at ${pointer}`} in ${show(result)}`).toBeDefined();
  return match as ApiError;
}

/** POST a JSON:API resource of `type` to `path`. */
export function create(
  request: APIRequestContext,
  client: Client,
  path: string,
  type: string,
  attributes: Record<string, unknown>,
  relationships?: Record<string, unknown>,
): Promise<ApiResult> {
  const data: Record<string, unknown> = { type, attributes };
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
  attributes: Record<string, unknown>,
): Promise<ApiResult> {
  return call(request, client, 'PATCH', path, { data: { type, id, attributes } });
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

// ---------------------------------------------------------------------------------------------
// Tenant settings (spec p2/40 → Settings: `setting-values` under `/api/admin/setting-values`).
// ---------------------------------------------------------------------------------------------

const VALUES = '/api/admin/setting-values';

/** The id of `key`'s stored tenant value, or null. */
async function storedId(request: APIRequestContext, client: Client, key: string): Promise<string | null> {
  const result = await call(request, client, 'GET', `${VALUES}?filter%5Bkey%5D=${encodeURIComponent(key)}&filter%5Bscope%5D=tenant`);
  if (result.status !== 200) return null;
  return resourcesOf(result).find((row) => row.attributes.key === key && row.attributes.scope === 'tenant')?.id ?? null;
}

/** Writes `key`'s tenant value (PATCH the stored one, else POST); asserts nothing. */
export async function writeTenantValue(
  request: APIRequestContext,
  client: Client,
  key: string,
  value: unknown,
): Promise<ApiResult> {
  const id = await storedId(request, client, key);
  if (id !== null) {
    return call(request, client, 'PATCH', `${VALUES}/${id}`, { data: { type: 'setting-values', id, attributes: { value } } });
  }
  return create(request, client, VALUES, 'setting-values', { scope: 'tenant', key, value });
}

/** Writes `key`'s tenant value and expects it stored. */
export async function setTenantValue(request: APIRequestContext, client: Client, key: string, value: unknown): Promise<void> {
  const result = await writeTenantValue(request, client, key, value);
  expect([200, 201], `${client.label} write ${key}: ${show(result)}`).toContain(result.status);
}

/** Removes `key`'s tenant value, if one is stored (the default holds again). */
export async function clearTenantValue(request: APIRequestContext, client: Client, key: string): Promise<void> {
  const id = await storedId(request, client, key);
  if (id === null) return;
  const removed = await call(request, client, 'DELETE', `${VALUES}/${id}`);
  expect(removed.status, `${client.label} DELETE ${key}: ${show(removed)}`).toBe(204);
}
