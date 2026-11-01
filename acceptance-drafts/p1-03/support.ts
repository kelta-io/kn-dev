/**
 * P1.03 — shared environment and helpers for the HTTP drafts in this folder
 * (spec: kn-dev/specs/p1/03-kernel-metadata.md). Not a test file.
 *
 * Status: not yet run.
 *
 * The same helpers serve the `@contract` draft (`api/`), which runs on today's Kelta and on
 * Kelta Next, and the Kelta Next suites (`kn/api/`, `metadata-contract/`), which run on Kelta
 * Next only. Nothing here branches on the stack. When a draft lands in kn-acceptance it uses
 * that suite's own support instead (README.md → Landing).
 *
 * Environment:
 *   API_BASE_URL        required. Base URL up to, not including, "/api", for tenant A. Through
 *                       the gateway or edge that is "<host>/<tenant slug>".
 *   API_TOKEN           required. Bearer token (access token or PAT) of a tenant A admin.
 *   TENANT_B_BASE_URL   optional. Same for a second tenant B; the cross-tenant cases skip
 *   TENANT_B_TOKEN      without both.
 *   READY_TIMEOUT_MS    optional. How long to wait for a new collection or field to be usable
 *                       (default 60000).
 */
import { expect, type APIRequestContext } from '@playwright/test';

export const READY_TIMEOUT_MS = Number(process.env.READY_TIMEOUT_MS ?? '60000');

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

/** The six kernel collections (spec Terms). */
export const KERNEL_COLLECTIONS: readonly string[] = [
  'tenants', 'users', 'profiles', 'collections', 'fields', 'field-types',
];

/**
 * What Kelta Next serves at the Phase 1 gate: the kernel plus the Phase 1 core-package files.
 * Each core-package file ships with its owning slice (spec Q2); in Phase 1 that is slice 04's
 * `setting-values` (spec 04 value contract).
 */
export const KN_PHASE1_COLLECTIONS: readonly string[] = [...KERNEL_COLLECTIONS, 'setting-values'];

/** The Phase 1 basic field types (spec Terms, Q5). */
export const BASIC_FIELD_TYPES: readonly string[] = [
  'STRING', 'TEXT', 'INTEGER', 'LONG', 'DOUBLE', 'BOOLEAN', 'DATE', 'DATETIME', 'JSON',
  'LOOKUP', 'MASTER_DETAIL',
];

/** A canonical UUID that names no record (UUIDv7 shape). */
export const UNKNOWN_ID = '01900000-0000-7000-8000-000000000000';

export const UUID_PATTERN = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;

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

/** A name no other run uses: `<prefix>_<time>_<random>`, lower-case letters, digits and `_`. */
export function uniqueName(prefix: string): string {
  return `${prefix}_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 6)}`;
}

async function sleep(ms: number): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, ms));
}

/** Calls `check` every 250 ms until it returns true or READY_TIMEOUT_MS passes. */
export async function eventually(what: string, check: () => Promise<boolean>): Promise<void> {
  const deadline = Date.now() + READY_TIMEOUT_MS;
  while (!(await check())) {
    if (Date.now() > deadline) {
      throw new Error(`${what}: not within ${READY_TIMEOUT_MS} ms`);
    }
    await sleep(250);
  }
}

// ------------------------------------------------------------------ User-collection fixtures
//
// Fixtures, not contract (spec §6): a user collection and its fields are made through the
// `collections` and `fields` admin API, with the shapes kn-acceptance's `api/support/
// collections.ts` and `errors-support.ts` use and that pass on today's Kelta: POST /api/fields
// with `collectionId`, a LOOKUP's target as the `referenceCollectionId` relationship, and
// DELETE with `?force=true`. Kelta Next keeps both kernel collections field for field (spec 03
// kernel contract); if slice 07 changes their admin API, only this block changes.

/** A field to create: POST /api/fields attributes, plus its JSON:API relationships if any. */
export interface FieldInput {
  readonly name: string;
  readonly type: string;
  readonly relationships?: Record<string, unknown>;
  readonly [attribute: string]: unknown;
}

export interface UserCollection {
  readonly id: string;
  readonly name: string;
  /** Field name to field id. */
  readonly fieldIds: Record<string, string>;
  /** The `collections` record as the create answered it. */
  readonly record: Resource;
}

/** A LOOKUP field's relationship to the collection it references. */
export function lookupTo(collectionId: string): Record<string, unknown> {
  return { referenceCollectionId: { data: { type: 'collections', id: collectionId } } };
}

function schemaFields(result: ApiResult): Array<{ name: string; type: string }> {
  const fields = result.body.fields ?? (isRecord(result.body.data) ? result.body.data.fields : undefined);
  return Array.isArray(fields)
    ? fields.filter(isRecord).map((field) => ({ name: String(field.name), type: String(field.type) }))
    : [];
}

/** GET /api/collections/{name}/schema: field name to type. Empty when the schema is not served. */
export async function schemaTypes(
  request: APIRequestContext,
  client: Client,
  collection: string,
): Promise<Map<string, string>> {
  const schema = await call(request, client, 'GET', `/api/collections/${collection}/schema`);
  expect(schema.status, JSON.stringify(schema.body)).toBe(200);
  return new Map(schemaFields(schema).map((field) => [field.name, field.type]));
}

/**
 * Creates a user collection with `fields`, then waits until its record route answers and its
 * schema lists every field, because a new collection or field reaches the other replicas
 * asynchronously (spec R25).
 */
export async function createUserCollection(
  request: APIRequestContext,
  client: Client,
  fields: readonly FieldInput[] = [],
  attributes: Record<string, unknown> = {},
): Promise<UserCollection> {
  const name = uniqueName('acc_p103');
  const created = await call(request, client, 'POST', '/api/collections', {
    data: {
      type: 'collections',
      attributes: { name, displayName: `Acc ${name}`, tenantScoped: true, ...attributes },
    },
  });
  expect(created.status, `create collection ${name}: ${JSON.stringify(created.body)}`).toBe(201);
  const record = resourceOf(created);
  const fieldIds: Record<string, string> = {};
  for (const { relationships, ...fieldAttributes } of fields) {
    const data: Record<string, unknown> = {
      type: 'fields',
      attributes: { collectionId: record.id, displayName: fieldAttributes.name, ...fieldAttributes },
    };
    if (relationships !== undefined) {
      data.relationships = relationships;
    }
    const added = await call(request, client, 'POST', '/api/fields', { data });
    expect(added.status, `create field ${fieldAttributes.name}: ${JSON.stringify(added.body)}`).toBe(201);
    fieldIds[fieldAttributes.name] = resourceOf(added).id;
  }
  await eventually(`record route /api/${name}`, async () => {
    return (await call(request, client, 'GET', `/api/${name}?page[size]=1`)).status === 200;
  });
  if (fields.length > 0) {
    await eventually(`schema of ${name} lists ${fields.map((field) => field.name).join(', ')}`, async () => {
      const schema = await call(request, client, 'GET', `/api/collections/${name}/schema`);
      const listed = schemaFields(schema).map((field) => field.name);
      return schema.status === 200 && fields.every((field) => listed.includes(field.name));
    });
  }
  return { id: record.id, name, fieldIds, record };
}

/** Deletes a user collection with its table; any status is accepted (cleanup). */
export async function deleteCollection(request: APIRequestContext, client: Client, id: string): Promise<ApiResult> {
  return call(request, client, 'DELETE', `/api/collections/${id}?force=true`);
}

/** POST /api/{collection} with JSON:API attributes. */
export function postRecord(
  request: APIRequestContext,
  client: Client,
  collection: string,
  attributes: Record<string, unknown>,
): Promise<ApiResult> {
  return call(request, client, 'POST', `/api/${collection}`, { data: { type: collection, attributes } });
}

// ------------------------------------------------------------------ System collections

/** The id of the caller's tenant: the one row `/api/tenants` serves (spec R20). */
export async function ownTenantId(request: APIRequestContext, client: Client): Promise<string> {
  const result = await call(request, client, 'GET', '/api/tenants');
  expect(result.status, JSON.stringify(result.body)).toBe(200);
  const rows = resourcesOf(result);
  expect(rows, `tenant ${client.label} reads exactly its own tenant row`).toHaveLength(1);
  return rows[0].id;
}

/** The caller's tenant's own definition row of a system collection, read through the API. */
export async function definitionRow(
  request: APIRequestContext,
  client: Client,
  name: string,
): Promise<Resource> {
  const result = await call(request, client, 'GET', `/api/collections?filter[name][eq]=${encodeURIComponent(name)}`);
  expect(result.status, JSON.stringify(result.body)).toBe(200);
  const rows = resourcesOf(result).filter((item) => item.attributes.systemCollection === true);
  expect(rows, `tenant ${client.label} has one definition row for ${name}`).toHaveLength(1);
  return rows[0];
}
