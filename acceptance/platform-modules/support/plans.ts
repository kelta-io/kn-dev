/**
 * Operation plans (kn-dev spec p8/06 R9–R15, kn-protocol `openapi/core/operation-plans.yaml`) and
 * kn-identity's routes on tenant A's issuer. Not a test file.
 *
 * A person carries out a plan by sending the plan's request on their own session with the header
 * `Kn-Operation-Plan: <id>` (R12), which is what `kelta approve <id>` sends after its typed
 * confirmation (R13; the CLI's own steps are kn-cli unit tests, since it refuses to run without a
 * terminal). `OPERATIONS` is the request each case carries out, as kn-protocol's
 * `generated/agent-tools.json` lists it: the CLI builds it from its own copy, never from the row.
 *
 * Environment: `API_BASE_URL` (`<edge origin>/<slug>`) and `OIDC_ISSUER_BASE` (the stack's
 * `KELTA_AUTH_ISSUER_URI`; tenant A's issuer is `<OIDC_ISSUER_BASE>/<slug>`).
 */
import { expect, type APIRequestContext } from '@playwright/test';

import { isRecord, optional, resourceOf, show, until, type ApiResult, type Client, type Resource } from './api';
import { registerSecret } from './run-secrets';
import { documentOf, type ToolResult } from './mcp';
import { storedId } from '../../support/wire';

export const PLAN_HEADER = 'Kn-Operation-Plan';
export const PLANS = '/api/operation-plans';

type Method = 'GET' | 'POST' | 'PATCH' | 'DELETE';

/** Where each operation a case carries out is served (`agent-tools.json`'s `server`, `method`, `path`). */
export const OPERATIONS = {
  requestUserInvitation: { server: 'issuer', method: 'POST', path: '/user-invitations' },
  revokeConnectedAppGrant: { server: 'issuer', method: 'DELETE', path: '/connected-app-grants/{id}' },
  startSearchReindex: { server: 'api', method: 'POST', path: '/api/admin/search-reindexes' },
  applyConfigTree: { server: 'api', method: 'POST', path: '/api/admin/config/applies' },
  applyTenantModulePlan: { server: 'api', method: 'POST', path: '/api/tenant-module-applies' },
  createReportSchedule: { server: 'api', method: 'POST', path: '/api/report-schedules' },
  refreshSandbox: { server: 'api', method: 'POST', path: '/api/admin/sandboxes/{id}/refreshes' },
} as const satisfies Record<string, { server: 'api' | 'issuer'; method: Method; path: string }>;

export type Operation = keyof typeof OPERATIONS;

/** The slug of `client`'s base (`<origin>/<slug>`). */
export function slugOf(client: Client): string {
  const segments = new URL(client.base).pathname.split('/').filter((part) => part !== '');
  if (segments.length !== 1) throw new Error(`${client.label}: API_BASE_URL must be <origin>/<slug>`);
  return segments[0] as string;
}

/** `client`'s tenant issuer, `<OIDC_ISSUER_BASE>/<slug>`. */
export function issuerOf(client: Client): string {
  const base = optional('OIDC_ISSUER_BASE');
  if (base === null) throw new Error('OIDC_ISSUER_BASE is required for the kn-identity cases (see support/plans.ts)');
  return `${base.replace(/\/+$/, '')}/${slugOf(client)}`;
}

/** One JSON:API call to an absolute `url` with extra `headers`; asserts nothing. */
export async function send(
  request: APIRequestContext,
  client: Client,
  method: Method,
  url: string,
  body?: unknown,
  headers: Record<string, string> = {},
): Promise<ApiResult> {
  const all: Record<string, string> = { Accept: 'application/vnd.api+json', ...headers };
  if (client.token !== null && client.token !== '') all.Authorization = `Bearer ${registerSecret(client.token)}`;
  if (body !== undefined && body !== null) all['Content-Type'] = 'application/vnd.api+json';
  const response = await request.fetch(url, {
    method,
    headers: all,
    data: body === undefined || body === null ? undefined : JSON.stringify(body),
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

/** A call to `path` on `client`'s tenant issuer (kn-identity's routes, through the edge). */
export function identity(request: APIRequestContext, client: Client, method: Method, path: string, body?: unknown, headers: Record<string, string> = {}): Promise<ApiResult> {
  return send(request, client, method, `${issuerOf(client)}${path}`, body, headers);
}

/** The URL of `operation` with `parameters` substituted, for `client`'s tenant. */
export function operationUrl(client: Client, operation: Operation, parameters: Record<string, string> = {}): string {
  const entry = OPERATIONS[operation];
  const path = entry.path.replace(/\{([^}]+)\}/g, (_, name: string) => encodeURIComponent(parameters[name] ?? ''));
  return entry.server === 'issuer' ? `${issuerOf(client)}${path}` : `${client.base}${path}`;
}

/**
 * Sends `operation` as `person` with `body` and, unless `planId` is null, `Kn-Operation-Plan`:
 * what `kelta approve` sends. Asserts nothing.
 */
export function carryOut(
  request: APIRequestContext,
  person: Client,
  operation: Operation,
  planId: string | null,
  body: unknown,
  parameters: Record<string, string> = {},
): Promise<ApiResult> {
  const headers: Record<string, string> = planId === null ? {} : { [PLAN_HEADER]: planId };
  return send(request, person, OPERATIONS[operation].method, operationUrl(person, operation, parameters), body, headers);
}

/** `POST /api/operation-plans` as `client` (a person drafting for themself); asserts nothing. */
export function createPlan(request: APIRequestContext, client: Client, attributes: Record<string, unknown>): Promise<ApiResult> {
  return send(request, client, 'POST', `${client.base}${PLANS}`, { data: { type: 'operation-plans', attributes } });
}

/** Creates a plan as `client` and answers it; asserts `201 pending`. */
export async function drafted(request: APIRequestContext, client: Client, attributes: Record<string, unknown>): Promise<Resource> {
  const created = await createPlan(request, client, attributes);
  expect(created.status, show(created)).toBe(201);
  const plan = resourceOf(created);
  expect(plan.attributes.state, show(created)).toBe('pending');
  return plan;
}

/** The plan a `draft_*` tool created (its result is the plan document plus `approval`). */
export function planOfDraft(result: ToolResult): Resource {
  const document = documentOf(result);
  const data = document.data;
  expect(isRecord(data) && data.type === 'operation-plans', JSON.stringify(document)).toBe(true);
  const resource = data as Record<string, unknown>;
  return {
    id: String(resource.id),
    type: 'operation-plans',
    attributes: isRecord(resource.attributes) ? resource.attributes : {},
    relationships: isRecord(resource.relationships) ? (resource.relationships as Resource['relationships']) : undefined,
  };
}

/** `GET /api/operation-plans/{id}` as `client`; asserts `200`. */
export async function readPlan(request: APIRequestContext, client: Client, id: string): Promise<Resource> {
  const read = await send(request, client, 'GET', `${client.base}${PLANS}/${id}`);
  expect(read.status, show(read)).toBe(200);
  return resourceOf(read);
}

/** Reads the plan until its state is one of `states` (30 s; kn-identity reports its outcome after its commit). */
export async function planIn(request: APIRequestContext, client: Client, id: string, states: readonly string[]): Promise<Resource> {
  const last = await until(() => readPlan(request, client, id), (plan) => states.includes(String(plan.attributes.state)), 30_000);
  expect(states, JSON.stringify(last.attributes)).toContain(String(last.attributes.state));
  return last;
}

/** Withdraws a plan if it is still pending; any outcome is accepted (cleanup). */
export async function withdraw(request: APIRequestContext, client: Client, id: string | null): Promise<void> {
  if (id === null) return;
  await send(request, client, 'PATCH', `${client.base}${PLANS}/${id}`, { data: { type: 'operation-plans', id, attributes: { state: 'withdrawn' } } });
}

/** The caller's stored user id: plans, audit events and tokens name users by it, `/api/me` by its wire id. */
export async function storedUserIdOf(request: APIRequestContext, client: Client): Promise<string> {
  const me = await send(request, client, 'GET', `${client.base}/api/me`);
  expect(me.status, show(me)).toBe(200);
  return storedId('usr', resourceOf(me).id);
}

/** The `meta` of the error of `code` in `result`, after asserting `status`. */
export function errorMeta(result: ApiResult, status: number, code: string): Record<string, unknown> {
  expect(result.status, show(result)).toBe(status);
  const errors = Array.isArray(result.body.errors) ? result.body.errors.filter(isRecord) : [];
  const match = errors.find((error) => error.code === code);
  expect(match, `${code} in ${show(result)}`).toBeDefined();
  return isRecord(match?.meta) ? match.meta : {};
}

/** Asserts `409 PLAN_MISMATCH` with `meta.reason` `reason`. */
export function expectMismatch(result: ApiResult, reason: 'state' | 'session' | 'actor' | 'operation' | 'digest'): void {
  expect(errorMeta(result, 409, 'PLAN_MISMATCH').reason, show(result)).toBe(reason);
}
