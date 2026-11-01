/**
 * P1.07 — shared environment and helpers for the HTTP drafts in this folder
 * (spec: kn-dev/specs/p1/07-collections-fields.md). Not a test file.
 *
 * Status: not yet run.
 *
 * The same helpers serve the `@contract` draft (`api/`), which runs on today's Kelta and on
 * Kelta Next, and the Kelta Next suites (`kn/api/`), which run on Kelta Next only. Nothing here
 * branches on the stack. When a draft lands in kn-acceptance it uses that suite's own support
 * instead (README.md → Landing).
 *
 * Fields are written with POST /api/fields and `collectionId`, and listed with
 * GET /api/fields?filter[collectionId][eq]=<id>: Phase 1 serves no child route and no
 * `?include` (spec Q13). A LOOKUP or MASTER_DETAIL target goes in as the `referenceCollectionId`
 * relationship, the shape kn-acceptance's `api/support/collections.ts` uses on today's Kelta.
 *
 * Environment:
 *   API_BASE_URL        required. Base URL up to, not including, "/api", for tenant A. Through
 *                       the gateway or edge that is "<host>/<tenant slug>".
 *   API_TOKEN           required. Bearer token (access token or PAT) of a tenant A admin.
 *   READY_TIMEOUT_MS    optional. How long to wait for a new collection or field to be usable
 *                       on every replica (default 60000).
 *   WRITE_ROUNDS        optional. How many add-a-field-then-write rounds the "writable at once"
 *                       case makes (default 20).
 *   KN_PHASE            optional. The highest phase the stack under test has built (default 1).
 *   KN_SLICES           optional. Comma-separated Phase 1 slices the stack has built, e.g.
 *                       "01,02,03,05,07". A case that needs a slice not listed skips with "runs
 *                       when … lands" (spec §6). Unset, or KN_PHASE 2 or later, means every
 *                       Phase 1 slice: the gate run, where nothing skips for this reason.
 */
import { expect, type APIRequestContext } from '@playwright/test';

function optional(name: string): string | null {
  const value = process.env[name];
  return value === undefined || value.trim() === '' ? null : value.trim();
}

function required(name: string): string {
  const value = optional(name);
  if (value === null) {
    throw new Error(`${name} is required (see README.md)`);
  }
  return value;
}

export const READY_TIMEOUT_MS = Number(optional('READY_TIMEOUT_MS') ?? '60000');
export const WRITE_ROUNDS = Number(optional('WRITE_ROUNDS') ?? '20');
export const KN_PHASE = Number(optional('KN_PHASE') ?? '1');

// ---------------------------------------------------------------------------------------------
// What the stack has built
// ---------------------------------------------------------------------------------------------

/** "7" and "07" name the same slice; "9a" is "09a". */
function sliceId(value: string): string {
  const id = value.trim().toLowerCase();
  return /^\d[a-z]?$/.test(id) ? `0${id}` : id;
}

const KN_SLICES = optional('KN_SLICES');
const builtSlices: ReadonlySet<string> | null =
  KN_SLICES === null ? null : new Set(KN_SLICES.split(',').map(sliceId).filter((id) => id !== ''));

/** True when the stack has built every named Phase 1 slice (always true from Phase 2 on). */
export function slicesBuilt(...slices: string[]): boolean {
  if (KN_PHASE >= 2 || builtSlices === null) {
    return true;
  }
  return slices.every((slice) => builtSlices.has(sliceId(slice)));
}

/** The skip reason of a case the spec marks "runs when … lands" (spec §6). */
export function runsWhen(...slices: string[]): string {
  const verb = slices.length === 1 ? 'lands' : 'land';
  return `runs when ${slices.join(' / ')} ${verb} (KN_SLICES=${KN_SLICES ?? ''})`;
}

/** Every HTTP case here writes collections and records: slices 07 and 08 (spec Q14). */
export const HTTP_SLICES = ['07', '08'] as const;

// ---------------------------------------------------------------------------------------------
// HTTP
// ---------------------------------------------------------------------------------------------

export interface Client {
  readonly label: string;
  readonly base: string;
  readonly token: string;
}

export const tenantA: Client = {
  label: 'tenant A admin',
  base: required('API_BASE_URL').replace(/\/+$/, ''),
  token: required('API_TOKEN'),
};

export interface ApiResult {
  readonly status: number;
  readonly headers: Record<string, string>;
  readonly body: Record<string, unknown>;
}

export interface Resource {
  readonly id: string;
  readonly type: string;
  readonly attributes: Record<string, unknown>;
  readonly relationships: Record<string, unknown>;
}

export interface ApiError {
  readonly status?: string;
  readonly code?: string;
  readonly detail?: string;
  readonly source?: { readonly pointer?: string };
  readonly meta?: Record<string, unknown>;
}

export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

type Method = 'GET' | 'POST' | 'PATCH' | 'DELETE';

/** One JSON:API call. The body, when given, is sent as `application/vnd.api+json`. */
export async function call(
  request: APIRequestContext,
  client: Client,
  method: Method,
  path: string,
  body?: unknown,
): Promise<ApiResult> {
  const response = await request.fetch(`${client.base}${path}`, {
    method,
    headers: {
      Authorization: `Bearer ${client.token}`,
      Accept: 'application/vnd.api+json, application/json',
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
  return {
    status: response.status(),
    headers: response.headers(),
    body: isRecord(parsed) ? parsed : { value: parsed },
  };
}

/** A short, readable dump of a reply for assertion messages. */
export function show(result: ApiResult): string {
  return `${result.status} ${JSON.stringify(result.body).slice(0, 2000)}`;
}

function toResource(item: Record<string, unknown>): Resource {
  return {
    id: String(item.id),
    type: String(item.type),
    attributes: isRecord(item.attributes) ? item.attributes : {},
    relationships: isRecord(item.relationships) ? item.relationships : {},
  };
}

export function resourceOf(result: ApiResult): Resource {
  const data = result.body.data;
  if (!isRecord(data) || typeof data.id !== 'string') {
    throw new Error(`expected one resource, got ${show(result)}`);
  }
  return toResource(data);
}

export function resourcesOf(result: ApiResult): Resource[] {
  const data = result.body.data;
  if (!Array.isArray(data)) {
    throw new Error(`expected a resource list, got ${show(result)}`);
  }
  return data.filter(isRecord).map(toResource);
}

export function includedOf(result: ApiResult): Resource[] {
  const included = result.body.included;
  return Array.isArray(included) ? included.filter(isRecord).map(toResource) : [];
}

export function errorsOf(result: ApiResult): ApiError[] {
  const errors = result.body.errors;
  return Array.isArray(errors) ? (errors.filter(isRecord) as ApiError[]) : [];
}

/** The error at `pointer` (a full JSON pointer) with `code`; fails the test when absent. */
export function errorAtPointer(result: ApiResult, pointer: string, code: string): ApiError {
  const match = errorsOf(result).find((error) => error.code === code && error.source?.pointer === pointer);
  expect(match, `${code} at ${pointer} in ${show(result)}`).toBeDefined();
  return match as ApiError;
}

/** The error at `/data/attributes/<attribute>` with `code`. */
export function errorAt(result: ApiResult, attribute: string, code: string): ApiError {
  return errorAtPointer(result, `/data/attributes/${attribute}`, code);
}

/** The one error with `code`, wherever it points. */
export function errorWithCode(result: ApiResult, code: string): ApiError {
  const match = errorsOf(result).find((error) => error.code === code);
  expect(match, `${code} in ${show(result)}`).toBeDefined();
  return match as ApiError;
}

/** A name no other run uses: `<prefix>_<time>_<random>`, lower-case letters, digits and `_`. */
export function uniqueName(prefix = 'acc_p107'): string {
  return `${prefix}_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 6)}`;
}

async function sleep(ms: number): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, ms));
}

/**
 * Calls `check` every 250 ms until it returns true twice in a row (two reads may land on two
 * replicas), or fails after READY_TIMEOUT_MS.
 */
export async function eventually(what: string, check: () => Promise<boolean>): Promise<void> {
  const deadline = Date.now() + READY_TIMEOUT_MS;
  let streak = 0;
  while (streak < 2) {
    streak = (await check()) ? streak + 1 : 0;
    if (streak < 2) {
      if (Date.now() > deadline) {
        throw new Error(`${what}: not within ${READY_TIMEOUT_MS} ms`);
      }
      await sleep(250);
    }
  }
}

// ---------------------------------------------------------------------------------------------
// Collections, fields and records
// ---------------------------------------------------------------------------------------------

/** A field to create: POST /api/fields attributes, plus JSON:API relationships if any. */
export interface FieldInput {
  readonly name: string;
  readonly type: string;
  readonly relationships?: Record<string, unknown>;
  readonly [attribute: string]: unknown;
}

export interface UserCollection {
  readonly id: string;
  readonly name: string;
  /** Field name to field id, for the fields this helper created. */
  readonly fieldIds: Record<string, string>;
}

/** The `referenceCollectionId` relationship of a LOOKUP or MASTER_DETAIL field. */
export function targetOf(collectionId: string): Record<string, unknown> {
  return { referenceCollectionId: { data: { type: 'collections', id: collectionId } } };
}

/** POST /api/collections; returns the reply, asserting nothing. */
export function postCollection(
  request: APIRequestContext,
  client: Client,
  attributes: Record<string, unknown>,
): Promise<ApiResult> {
  return call(request, client, 'POST', '/api/collections', { data: { type: 'collections', attributes } });
}

/** POST /api/fields on `collectionId`; returns the reply, asserting nothing. */
export function postField(
  request: APIRequestContext,
  client: Client,
  collectionId: string,
  field: FieldInput,
): Promise<ApiResult> {
  const { relationships, ...attributes } = field;
  const data: Record<string, unknown> = {
    type: 'fields',
    attributes: { collectionId, displayName: attributes.name, ...attributes },
  };
  if (relationships !== undefined) {
    data.relationships = relationships;
  }
  return call(request, client, 'POST', '/api/fields', { data });
}

/** PATCH /api/<collection>/<id> with attributes (and relationships, if given). */
export function patch(
  request: APIRequestContext,
  client: Client,
  collection: string,
  id: string,
  attributes: Record<string, unknown>,
  relationships?: Record<string, unknown>,
): Promise<ApiResult> {
  const data: Record<string, unknown> = { type: collection, id, attributes };
  if (relationships !== undefined) {
    data.relationships = relationships;
  }
  return call(request, client, 'PATCH', `/api/${collection}/${id}`, { data });
}

/** The schema endpoint's field names (empty when it is not served). */
export async function schemaFieldNames(request: APIRequestContext, client: Client, collection: string): Promise<string[]> {
  const schema = await call(request, client, 'GET', `/api/collections/${collection}/schema`);
  const fields = schema.body.fields;
  return schema.status === 200 && Array.isArray(fields) ? fields.filter(isRecord).map((field) => String(field.name)) : [];
}

/** Waits until every replica serves the collection's record route and lists `names` in its schema. */
export async function waitForFields(
  request: APIRequestContext,
  client: Client,
  collection: string,
  names: readonly string[],
): Promise<void> {
  await eventually(`record route /api/${collection}`, async () => {
    return (await call(request, client, 'GET', `/api/${collection}?page[size]=1`)).status === 200;
  });
  if (names.length > 0) {
    await eventually(`schema of ${collection} lists ${names.join(', ')}`, async () => {
      const listed = await schemaFieldNames(request, client, collection);
      return names.every((name) => listed.includes(name));
    });
  }
}

/**
 * Creates a user collection with `fields` through the admin API and waits until every replica
 * serves it (a definition reaches the other replicas asynchronously, spec C2).
 */
export async function createUserCollection(
  request: APIRequestContext,
  client: Client,
  fields: readonly FieldInput[] = [],
  attributes: Record<string, unknown> = {},
): Promise<UserCollection> {
  const name = typeof attributes.name === 'string' ? attributes.name : uniqueName();
  const created = await postCollection(request, client, { name, displayName: `Acc ${name}`, ...attributes });
  expect(created.status, `create collection ${name}: ${show(created)}`).toBe(201);
  const id = resourceOf(created).id;
  const fieldIds: Record<string, string> = {};
  for (const field of fields) {
    const added = await postField(request, client, id, field);
    expect(added.status, `create field ${field.name}: ${show(added)}`).toBe(201);
    fieldIds[field.name] = resourceOf(added).id;
  }
  await waitForFields(request, client, name, fields.map((field) => field.name));
  return { id, name, fieldIds };
}

/** Deletes a collection with `?force=true`; any status is accepted (cleanup). */
export function deleteCollection(request: APIRequestContext, client: Client, id: string): Promise<ApiResult> {
  return call(request, client, 'DELETE', `/api/collections/${id}?force=true`);
}

/** The collection's field rows, in field order (Kelta Next: GET /api/fields, spec Q13). */
export async function fieldRows(request: APIRequestContext, client: Client, collectionId: string): Promise<Resource[]> {
  const result = await call(
    request,
    client,
    'GET',
    `/api/fields?filter[collectionId][eq]=${collectionId}&sort=fieldOrder&page[size]=200`,
  );
  expect(result.status, show(result)).toBe(200);
  return resourcesOf(result);
}

/** The `collections` row. */
export async function collectionRow(request: APIRequestContext, client: Client, id: string): Promise<Resource> {
  const result = await call(request, client, 'GET', `/api/collections/${id}`);
  expect(result.status, show(result)).toBe(200);
  return resourceOf(result);
}

/** POST /api/<collection> with attributes (and relationships, if given). */
export function postRecord(
  request: APIRequestContext,
  client: Client,
  collection: string,
  attributes: Record<string, unknown>,
  relationships?: Record<string, unknown>,
): Promise<ApiResult> {
  const data: Record<string, unknown> = { type: collection, attributes };
  if (relationships !== undefined) {
    data.relationships = relationships;
  }
  return call(request, client, 'POST', `/api/${collection}`, { data });
}

/** The id a reference holds in a record: its relationship data, else its attribute; null if neither. */
export function referenceIn(record: Resource, field: string): string | null {
  const relationship = record.relationships[field];
  if (isRecord(relationship) && isRecord(relationship.data) && typeof relationship.data.id === 'string') {
    return relationship.data.id;
  }
  const attribute = record.attributes[field];
  return typeof attribute === 'string' ? attribute : null;
}

/** A `{ data: { type, id } }` relationship to a record. */
export function relationTo(collection: string, id: string): Record<string, unknown> {
  return { data: { type: collection, id } };
}

/** The four audit fields, in the order every collection lists them first (spec C16). */
export const AUDIT_FIELDS = ['createdAt', 'createdBy', 'updatedAt', 'updatedBy'] as const;
