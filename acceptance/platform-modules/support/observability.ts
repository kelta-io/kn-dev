/**
 * Helpers for kn-observability's cases (spec p5/17). Not a test file.
 *
 * The module's routes are module routes of a distribution platform module (spec p5/17 C13, C20):
 * `<API_BASE_URL>/modules/kn-observability/{requests,requests/{traceId},logs}`, JSON:API, for every
 * tenant without an install. Telemetry reaches the backends after the services' export batch and
 * the backends' ingestion, so a case that looks for its own request polls (TELEMETRY_WAIT_MS).
 *
 * A case finds its own request by the `X-Request-Id` the edge answered with (spec p1/08 C4): the
 * edge sets it on every response and stamps it on the entry span as `kn.request.id` (spec p5/17 C2).
 *
 * Environment, besides support/api.ts's and support/browser.ts's:
 *   TENANT_B_BASE_URL  optional. Same as API_BASE_URL for a second tenant B, and a System
 *   TENANT_B_TOKEN     Administrator of it; the cross-tenant cases skip without both.
 *   PLATFORM_BASE_URL  optional. Base URL up to "/api" for a platform admin (a signed-in user with
 *   PLATFORM_TOKEN     an effective platform-admin grant, not a PAT); the backend case skips without
 *                      both.
 */
import { expect, type APIRequestContext } from '@playwright/test';

import { admin, call, errorsOf, isRecord, resourcesOf, show, until, type ApiError, type ApiResult, type Client, type Resource } from './api';

function optional(name: string): string | null {
  const value = process.env[name];
  return value === undefined || value.trim() === '' ? null : value.trim();
}

/** Tenant A with no token: the edge answers it. */
export const anonymous: Client = { label: 'anonymous', base: admin.base, token: null };

/** Tenant B's admin (TENANT_B_*), or null. */
export const tenantB: Client | null =
  optional('TENANT_B_BASE_URL') === null || optional('TENANT_B_TOKEN') === null
    ? null
    : { label: 'tenant B admin', base: (optional('TENANT_B_BASE_URL') ?? '').replace(/\/+$/, ''), token: optional('TENANT_B_TOKEN') };

/** The platform admin (PLATFORM_*), or null. */
export const platformAdmin: Client | null =
  optional('PLATFORM_BASE_URL') === null || optional('PLATFORM_TOKEN') === null
    ? null
    : { label: 'platform admin', base: (optional('PLATFORM_BASE_URL') ?? '').replace(/\/+$/, ''), token: optional('PLATFORM_TOKEN') };

/** True when support/browser.ts's variables are set. */
export function browserConfigured(): boolean {
  return ['UI_BASE_URL', 'UI_TENANT_SLUG', 'UI_USERNAME', 'UI_PASSWORD'].every((name) => optional(name) !== null);
}

/** The module's base path below a tenant's API_BASE_URL. */
export const MODULE = '/modules/kn-observability';

/** How long a case waits for its own request's telemetry to be readable. */
export const TELEMETRY_WAIT_MS = 90_000;

/** The default `observability.traces.exposed-attributes` (spec p5/17 C19). */
export const DEFAULT_EXPOSED_SPAN_ATTRIBUTES = [
  'http.request.method',
  'http.route',
  'http.response.status_code',
  'url.path',
  'kn.route',
  'kn.module',
  'kn.request.id',
  'error.type',
  'otel.status_description',
];

export const TRACE_ID = /^[0-9a-f]{32}$/;

/** One query string from `params` (already-decoded names and values), with a leading `?`. */
export function query(params: Record<string, string | number>): string {
  const entries = Object.entries(params);
  if (entries.length === 0) return '';
  return `?${entries.map(([name, value]) => `${encodeURIComponent(name)}=${encodeURIComponent(String(value))}`).join('&')}`;
}

/** Makes one API request as `client`; returns its answer and the request id the edge answered with. */
export async function traced(
  request: APIRequestContext,
  client: Client,
  path: string,
): Promise<{ result: ApiResult; requestId: string }> {
  const result = await call(request, client, 'GET', path);
  const requestId = result.headers['x-request-id'];
  expect(requestId, `X-Request-Id on ${show(result)}`).toMatch(/^[A-Za-z0-9._-]{1,64}$/);
  return { result, requestId };
}

/** `GET …/requests` with `params`. */
export function listRequests(request: APIRequestContext, client: Client, params: Record<string, string | number> = {}): Promise<ApiResult> {
  return call(request, client, 'GET', `${MODULE}/requests${query(params)}`);
}

/** `GET …/requests/{traceId}`. */
export function requestDetail(request: APIRequestContext, client: Client, traceId: string): Promise<ApiResult> {
  return call(request, client, 'GET', `${MODULE}/requests/${encodeURIComponent(traceId)}`);
}

/** `GET …/logs` with `params`. */
export function listLogs(request: APIRequestContext, client: Client, params: Record<string, string | number> = {}): Promise<ApiResult> {
  return call(request, client, 'GET', `${MODULE}/logs${query(params)}`);
}

/** Polls `client`'s request log until the request `requestId` is listed; asserts it is, and returns its row. */
export async function waitForRequest(request: APIRequestContext, client: Client, requestId: string): Promise<Resource> {
  const last = await until(
    () => listRequests(request, client, { 'filter[requestId]': requestId }),
    (result) => result.status === 200 && resourcesOf(result).length > 0,
    TELEMETRY_WAIT_MS,
  );
  expect(last.status, show(last)).toBe(200);
  const rows = resourcesOf(last);
  expect(rows, `request ${requestId} in ${client.label}'s request log: ${show(last)}`).toHaveLength(1);
  return rows[0];
}

/** Polls `client`'s logs until the trace `traceId` has a line; asserts it has, and returns the lines. */
export async function waitForLogs(request: APIRequestContext, client: Client, traceId: string): Promise<Resource[]> {
  const last = await until(
    () => listLogs(request, client, { 'filter[traceId]': traceId }),
    (result) => result.status === 200 && resourcesOf(result).length > 0,
    TELEMETRY_WAIT_MS,
  );
  expect(last.status, show(last)).toBe(200);
  const lines = resourcesOf(last);
  expect(lines.length, `log lines of ${traceId} in ${client.label}'s logs: ${show(last)}`).toBeGreaterThan(0);
  return lines;
}

/** Asserts the status and that some error carries `code` at the query parameter `parameter`. */
export function expectParameterError(result: ApiResult, status: number, code: string, parameter: string): ApiError {
  expect(result.status, show(result)).toBe(status);
  const match = errorsOf(result).find((error) => error.code === code && error.source?.parameter === parameter);
  expect(match, `${code} at ${parameter} in ${show(result)}`).toBeDefined();
  return match as ApiError;
}

/** A random trace id: 32 lower-case hexadecimal digits, not all zeros. */
export function randomTraceId(): string {
  let id = '';
  while (id.length < 32) id += Math.floor(Math.random() * 16).toString(16);
  return id === '0'.repeat(32) ? `1${id.slice(1)}` : id;
}

/** The `spans` attribute of a detail: each span as a record. */
export function spansOf(detail: Resource): Record<string, unknown>[] {
  const spans = detail.attributes.spans;
  expect(Array.isArray(spans), `spans in ${JSON.stringify(detail)}`).toBe(true);
  return (spans as unknown[]).filter(isRecord);
}

/** The platform-scope value stored for `key`: its id, or null (as acceptance/automation's retention helpers). */
async function storedPlatformValue(request: APIRequestContext, client: Client, key: string): Promise<string | null> {
  const result = await call(request, client, 'GET', `/api/admin/setting-values?filter%5Bkey%5D=${encodeURIComponent(key)}`);
  expect(result.status, show(result)).toBe(200);
  const row = resourcesOf(result).find((item) => item.attributes.key === key && item.attributes.scope === 'platform');
  return row === undefined ? null : row.id;
}

/** The platform value stored for `key` as the platform admin, or undefined when none is stored. */
export async function platformValue(request: APIRequestContext, client: Client, key: string): Promise<unknown> {
  const id = await storedPlatformValue(request, client, key);
  if (id === null) return undefined;
  const result = await call(request, client, 'GET', `/api/admin/setting-values/${encodeURIComponent(id)}`);
  expect(result.status, show(result)).toBe(200);
  const data = result.body.data;
  return isRecord(data) && isRecord(data.attributes) ? data.attributes.value : undefined;
}

/** Stores `value` for `key` at platform scope as the platform admin (PATCH by id, else POST); asserts success. */
export async function writePlatformSetting(request: APIRequestContext, client: Client, key: string, value: unknown): Promise<void> {
  const id = await storedPlatformValue(request, client, key);
  const result =
    id !== null
      ? await call(request, client, 'PATCH', `/api/admin/setting-values/${encodeURIComponent(id)}`, {
          data: { type: 'setting-values', id, attributes: { value } },
        })
      : await call(request, client, 'POST', '/api/admin/setting-values', {
          data: { type: 'setting-values', attributes: { key, scope: 'platform', value } },
        });
  expect([200, 201], show(result)).toContain(result.status);
}

/** Removes the platform value of `key`, if one is stored; asserts 204. */
export async function removePlatformSetting(request: APIRequestContext, client: Client, key: string): Promise<void> {
  const id = await storedPlatformValue(request, client, key);
  if (id === null) return;
  const removed = await call(request, client, 'DELETE', `/api/admin/setting-values/${encodeURIComponent(id)}`);
  expect(removed.status, show(removed)).toBe(204);
}
