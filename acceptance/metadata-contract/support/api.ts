/**
 * P2.08 — environment and HTTP helpers of the metadata-contract suite (kn-dev spec
 * specs/p2/08-config-schemas-graph.md → The metadata-contract suite). Not a test file.
 *
 * Kelta Next only: no case is `@contract` (the config read API and the reference guards are
 * outside the external contract). Every case iterates the config types the stack serves
 * (`GET /api/admin/config/types`); only the Phase 1 floor and the builders name a type.
 *
 * Environment:
 *   API_BASE_URL  required. Base URL up to, not including, "/api", for the suite's tenant: through
 *                 the edge "<edge>/<tenant slug>".
 *   API_TOKEN     required. Bearer token of a user of that tenant on the System Administrator
 *                 profile (VIEW_SETUP, CUSTOMIZE_APPLICATION).
 *   MEMBER_TOKEN  optional. Bearer token of a user of that tenant on Standard User (no
 *                 VIEW_SETUP). The 403 cases skip without it.
 *   KN_PHASE, KN_SLICES  what the stack has built: every describe takes `forSlice('p2/08')`
 *                 (./slices.ts), which tags its cases `@p2-08` and skips them with "runs when
 *                 p2/08 lands" until the stack has the slice.
 *
 * The suite creates user collections named `acc_p208_…` and deletes them, and may write one
 * tenant setting value (support/builders.ts) and delete it. Use a stack nothing else depends on.
 */
import { expect, type APIRequestContext } from '@playwright/test';

function optional(name: string): string | null {
  const value = process.env[name];
  return value === undefined || value.trim() === '' ? null : value.trim();
}

export interface Client {
  readonly label: string;
  readonly token: string | null;
}

const base = (optional('API_BASE_URL') ?? '').replace(/\/+$/, '');
export const admin: Client = { label: 'tenant admin', token: optional('API_TOKEN') };
const memberToken = optional('MEMBER_TOKEN');
export const member: Client | null = memberToken === null ? null : { label: 'Standard User', token: memberToken };

export interface ApiResult {
  readonly status: number;
  readonly headers: Record<string, string>;
  readonly text: string;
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
  readonly detail?: string;
  readonly source?: { readonly pointer?: string; readonly parameter?: string };
  readonly meta?: Record<string, unknown>;
}

export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

/** One call; a JSON:API body is sent as `application/vnd.api+json`. */
export async function call(
  request: APIRequestContext,
  method: 'GET' | 'POST' | 'PATCH' | 'DELETE',
  path: string,
  body?: unknown,
  client: Client = admin,
): Promise<ApiResult> {
  if (base === '') throw new Error('API_BASE_URL is required (see ../README.md)');
  const headers: Record<string, string> = { Accept: 'application/vnd.api+json, application/json' };
  if (client.token !== null) headers.Authorization = `Bearer ${client.token}`;
  if (body !== undefined) headers['Content-Type'] = 'application/vnd.api+json';
  const response = await request.fetch(`${base}${path}`, {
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
  return { status: response.status(), headers: response.headers(), text, body: isRecord(parsed) ? parsed : { value: parsed } };
}

export function show(result: ApiResult): string {
  return `${result.status} ${result.text.slice(0, 2000)}`;
}

function toResource(item: Record<string, unknown>): Resource {
  return { id: String(item.id), type: String(item.type), attributes: isRecord(item.attributes) ? item.attributes : {} };
}

export function resourceOf(result: ApiResult): Resource {
  const data = result.body.data;
  if (!isRecord(data)) throw new Error(`expected one resource: ${show(result)}`);
  return toResource(data);
}

export function resourcesOf(result: ApiResult): Resource[] {
  const data = result.body.data;
  if (!Array.isArray(data)) throw new Error(`expected a resource list: ${show(result)}`);
  return data.filter(isRecord).map(toResource);
}

export function errorsOf(result: ApiResult): ApiError[] {
  const errors = result.body.errors;
  return Array.isArray(errors) ? (errors.filter(isRecord) as ApiError[]) : [];
}

/** Expects `status` and one error with `code` (any code when undefined) at `pointer` or below it. */
export function expectErrorAt(result: ApiResult, status: number, pointer: string, code?: string): ApiError {
  expect(result.status, show(result)).toBe(status);
  const match = errorsOf(result).find(
    (error) =>
      (code === undefined || error.code === code) &&
      (error.source?.pointer === pointer || (error.source?.pointer ?? '').startsWith(`${pointer}/`)),
  );
  expect(match, `${code ?? 'an error'} at ${pointer} in ${show(result)}`).toBeDefined();
  return match as ApiError;
}

/** The one error with `code`. */
export function errorWithCode(result: ApiResult, status: number, code: string): ApiError {
  expect(result.status, show(result)).toBe(status);
  const match = errorsOf(result).find((error) => error.code === code);
  expect(match, `${code} in ${show(result)}`).toBeDefined();
  return match as ApiError;
}

/** A name no other run uses: lower-case letters, digits and `_`, starting with a letter. */
export function uniqueName(prefix = 'acc_p208'): string {
  return `${prefix}_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 6)}`;
}

/** Unicode code-point order (canonical serialization and every sorted list of spec p2/08). */
export function codePointCompare(a: string, b: string): number {
  const x = Array.from(a);
  const y = Array.from(b);
  for (let i = 0; i < Math.min(x.length, y.length); i++) {
    const d = (x[i].codePointAt(0) ?? 0) - (y[i].codePointAt(0) ?? 0);
    if (d !== 0) return d;
  }
  return x.length - y.length;
}
