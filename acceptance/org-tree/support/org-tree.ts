/**
 * P9.01 — shared environment and helpers for the org tree specs in ../tests (spec:
 * kn-dev/specs/p9/01-org-tree-model.md). Not a test file.
 *
 * Kelta Next only. Every case is `forSlice('p9/01')` (tag `@p9-01`): it skips until the stack
 * under test has built slice p9/01 (KN_PHASE=9 with KN_SLICES listing it, or a later phase).
 *
 * Environment:
 *   API_BASE_URL       required. Base URL up to, not including, "/api", for tenant A: through
 *                      the edge "<edge>/<tenant A slug>".
 *   ADMIN_TOKEN        required. Bearer token of a tenant A user on the System Administrator
 *                      profile (it holds MANAGE_ORG_TREE, spec C9).
 *   MEMBER_TOKEN       optional. Bearer token of a tenant A user on the Standard User profile.
 *                      The permission cases skip without it.
 *   TENANT_B_BASE_URL  optional. Same as API_BASE_URL for a second tenant B; the isolation
 *   TENANT_B_TOKEN     cases skip without both. TENANT_B_TOKEN is a tenant B admin.
 *   PLATFORM_TOKEN     optional. Bearer token of a platform admin, who sets tenant A's protected
 *   PLATFORM_BASE_URL  quota values (spec p2/06 → Another tenant's settings). PLATFORM_BASE_URL
 *                      defaults to API_BASE_URL. The quota limit cases skip without it.
 *   ALLOW_MUTATION     optional. "1" runs the cases that change tenant A's quota values; each
 *                      puts the value it found back.
 *   SETTLE_MS          optional. How long a settings change may take to reach every replica
 *                      (default 2000).
 *
 * Other files read their own variables, listed in README.md → Environment: the sign-in ones
 * (OIDC_ISSUER, OIDC_CLIENT_ID, OIDC_REDIRECT_URI, OIDC_SWITCH_*, OIDC_REFRESH_*, AUTH_BASE_URL)
 * in support/sign-in.ts; DNS_STAND_IN_URL and EDGE_TLS_URL (p9/10); OFFBOARDING_WAIT_MS (p9/12);
 * KN_BILLING_URL or KN_BILLING_INSTALLED (support/billing-node.ts, p9/11); MODULE_FIXTURE_ORIGIN
 * (support/module-node.ts and billing-node.ts, the module fixture's origin, default
 * https://module-fixture:8443); and QUIET_MS (gate-matrix.spec.ts, default 5000).
 *
 * Every case builds its own subtree under tenant A's root with names that carry a per-run
 * suffix, and deletes it leaves first. Node types carry the suffix too.
 */
import { expect, type APIRequestContext } from '@playwright/test';

import { credentialRequest, credentialText } from '../../support/credential-results';

function optional(name: string): string | null {
  const value = process.env[name];
  return value === undefined || value.trim() === '' ? null : value.trim();
}

function trimBase(value: string): string {
  return value.trim().replace(/\/+$/, '');
}

export const SETTLE_MS = Number(optional('SETTLE_MS') ?? '2000');
export const ALLOW_MUTATION = optional('ALLOW_MUTATION') === '1';

export interface Client {
  readonly label: string;
  readonly base: string;
  readonly token: string;
}

const apiBase = trimBase(optional('API_BASE_URL') ?? '');
export const admin: Client = { label: 'tenant A admin', base: apiBase, token: optional('ADMIN_TOKEN') ?? '' };

const memberToken = optional('MEMBER_TOKEN');
export const member: Client | null = memberToken === null ? null : { label: 'tenant A member', base: apiBase, token: memberToken };

const tenantBBase = optional('TENANT_B_BASE_URL');
const tenantBToken = optional('TENANT_B_TOKEN');
export const tenantB: Client | null =
  tenantBBase !== null && tenantBToken !== null ? { label: 'tenant B admin', base: trimBase(tenantBBase), token: tenantBToken } : null;

const platformToken = optional('PLATFORM_TOKEN');
export const platform: Client | null =
  platformToken === null
    ? null
    : { label: 'platform admin', base: trimBase(optional('PLATFORM_BASE_URL') ?? apiBase), token: platformToken };

// ---------------------------------------------------------------------------------------------
// HTTP: every request and answer is JSON:API 1.1 (CLAUDE.md rule 2).
// ---------------------------------------------------------------------------------------------

export type Method = 'GET' | 'POST' | 'PATCH' | 'DELETE';

export interface ApiResult {
  readonly status: number;
  readonly body: Record<string, unknown>;
}

export interface ApiError {
  readonly status?: string;
  readonly code?: string;
  readonly detail?: string;
  readonly source?: { readonly pointer?: string; readonly parameter?: string };
  readonly meta?: Record<string, unknown>;
}

export interface Resource {
  readonly id: string;
  readonly type: string;
  readonly attributes: Record<string, unknown>;
  readonly relationships?: Record<string, { readonly data?: { readonly type: string; readonly id: string } | null }>;
}

export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

export async function call(request: APIRequestContext, client: Client, method: Method, path: string, body?: unknown): Promise<ApiResult> {
  if (client.base === '' || client.token === '') {
    throw new Error(`${client.label}: API_BASE_URL and ADMIN_TOKEN are required (see README.md)`);
  }
  const type = 'application/vnd.api+json';
  const headers: Record<string, string> = { Accept: type, Authorization: `Bearer ${client.token}` };
  if (body !== undefined) {
    headers['Content-Type'] = type;
  }
  const url = `${client.base}${path}`;
  const response = await credentialRequest(
    url,
    () =>
      request.fetch(url, {
        method,
        headers,
        data: body === undefined ? undefined : JSON.stringify(body),
        failOnStatusCode: false,
      }),
    method,
  );
  const text = await credentialText(response);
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

function toResource(item: Record<string, unknown>): Resource {
  return {
    id: String(item.id),
    type: String(item.type),
    attributes: isRecord(item.attributes) ? item.attributes : {},
    relationships: isRecord(item.relationships) ? (item.relationships as Resource['relationships']) : undefined,
  };
}

export function resourceOf(result: ApiResult): Resource {
  const data = result.body.data;
  if (!isRecord(data) || typeof data.id !== 'string') {
    throw new Error(`expected one resource, got ${result.status}: ${JSON.stringify(result.body)}`);
  }
  return toResource(data);
}

export function resourcesOf(result: ApiResult): Resource[] {
  const data = result.body.data;
  if (!Array.isArray(data)) {
    throw new Error(`expected a resource list, got ${result.status}: ${JSON.stringify(result.body)}`);
  }
  return data.filter(isRecord).map(toResource);
}

export function errorsOf(result: ApiResult): ApiError[] {
  const errors = result.body.errors;
  return Array.isArray(errors) ? (errors.filter(isRecord) as ApiError[]) : [];
}

/** Asserts the status and that some error carries the code (and the pointer, when given). */
export function expectError(result: ApiResult, status: number, code: string, pointer?: string): ApiError {
  expect(result.status, JSON.stringify(result.body)).toBe(status);
  const match = errorsOf(result).find((error) => error.code === code);
  expect(match, `${code} in ${JSON.stringify(result.body)}`).toBeDefined();
  if (pointer !== undefined) {
    expect(match?.source?.pointer, `${code}'s pointer`).toBe(pointer);
  }
  return match as ApiError;
}

export function expectStatus(result: ApiResult, status: number): void {
  expect(result.status, JSON.stringify(result.body)).toBe(status);
}

export async function sleep(ms: number): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, ms));
}

/** Reads until `accept` holds or SETTLE_MS passes; returns the last read. */
export async function until<T>(read: () => Promise<T>, accept: (value: T) => boolean): Promise<T> {
  const deadline = Date.now() + SETTLE_MS;
  let last = await read();
  while (!accept(last) && Date.now() < deadline) {
    await sleep(50);
    last = await read();
  }
  return last;
}

// ---------------------------------------------------------------------------------------------
// The org tree (spec §2).
// ---------------------------------------------------------------------------------------------

export const NODES = 'org-nodes';
export const TYPES = 'org-node-types';
export const ROOT_TYPE = 'root';

/** A per-run suffix, so names never collide with an earlier run's leftovers. */
export const RUN = `${Date.now().toString(36)}${Math.floor(Math.random() * 1296).toString(36)}`;

/** The caller's own tenant id: the one row of its tenant list. */
export async function ownTenantId(request: APIRequestContext, client: Client): Promise<string> {
  const result = await call(request, client, 'GET', '/api/tenants');
  expectStatus(result, 200);
  const rows = resourcesOf(result);
  expect(rows.length, 'a tenant caller sees exactly its own tenant').toBe(1);
  return rows[0].id;
}

/** The caller’s root node, as an org-node wire ID. */
export async function ownRootNodeId(request: APIRequestContext, client: Client): Promise<string> {
  const result = await call(request, client, 'GET', `/api/${NODES}?filter[nodeType][eq]=${ROOT_TYPE}`);
  expectStatus(result, 200);
  const rows = resourcesOf(result);
  expect(rows, 'a tenant has exactly one root node').toHaveLength(1);
  return rows[0].id;
}

export function typeDocument(name: string, allowedParents: readonly string[], displayName = name): unknown {
  return { data: { type: TYPES, attributes: { name, displayName, allowedParents } } };
}

/** Creates a node type; asserts 201 and returns its name. */
export async function createType(request: APIRequestContext, client: Client, name: string, allowedParents: readonly string[]): Promise<string> {
  const result = await call(request, client, 'POST', `/api/${TYPES}`, typeDocument(name, allowedParents));
  expect(result.status, `create type ${name}: ${JSON.stringify(result.body)}`).toBe(201);
  return name;
}

/** The type row whose natural key is `name`, or null. */
export async function findType(request: APIRequestContext, client: Client, name: string): Promise<Resource | null> {
  const result = await call(request, client, 'GET', `/api/${TYPES}?filter[name][eq]=${encodeURIComponent(name)}`);
  expectStatus(result, 200);
  const rows = resourcesOf(result);
  return rows.length === 0 ? null : rows[0];
}

export function nodeDocument(name: string, nodeType: string, parent: string | null, attributes: Record<string, unknown> = {}): unknown {
  return {
    data: {
      type: NODES,
      attributes: { name, nodeType, ...attributes },
      relationships: { parent: { data: parent === null ? null : { type: NODES, id: parent } } },
    },
  };
}

export function postNode(request: APIRequestContext, client: Client, name: string, nodeType: string, parent: string | null): Promise<ApiResult> {
  return call(request, client, 'POST', `/api/${NODES}`, nodeDocument(name, nodeType, parent));
}

/** Creates a node; asserts 201 and returns its id. */
export async function createNode(request: APIRequestContext, client: Client, name: string, nodeType: string, parent: string): Promise<string> {
  const result = await postNode(request, client, name, nodeType, parent);
  expect(result.status, `create node ${name}: ${JSON.stringify(result.body)}`).toBe(201);
  return resourceOf(result).id;
}

export async function getNode(request: APIRequestContext, client: Client, id: string): Promise<ApiResult> {
  return call(request, client, 'GET', `/api/${NODES}/${encodeURIComponent(id)}`);
}

export function parentOf(node: Resource): string | null {
  const data = node.relationships?.parent?.data;
  return data === undefined || data === null ? null : data.id;
}

export function patchNode(
  request: APIRequestContext,
  client: Client,
  id: string,
  attributes: Record<string, unknown>,
  parent?: string | null,
): Promise<ApiResult> {
  const data: Record<string, unknown> = { type: NODES, id, attributes };
  if (parent !== undefined) {
    data.relationships = { parent: { data: parent === null ? null : { type: NODES, id: parent } } };
  }
  return call(request, client, 'PATCH', `/api/${NODES}/${encodeURIComponent(id)}`, { data });
}

/** Moves `id` under `parent` (spec R11): a PATCH of the relationship alone. */
export function moveNode(request: APIRequestContext, client: Client, id: string, parent: string): Promise<ApiResult> {
  return patchNode(request, client, id, {}, parent);
}

export function deleteNode(request: APIRequestContext, client: Client, id: string): Promise<ApiResult> {
  return call(request, client, 'DELETE', `/api/${NODES}/${encodeURIComponent(id)}`);
}

/**
 * Removes what a case built: nodes in the order given (leaves first), then types. Best effort:
 * a node already gone is fine, anything else fails the case, so a leak is seen.
 */
export async function cleanUp(request: APIRequestContext, client: Client, nodes: readonly string[], types: readonly string[]): Promise<void> {
  for (const id of nodes) {
    const result = await deleteNode(request, client, id);
    expect([204, 404], `clean up node ${id}: ${JSON.stringify(result.body)}`).toContain(result.status);
  }
  for (const name of types) {
    const row = await findType(request, client, name);
    if (row === null) {
      continue;
    }
    const result = await call(request, client, 'DELETE', `/api/${TYPES}/${encodeURIComponent(row.id)}`);
    expect([204, 404], `clean up type ${name}: ${JSON.stringify(result.body)}`).toContain(result.status);
  }
}

/**
 * A three-level shape under tenant A's root, with its own types: `reseller` under the root,
 * `customer` under a reseller, `department` under a customer or a department.
 */
export interface Shape {
  readonly reseller: string;
  readonly customer: string;
  readonly department: string;
}

export function shapeTypes(tag: string): Shape {
  return { reseller: `reseller-${tag}-${RUN}`, customer: `customer-${tag}-${RUN}`, department: `department-${tag}-${RUN}` };
}

export async function createShapeTypes(request: APIRequestContext, client: Client, types: Shape): Promise<void> {
  await createType(request, client, types.reseller, [ROOT_TYPE]);
  await createType(request, client, types.customer, [types.reseller]);
  await createType(request, client, types.department, [types.customer, types.department]);
}

export function shapeTypeNames(types: Shape): string[] {
  // Delete order: a type another type lists goes last (spec R3).
  return [types.department, types.customer, types.reseller];
}

// ---------------------------------------------------------------------------------------------
// Quotas (spec R15, R16, R23; spec p2/06 → Another tenant's settings).
// ---------------------------------------------------------------------------------------------

export const MAX_NODES = 'quota.max-org-nodes';
export const MAX_DEPTH = 'quota.max-tree-depth';

function tenantPath(tenantId: string, rest: string): string {
  return `/api/admin/tenants/${encodeURIComponent(tenantId)}${rest}`;
}

/** The tenant value of `key` for `tenantId`, as the platform admin finds it: its id and value. */
export async function tenantValue(
  request: APIRequestContext,
  operator: Client,
  tenantId: string,
  key: string,
): Promise<{ id: string; value: unknown } | null> {
  const result = await call(request, operator, 'GET', tenantPath(tenantId, `/setting-values?filter[key]=${encodeURIComponent(key)}`));
  expectStatus(result, 200);
  const rows = resourcesOf(result).filter((row) => row.attributes.key === key);
  expect(rows.length, `at most one tenant value of ${key}`).toBeLessThanOrEqual(1);
  return rows.length === 0 ? null : { id: rows[0].id, value: rows[0].attributes.value };
}

async function effectiveValue(request: APIRequestContext, operator: Client, tenantId: string, key: string): Promise<unknown> {
  const result = await call(request, operator, 'GET', tenantPath(tenantId, `/settings/${encodeURIComponent(key)}`));
  expectStatus(result, 200);
  return resourceOf(result).attributes.value;
}

/** Sets `tenantId`'s tenant value of `key` and waits until it is effective. */
export async function setTenantValue(request: APIRequestContext, operator: Client, tenantId: string, key: string, value: unknown): Promise<void> {
  const found = await tenantValue(request, operator, tenantId, key);
  const result =
    found === null
      ? await call(request, operator, 'POST', tenantPath(tenantId, '/setting-values'), {
          data: { type: 'setting-values', attributes: { key, scope: 'tenant', value } },
        })
      : await call(request, operator, 'PATCH', tenantPath(tenantId, `/setting-values/${found.id}`), {
          data: { type: 'setting-values', id: found.id, attributes: { value } },
        });
  expect(result.status, `set ${key}: ${JSON.stringify(result.body)}`).toBe(found === null ? 201 : 200);
  const seen = await until(
    () => effectiveValue(request, operator, tenantId, key),
    (current) => JSON.stringify(current) === JSON.stringify(value),
  );
  expect(seen, `${key} is effective`).toEqual(value);
}

/** Puts back what `tenantValue` found before a case: the old value, or no tenant value. */
export async function restoreTenantValue(
  request: APIRequestContext,
  operator: Client,
  tenantId: string,
  key: string,
  saved: { id: string; value: unknown } | null,
): Promise<void> {
  if (saved !== null) {
    await setTenantValue(request, operator, tenantId, key, saved.value);
    return;
  }
  const now = await tenantValue(request, operator, tenantId, key);
  if (now !== null) {
    const result = await call(request, operator, 'DELETE', tenantPath(tenantId, `/setting-values/${now.id}`));
    expect(result.status, `clear ${key}: ${JSON.stringify(result.body)}`).toBe(204);
  }
}

/**
 * The suite's fixtures (spec §9 S9): tenant A needs room for the nodes a case builds (at most 6
 * at once; HEADROOM leaves margin) and a depth of at least 3 (reseller, customer, department).
 * A FREE tenant holds only its root (spec §5 Q1), so every case that builds a node would fail on
 * QUOTA_EXCEEDED: fail once, up front, with the reason instead.
 */
export const HEADROOM = 20;

export async function checkHeadroom(request: APIRequestContext): Promise<void> {
  const nodes = await adminSetting(request, admin, MAX_NODES);
  const limit = nodes.resource.attributes.value;
  const used = (nodes.meta.usage as { used?: number } | undefined)?.used ?? 0;
  if (typeof limit === 'number' && limit - used < HEADROOM) {
    throw new Error(
      `tenant A has room for ${limit - used} more org nodes (${MAX_NODES} ${limit}, ${used} used); the suite needs ${HEADROOM}: ` +
        'run it against a tenant on a tier above FREE, or raise its value',
    );
  }
  const depth = (await adminSetting(request, admin, MAX_DEPTH)).resource.attributes.value;
  if (typeof depth === 'number' && depth < 3) {
    throw new Error(`tenant A's ${MAX_DEPTH} is ${depth}; the suite builds three levels below the root: raise it to 3 or more`);
  }
}

/** One quota's effective-settings resource for the caller's own tenant, with `meta.usage`. */
export async function adminSetting(request: APIRequestContext, client: Client, key: string): Promise<{ resource: Resource; meta: Record<string, unknown> }> {
  const result = await call(request, client, 'GET', `/api/admin/settings/${encodeURIComponent(key)}`);
  expectStatus(result, 200);
  const data = result.body.data;
  const meta = isRecord(data) && isRecord(data.meta) ? data.meta : {};
  return { resource: resourceOf(result), meta };
}
