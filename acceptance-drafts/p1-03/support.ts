/**
 * P1.03 — shared environment and helpers for the HTTP drafts in this folder
 * (spec: kn-dev/specs/p1/03-kernel-metadata.md). Not a test file.
 *
 * Status: not yet run.
 *
 * Environment:
 *   API_BASE_URL        required. Base URL up to, not including, "/api", for tenant A. Through
 *                       the gateway that is "<gateway>/<tenant slug>".
 *   API_TOKEN           required. Bearer token (access token or PAT) of a tenant A admin.
 *   TENANT_B_BASE_URL   optional. Same for a second tenant B; the cross-tenant cases skip
 *   TENANT_B_TOKEN      without both.
 *   STACK               "today" (default) or "kn". "kn" runs the new-stack-only cases.
 *   SHOW_TODAY          optional. "1" runs the new-stack-only cases on today's stack as well,
 *                       so their expected failures show. Never set it in CI.
 *   READY_TIMEOUT_MS    optional. How long to wait for a new field or table to be usable
 *                       (default 30000).
 */
import { expect, type APIRequestContext } from '@playwright/test';

export const STACK: 'today' | 'kn' = process.env.STACK === 'kn' ? 'kn' : 'today';
export const SHOW_TODAY = process.env.SHOW_TODAY === '1';
export const READY_TIMEOUT_MS = Number(process.env.READY_TIMEOUT_MS ?? '30000');

/** True when a new-stack-only case should run. */
export const RUN_KN_ONLY = STACK === 'kn' || SHOW_TODAY;

/** The system tenant that owns system definition rows (spec R33). */
export const SYSTEM_TENANT_ID = '00000000-0000-0000-0000-000000000001';

export interface Client {
  readonly label: string;
  readonly base: string;
  readonly token: string;
}

function required(name: string): string {
  const value = process.env[name];
  if (value === undefined || value.trim() === '') {
    throw new Error(`${name} is required (see README.md)`);
  }
  return value.trim().replace(/\/+$/, '');
}

export const tenantA: Client = { label: 'A', base: required('API_BASE_URL'), token: required('API_TOKEN') };

export const tenantB: Client | null =
  process.env.TENANT_B_BASE_URL && process.env.TENANT_B_TOKEN
    ? {
        label: 'B',
        base: process.env.TENANT_B_BASE_URL.trim().replace(/\/+$/, ''),
        token: process.env.TENANT_B_TOKEN.trim(),
      }
    : null;

/** Parses a comma-separated list from the environment, or returns the default. */
export function listFromEnv(name: string, fallback: readonly string[]): string[] {
  const raw = process.env[name];
  if (raw === undefined || raw.trim() === '') {
    return [...fallback];
  }
  return raw
    .split(',')
    .map((item) => item.trim())
    .filter((item) => item !== '');
}

/** Today's 95 system collections (spec Appendix A, rows 0–94). */
export const TODAY_SYSTEM_COLLECTIONS: readonly string[] = [
  'tenants', 'users', 'profiles', 'collections', 'fields', 'user-groups', 'group-memberships',
  'profile-system-permissions', 'profile-object-permissions', 'profile-field-permissions',
  'delegated-admin-scopes', 'page-layouts', 'layout-sections', 'layout-fields',
  'layout-related-lists', 'layout-assignments', 'layout-rules', 'list-views',
  'user-ui-preferences', 'ui-pages', 'ui-menus', 'ui-menu-items', 'ui-translations',
  'global-picklists', 'picklist-values', 'picklist-dependencies', 'record-types',
  'record-type-picklists', 'validation-rules', 'record-scripts', 'record-shares',
  'quick-actions', 'scripts', 'script-triggers', 'flows', 'approval-processes', 'approval-steps',
  'approval-instances', 'approval-step-instances', 'scheduled-jobs', 'email-templates',
  'campaigns', 'campaign-recipients', 'email-suppressions', 'chat-queues', 'chat-conversations',
  'chat-messages', 'chat-participants', 'mailboxes', 'mailbox-access', 'mailbox-threads',
  'mailbox-messages', 'mailbox-attachments', 'mailbox-inbound-events', 'mailbox-templates',
  'telehealth-availability', 'telehealth-appointments', 'video-sessions', 'telehealth-archives',
  'watch-targets', 'watches', 'analytics-events', 'wins', 'seo-pages', 'connected-apps',
  'connected-app-tokens', 'oidc-providers', 'saml-providers', 'credentials',
  'credential-oauth-tokens', 'api-specs', 'api-operations', 'reports', 'report-folders',
  'dashboards', 'dashboard-components', 'notes', 'attachments', 'bulk-jobs', 'packages',
  'package-items', 'migration-runs', 'security-audit-logs', 'setup-audit-entries',
  'field-history', 'record-versions', 'script-execution-logs', 'flow-executions',
  'job-execution-logs', 'bulk-job-results', 'email-logs', 'login-history',
  'collection-versions', 'field-versions', 'migration-steps',
];

/** What kn serves at the Phase 1 gate: the kernel plus the Phase 1 core-package files (spec Q2). */
export const KN_PHASE1_COLLECTIONS: readonly string[] = [
  'tenants', 'users', 'profiles', 'collections', 'fields', 'field-types',
  'migration-runs', 'migration-steps',
];

/** The Phase 1 basic field types (spec Terms, Q5). */
export const BASIC_FIELD_TYPES: readonly string[] = [
  'STRING', 'TEXT', 'INTEGER', 'LONG', 'DOUBLE', 'BOOLEAN', 'DATE', 'DATETIME', 'JSON',
  'LOOKUP', 'MASTER_DETAIL',
];

export interface ApiResult {
  readonly status: number;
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
  readonly title?: string;
  readonly detail?: string;
  readonly source?: { readonly pointer?: string };
  readonly meta?: Record<string, unknown>;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

/** One JSON:API call. The body, when given, is sent as `application/vnd.api+json`. */
export async function call(
  request: APIRequestContext,
  client: Client,
  method: 'GET' | 'POST' | 'PUT' | 'PATCH' | 'DELETE',
  path: string,
  body?: unknown,
): Promise<ApiResult> {
  const response = await request.fetch(`${client.base}${path}`, {
    method,
    headers: {
      Authorization: `Bearer ${client.token}`,
      Accept: 'application/vnd.api+json',
      ...(body === undefined ? {} : { 'Content-Type': 'application/vnd.api+json' }),
    },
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
  return { status: response.status(), body: isRecord(parsed) ? parsed : { value: parsed } };
}

export function resourceOf(result: ApiResult): Resource {
  const data = result.body.data;
  if (!isRecord(data) || typeof data.id !== 'string') {
    throw new Error(`expected one resource, got ${result.status}: ${JSON.stringify(result.body)}`);
  }
  return {
    id: data.id,
    type: String(data.type),
    attributes: isRecord(data.attributes) ? data.attributes : {},
  };
}

export function resourcesOf(result: ApiResult): Resource[] {
  const data = result.body.data;
  if (!Array.isArray(data)) {
    throw new Error(`expected a resource list, got ${result.status}: ${JSON.stringify(result.body)}`);
  }
  return data.filter(isRecord).map((item) => ({
    id: String(item.id),
    type: String(item.type),
    attributes: isRecord(item.attributes) ? item.attributes : {},
  }));
}

export function errorsOf(result: ApiResult): ApiError[] {
  const errors = result.body.errors;
  return Array.isArray(errors) ? (errors.filter(isRecord) as ApiError[]) : [];
}

/** The one error at `/data/attributes/<field>` with the given code; fails the test when absent. */
export function errorAt(result: ApiResult, field: string, code: string): ApiError {
  const match = errorsOf(result).find(
    (error) => error.code === code && error.source?.pointer === `/data/attributes/${field}`,
  );
  expect(match, `${code} at ${field} in ${JSON.stringify(result.body)}`).toBeDefined();
  return match as ApiError;
}

export function uniqueName(prefix: string): string {
  return `${prefix}_${Date.now()}_${Math.random().toString(36).slice(2, 8)}`;
}

async function sleep(ms: number): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, ms));
}

/** Creates a user collection (a record of the `collections` system collection). */
export async function createCollection(
  request: APIRequestContext,
  client: Client,
  attributes: Record<string, unknown> = {},
): Promise<Resource> {
  const name = uniqueName('acc_p103');
  const result = await call(request, client, 'POST', '/api/collections', {
    data: { type: 'collections', attributes: { name, displayName: `Acc ${name}`, active: true, ...attributes } },
  });
  expect(result.status, JSON.stringify(result.body)).toBe(201);
  return resourceOf(result);
}

export async function deleteCollection(request: APIRequestContext, client: Client, id: string): Promise<void> {
  await call(request, client, 'DELETE', `/api/collections/${id}`);
}

/**
 * Adds a field and waits until two reads in a row show it, because a field add reaches the
 * other replicas asynchronously (spec R25).
 */
export async function addField(
  request: APIRequestContext,
  client: Client,
  collectionId: string,
  attributes: Record<string, unknown>,
): Promise<Resource> {
  const result = await call(request, client, 'POST', `/api/collections/${collectionId}/fields`, {
    data: { type: 'fields', attributes },
  });
  expect(result.status, JSON.stringify(result.body)).toBe(201);
  const field = resourceOf(result);
  const deadline = Date.now() + READY_TIMEOUT_MS;
  let seen = 0;
  while (Date.now() < deadline && seen < 2) {
    const read = await call(request, client, 'GET', `/api/collections/${collectionId}?include=fields`);
    const included = Array.isArray(read.body.included) ? read.body.included.filter(isRecord) : [];
    const present = included.some(
      (item) => item.type === 'fields' && isRecord(item.attributes) && item.attributes.name === attributes.name,
    );
    seen = present ? seen + 1 : 0;
    if (seen < 2) {
      await sleep(250);
    }
  }
  expect(seen, `field ${String(attributes.name)} visible`).toBeGreaterThanOrEqual(2);
  return field;
}

/** Creates a record, retrying while the collection's table is not yet routable (404). */
export async function postRecord(
  request: APIRequestContext,
  client: Client,
  collection: string,
  attributes: Record<string, unknown>,
): Promise<ApiResult> {
  const deadline = Date.now() + READY_TIMEOUT_MS;
  let result = await call(request, client, 'POST', `/api/${collection}`, { data: { type: collection, attributes } });
  while (result.status === 404 && Date.now() < deadline) {
    await sleep(500);
    result = await call(request, client, 'POST', `/api/${collection}`, { data: { type: collection, attributes } });
  }
  return result;
}

/** The id of the system definition row for a system collection, read through the API. */
export async function definitionRowId(
  request: APIRequestContext,
  client: Client,
  name: string,
): Promise<string> {
  const result = await call(request, client, 'GET', `/api/collections?filter[name][eq]=${encodeURIComponent(name)}`);
  expect(result.status, JSON.stringify(result.body)).toBe(200);
  const row = resourcesOf(result).find((item) => item.attributes.systemCollection === true);
  expect(row, `system definition row for ${name}`).toBeDefined();
  return (row as Resource).id;
}
