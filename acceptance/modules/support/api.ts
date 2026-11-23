/**
 * Shared environment and helpers for the module-host specs in ../tests (Phase 4: kn-dev
 * specs/p4/README.md). Not a test file.
 *
 * Kelta Next only. Every route is JSON:API (spec p2/40): requests and answers are
 * `application/vnd.api+json`.
 *
 * Status (2026-11-11): the suite's scaffold. Every case is declared with `forSlice('p4/NN')` and
 * skips until its slice lands.
 *
 * Environment:
 *   API_BASE_URL       required once the slices land. Base URL up to, not including, "/api", for
 *                      tenant A: through the edge "<edge>/<tenant A slug>".
 *   API_TOKEN          required once the slices land. Bearer token of a tenant A user on the System
 *                      Administrator profile, without the platform-admin grant.
 *   MEMBER_TOKEN       optional. Bearer token of a tenant A user on the Standard User profile. The
 *                      member cases skip without it.
 *   TENANT_B_BASE_URL  optional. Same as API_BASE_URL for a second tenant B; the cross-tenant
 *   TENANT_B_TOKEN     cases skip without both. TENANT_B_TOKEN is a tenant B admin.
 *   PLATFORM_BASE_URL  optional. Base URL up to "/api" for a platform admin (a signed-in user with
 *   PLATFORM_TOKEN     an effective platform-admin grant, not a PAT); the platform registry cases
 *                      skip without both.
 *   KN_PHASE, KN_SLICES  as in ./slices.ts.
 *   MODULE_FIXTURE_*   as in ./module-fixture.mjs.
 */
import { expect, test, type APIRequestContext } from '@playwright/test';

import { registerSecret } from './run-secrets';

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
export const tenantB: Client | null =
  optional('TENANT_B_BASE_URL') === null || optional('TENANT_B_TOKEN') === null
    ? null
    : { label: 'tenant B admin', base: trimBase(optional('TENANT_B_BASE_URL') ?? ''), token: optional('TENANT_B_TOKEN') };

export const platformAdmin: Client | null =
  optional('PLATFORM_BASE_URL') === null || optional('PLATFORM_TOKEN') === null
    ? null
    : { label: 'platform admin', base: trimBase(optional('PLATFORM_BASE_URL') ?? ''), token: optional('PLATFORM_TOKEN') };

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

/**
 * Sends `send` again while it answers `503` with `Retry-After`, after that delay (250 ms to 5 s),
 * for up to `windowMs` from the first refusal; answers the last result. A `503` with `Retry-After`
 * is the platform refusing an attempt while it converges (core's `DATABASE_BUSY`): the attempt
 * changed nothing. platform-modules' `whileBusy` and the fixtures (#433) retry it the same way.
 * Only for a call a case does not expect to answer `503`.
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
