/**
 * Environment and HTTP helpers of the config suite (kn-dev specs p2/31, p2/36, p2/37). Not a test
 * file. Draft: the routes these helpers call are not built, and no case here is evidence of
 * anything until its slice lands.
 *
 * Environment:
 *   API_BASE_URL     required. Base URL up to, not including, "/api": "<edge>/<tenant slug>".
 *   API_TOKEN        required. Signed-in access token of a user of that tenant on System Administrator.
 *   MEMBER_TOKEN     optional. Token of a Standard User of that tenant.
 *   PAT_TOKEN        optional. A personal access token of the System Administrator.
 *   EMPTY_BASE_URL   required by the round trip and the sample case: a second tenant that holds
 *   EMPTY_TOKEN      only what provisioning gave it, and its System Administrator's token.
 *   PLATFORM_TOKEN   required by the break-glass case: a platform admin's token.
 *   KN_CONFIG_BIN    required by the CLI cases: the candidate `kn` binary. Never a command string.
 *   KN_SAMPLE_BUNDLE required by the sample case: a packed `*.kn-bundle.tgz` from kn-dev `samples/`.
 *   KN_PHASE, KN_SLICES  what the stack has built (./slices.ts).
 *
 * Cases create user collections named `acc_cfg_…` and delete them. Use a stack nothing else
 * depends on.
 */
import { expect, type APIRequestContext } from '@playwright/test';
import { requestError } from '../../support/credential-results';

function optional(name: string): string | null {
  const value = process.env[name];
  return value === undefined || value.trim() === '' ? null : value.trim();
}

export interface Client {
  readonly label: string;
  readonly base: string;
  readonly token: string | null;
}

const trim = (url: string | null) => (url ?? '').replace(/\/+$/, '');
const base = trim(optional('API_BASE_URL'));
export const admin: Client = { label: 'tenant admin', base, token: optional('API_TOKEN') };
export const anonymous: Client = { label: 'anonymous', base, token: null };
const memberToken = optional('MEMBER_TOKEN');
export const member: Client | null = memberToken === null ? null : { label: 'Standard User', base, token: memberToken };
const patToken = optional('PAT_TOKEN');
export const patClient: Client | null = patToken === null ? null : { label: 'PAT', base, token: patToken };
const emptyToken = optional('EMPTY_TOKEN');
export const emptyTenant: Client | null =
  emptyToken === null ? null : { label: 'empty tenant admin', base: trim(optional('EMPTY_BASE_URL')), token: emptyToken };
const platformToken = optional('PLATFORM_TOKEN');
export const platformAdmin: Client | null =
  platformToken === null ? null : { label: 'platform admin', base, token: platformToken };

export interface ApiResult {
  readonly status: number;
  readonly headers: Record<string, string>;
  readonly text: string;
  readonly body: Record<string, unknown>;
}

export interface ApiError {
  readonly code?: string;
  readonly detail?: string;
  readonly source?: { readonly pointer?: string };
  readonly meta?: Record<string, unknown>;
}

export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

/** How long a `503` is retried: a replica converging after a metadata change settles well inside it. */
const CONVERGE_MS = 15_000;

/**
 * One call; a JSON:API body is sent as `application/vnd.api+json`. A `503` is the platform refusing
 * the attempt while a replica converges after a config change (the edge's tenant policy snapshot is
 * behind, or the attempt rolled back, `DATABASE_BUSY` among them), and asking for a retry: it is
 * retried after its `Retry-After` for up to CONVERGE_MS from the first refusal, then returned. The
 * window starts at the refusal, not the call: an apply whose DDL waited on a lock longer than the
 * window before `DATABASE_BUSY` still gets its retry. No case of this suite expects a `503`.
 */
export async function call(
  request: APIRequestContext,
  method: 'GET' | 'POST' | 'PATCH' | 'DELETE',
  path: string,
  body?: unknown,
  client: Client = admin,
): Promise<ApiResult> {
  let result = await callOnce(request, method, path, body, client);
  const deadline = Date.now() + CONVERGE_MS;
  while (result.status === 503 && Date.now() < deadline) {
    await new Promise((resolve) => setTimeout(resolve, retryDelay(result)));
    result = await callOnce(request, method, path, body, client);
  }
  return result;
}

/** A refusal's `Retry-After` (delta seconds) in milliseconds, between 250 ms and 5 s. */
function retryDelay(result: ApiResult): number {
  const seconds = Number(result.headers['retry-after']);
  return Number.isFinite(seconds) && seconds > 0 ? Math.min(seconds * 1000, 5_000) : 250;
}

async function callOnce(
  request: APIRequestContext,
  method: 'GET' | 'POST' | 'PATCH' | 'DELETE',
  path: string,
  body: unknown,
  client: Client,
): Promise<ApiResult> {
  if (client.base === '') throw new Error('API_BASE_URL is required (see ../README.md)');
  const headers: Record<string, string> = { Accept: 'application/vnd.api+json' };
  if (client.token !== null) headers.Authorization = `Bearer ${client.token}`;
  if (body !== undefined) headers['Content-Type'] = 'application/vnd.api+json';
  const response = await request
    .fetch(`${client.base}${path}`, {
      method,
      headers,
      data: body === undefined ? undefined : JSON.stringify(body),
      failOnStatusCode: false,
    })
    .catch((error: unknown) => {
      throw requestError(error);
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

/** Status and error codes only: a response may hold configuration. */
export function show(result: ApiResult): string {
  const codes = Array.isArray(result.body.errors) ? result.body.errors.filter(isRecord).map((e) => e.code) : [];
  return `${result.status} ${codes.join(',')}`;
}

export function attributesOf(result: ApiResult): Record<string, unknown> {
  const data = result.body.data;
  if (!isRecord(data) || !isRecord(data.attributes)) throw new Error(`expected one resource: ${show(result)}`);
  return data.attributes;
}

/** The id of the first resource of a list or the one resource of a document. */
export function resourceId(result: ApiResult): string {
  const data = Array.isArray(result.body.data) ? result.body.data[0] : result.body.data;
  if (!isRecord(data) || typeof data.id !== 'string') throw new Error(`expected a resource: ${show(result)}`);
  return data.id;
}

/** The one error with `code`. */
export function errorWithCode(result: ApiResult, status: number, code: string): ApiError {
  expect(result.status, show(result)).toBe(status);
  const errors = Array.isArray(result.body.errors) ? (result.body.errors.filter(isRecord) as ApiError[]) : [];
  const match = errors.find((error) => error.code === code);
  expect(match, `${code} in ${show(result)}`).toBeDefined();
  return match as ApiError;
}

/** A name no other run uses: lower-case letters, digits and `_`, starting with a letter. */
export function uniqueName(prefix = 'acc_cfg'): string {
  return `${prefix}_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 6)}`;
}
