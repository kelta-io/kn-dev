import { waitForOwnedDefinition } from '../../support/owned-definition';
/**
 * P1.08 — shared environment and helpers for the record specs in ../tests (spec:
 * kn-dev/specs/p1/08-record-crud.md, reviewed 2026-11-01). Not a test file.
 *
 * Kelta Next only. These pin the record API: CRUD, the list query, optimistic locking, the error
 * envelope and the deliberate changes from today's Kelta (spec §3). There is no compatibility with
 * today's Kelta (kn-dev spec ops/acceptance-in-kn-dev.md): the former `@contract` cases of the
 * record API are ported here as plain Kelta Next cases (../tests/record-crud.spec.ts,
 * list-query.spec.ts, validation.spec.ts, include.spec.ts).
 *
 * Status (2026-11-01): none has run. Every case needs slices 07 (collections and fields) and 08
 * (records), and skips with "runs when 07 / 08 land" until KN_SLICES lists them
 * (gateOnRecordSlices). In practice they first run at the Phase 1 gate: API_BASE_URL is the edge
 * (slice 10) and API_TOKEN a tenant admin's token (slices 06 and 09a).
 *
 * The callers, KN_PHASE and the slice gate are ./tenancy.ts's; READY_TIMEOUT_MS, `eventually`
 * and `uniqueName` are ./collections.ts's. The HTTP client here also sends PUT, raw bodies with
 * any Content-Type, an Accept and extra headers, and keeps the body as received.
 *
 * Collections and fields are written with POST /api/collections and POST /api/fields with the
 * `collectionId` relationship (spec 07 Q13), a reference target as the `referenceCollectionId`
 * relationship and the field type as `fieldType` (spec p2/40 D6: references are relationships only).
 * Only Phase 1 field types are used.
 *
 * Environment (on top of ./tenancy.ts's API_BASE_URL, API_TOKEN, MEMBER_TOKEN,
 * TENANT_B_BASE_URL, TENANT_B_TOKEN, KN_PHASE and KN_SLICES, and ./collections.ts's
 * READY_TIMEOUT_MS):
 *   GOLDEN_DIR         optional. The router goldens folder (default
 *                      router-goldens/ in this suite).
 */
import { expect, test, type APIRequestContext } from '@playwright/test';
import { grantOwnedRecordAccess, releaseOwnedRecordAccess, type RecordAccess } from '../../support/owned-record-access';
import { sliceBuilt } from './slices';
import { eventually, uniqueName } from './collections';
import {
  admin,
  anonymous,
  isRecord,
  KN_PHASE,
  member,
  runsWhen,
  slicesBuilt,
  tenantB,
  type Client,
} from './tenancy';
import { idPrefixFor, wire } from '../../support/wire';

export { anonymous, isRecord, KN_PHASE, runsWhen, slicesBuilt, tenantB, uniqueName, type Client };

// ---------------------------------------------------------------------------------------------
// What the stack has built
// ---------------------------------------------------------------------------------------------

/** Every record case writes collections and records: slices 07 and 08. */
export const RECORD_SLICES = ['07', '08'] as const;

/** Skips every case of the calling file until the stack has built RECORD_SLICES. */
export function gateOnRecordSlices(): void {
  test.skip(!slicesBuilt(...RECORD_SLICES), runsWhen(...RECORD_SLICES));
}

// ---------------------------------------------------------------------------------------------
// Callers
// ---------------------------------------------------------------------------------------------

/** The tenant A admin (API_TOKEN) every case writes as. */
export const tenantA: Client = admin;

/** A tenant A user without the setup permissions (MEMBER_TOKEN, spec C34), or null. */
export const memberA: Client | null = member;

/** The same base URL with another credential (a bad credential case). */
export function withToken(client: Client, token: string): Client {
  return { label: `${client.label} with another token`, base: client.base, token };
}

// ---------------------------------------------------------------------------------------------
// HTTP
// ---------------------------------------------------------------------------------------------

export interface ApiResult {
  readonly status: number;
  readonly headers: Record<string, string>;
  /** Parsed JSON object; `{}` for an empty body; `{ raw }` when the body is not JSON. */
  readonly body: Record<string, unknown>;
  /** The body as received. */
  readonly text: string;
}

export interface Resource {
  readonly id: string;
  readonly type: string;
  readonly attributes: Record<string, unknown>;
  readonly relationships: Record<string, unknown> | undefined;
}

export interface ApiError {
  readonly status?: string;
  readonly code?: string;
  readonly title?: string;
  readonly detail?: string;
  readonly source?: { readonly pointer?: string; readonly parameter?: string };
  readonly meta?: Record<string, unknown>;
}

export type Method = 'GET' | 'POST' | 'PUT' | 'PATCH' | 'DELETE';

export interface CallOptions {
  readonly timeout?: number;
  /** A JSON body, sent as `application/vnd.api+json` unless `contentType` says otherwise. */
  readonly body?: unknown;
  /** A body sent as is (with `contentType`, default `application/vnd.api+json`). */
  readonly raw?: string;
  readonly contentType?: string;
  /** Default `application/vnd.api+json`. */
  readonly accept?: string;
  readonly headers?: Record<string, string>;
}

function authorization(client: Client): Record<string, string> {
  if (client.base === '') {
    throw new Error('API_BASE_URL is required (see ../README.md)');
  }
  return client.token === null || client.token === '' ? {} : { Authorization: `Bearer ${client.token}` };
}

/** One HTTP call. Never throws on a status. */
export async function call(
  request: APIRequestContext,
  client: Client,
  method: Method,
  path: string,
  options: CallOptions = {},
): Promise<ApiResult> {
  const headers: Record<string, string> = {
    Accept: options.accept ?? 'application/vnd.api+json',
    ...(options.headers ?? {}),
    ...authorization(client),
  };
  let data: string | Buffer | undefined;
  if (options.raw !== undefined) {
    // As bytes: Playwright re-encodes a string that is not valid JSON as a JSON string when the
    // Content-Type is a JSON type, so a malformed body would arrive as `"{\"data\":"`.
    data = Buffer.from(options.raw, 'utf8');
    headers['Content-Type'] = options.contentType ?? 'application/vnd.api+json';
  } else if (options.body !== undefined) {
    data = JSON.stringify(options.body);
    headers['Content-Type'] = options.contentType ?? 'application/vnd.api+json';
  }
  const response = await request.fetch(`${client.base}${path}`, { method, headers, data, failOnStatusCode: false, timeout: options.timeout });
  return toResult(response.status(), response.headers(), await response.text());
}

function toResult(status: number, headers: Record<string, string>, text: string): ApiResult {
  let parsed: unknown = {};
  if (text.trim() !== '') {
    try {
      parsed = JSON.parse(text);
    } catch {
      parsed = { raw: text };
    }
  }
  return { status, headers, body: isRecord(parsed) ? parsed : { value: parsed }, text };
}

/**
 * A write with a body and no `Content-Type` header (spec R33). Playwright's request API always
 * adds one, so this uses Node's `fetch`, which adds none for a byte body.
 */
export async function callWithoutContentType(
  client: Client,
  method: 'POST' | 'PATCH',
  path: string,
  body: string,
): Promise<ApiResult> {
  const headers: Record<string, string> = {
    Accept: 'application/vnd.api+json',
    ...authorization(client),
  };
  const response = await fetch(`${client.base}${path}`, {
    method,
    headers,
    body: new TextEncoder().encode(body),
    signal: AbortSignal.timeout(30_000),
  });
  const answerHeaders: Record<string, string> = {};
  response.headers.forEach((value, name) => {
    answerHeaders[name] = value;
  });
  return toResult(response.status, answerHeaders, await response.text());
}

/** A short, readable dump of a reply for assertion messages. */
export function show(result: ApiResult): string {
  return `${result.status} ${result.text.slice(0, 2000)}`;
}

function toResource(item: Record<string, unknown>): Resource {
  return {
    id: String(item.id),
    type: String(item.type),
    attributes: isRecord(item.attributes) ? item.attributes : {},
    relationships: isRecord(item.relationships) ? item.relationships : undefined,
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

export function errorsOf(result: ApiResult): ApiError[] {
  const errors = result.body.errors;
  return Array.isArray(errors) ? (errors.filter(isRecord) as ApiError[]) : [];
}

/** The one error with `code`; fails the test when absent. */
export function errorWithCode(result: ApiResult, code: string): ApiError {
  const match = errorsOf(result).find((error) => error.code === code);
  expect(match, `${code} in ${show(result)}`).toBeDefined();
  return match as ApiError;
}

/** Asserts the status and that some error has `code`; returns that error. */
export function expectError(result: ApiResult, status: number, code: string): ApiError {
  expect(result.status, show(result)).toBe(status);
  return errorWithCode(result, code);
}

/** The envelope every error answer has (spec R31): checked on every entry. */
export function expectEnvelope(result: ApiResult): void {
  const errors = errorsOf(result);
  expect(errors.length, `an errors array in ${show(result)}`).toBeGreaterThan(0);
  for (const error of errors) {
    expect(error.status, `status in ${show(result)}`).toBe(String(result.status));
    expect(typeof error.code === 'string' && error.code !== '', `code in ${show(result)}`).toBe(true);
    expect(typeof error.title === 'string' && error.title !== '', `title in ${show(result)}`).toBe(true);
    expect(typeof error.detail === 'string' && error.detail !== '', `detail in ${show(result)}`).toBe(true);
    const requestId = error.meta?.requestId;
    expect(typeof requestId === 'string' && requestId !== '', `meta.requestId in ${show(result)}`).toBe(true);
  }
}

/** The media type of a reply's Content-Type, without parameters (`; charset=…`). */
export function mediaTypeOf(result: ApiResult): string {
  return (result.headers['content-type'] ?? '').split(';')[0].trim();
}

/** What one `errors[]` entry must carry (`expectEntry`). */
export interface EntryExpectation {
  readonly code: string;
  readonly title: string;
  /** Exact text; omitted: any non-empty string. */
  readonly detail?: string;
  /** `source.pointer`. With no `pointer`, the entry must have no `source`. */
  readonly pointer?: string;
  /** Further `meta` members the entry must have (toMatchObject). */
  readonly meta?: Record<string, unknown>;
}

/**
 * Asserts the status, the JSON:API media type and an `errors` array of exactly `count` entries;
 * returns the entries.
 */
export function expectErrors(result: ApiResult, status: number, count: number): ApiError[] {
  expect(result.status, show(result)).toBe(status);
  expect(mediaTypeOf(result), show(result)).toBe('application/vnd.api+json');
  const errors = errorsOf(result);
  expect(Array.isArray(result.body.errors), `an errors array in ${show(result)}`).toBe(true);
  expect(errors.length, show(result)).toBe(count);
  return errors;
}

/**
 * Asserts one `errors[]` entry exactly: `status` is the HTTP status as a string, `code`, `title`,
 * `detail` (never empty), `source` (only `pointer`, or none), a non-empty `meta.requestId` (spec
 * R31) and any further `meta`.
 */
export function expectEntry(entry: ApiError | undefined, status: number, expected: EntryExpectation): void {
  const where = `error entry ${JSON.stringify(entry)}`;
  expect(entry, `an entry with ${expected.code}`).toBeDefined();
  const error = entry as ApiError;
  expect(error.status, `${where}: status is the HTTP status as a string`).toBe(String(status));
  expect(error.code, where).toBe(expected.code);
  expect(error.title, where).toBe(expected.title);
  expect(typeof error.detail === 'string' && error.detail !== '', `${where}: detail is never empty`).toBe(true);
  if (expected.detail !== undefined) {
    expect(error.detail, where).toBe(expected.detail);
  }
  if (expected.pointer === undefined) {
    expect(error.source, `${where}: no source`).toBeUndefined();
  } else {
    expect(error.source, where).toEqual({ pointer: expected.pointer });
  }
  const requestId = error.meta?.requestId;
  expect(typeof requestId === 'string' && requestId !== '', `${where}: meta.requestId`).toBe(true);
  if (expected.meta !== undefined) {
    expect(error.meta, where).toMatchObject(expected.meta);
  }
}

/** Asserts a reply with exactly one error entry, checked with `expectEntry`; returns it. */
export function expectOneError(result: ApiResult, status: number, expected: EntryExpectation): ApiError {
  const [entry] = expectErrors(result, status, 1);
  expectEntry(entry, status, expected);
  return entry;
}

/** The entries of an error reply by `source.pointer`. */
export function byPointer(errors: readonly ApiError[]): Map<string | undefined, ApiError> {
  return new Map(errors.map((error) => [error.source?.pointer, error]));
}

/** The relationship data of `field` on a resource: `{type, id}`, `null`, or undefined. */
export function relationshipData(resource: Resource, field: string): unknown {
  const entry = resource.relationships?.[field];
  return isRecord(entry) ? entry.data : undefined;
}

/**
 * An RFC 3339 instant in microseconds since the epoch, its fraction rounded to six digits; NaN if
 * it is not one. How many fraction digits Kelta Next prints is not part of its contract (spec
 * p1/08 C32).
 */
function instantMicros(value: unknown): number {
  const match = /^(\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2})(?:\.(\d+))?(Z|[+-]\d{2}:\d{2})$/.exec(String(value));
  if (match === null) {
    return Number.NaN;
  }
  return Date.parse(`${match[1]}${match[3]}`) * 1000 + Math.round(Number(`0.${match[2] ?? '0'}`) * 1e6);
}

/** Asserts two served times are the same instant, to the microsecond (spec p1/08 C32). */
export function expectSameInstant(actual: unknown, expected: unknown, what: string): void {
  const difference = Math.abs(instantMicros(actual) - instantMicros(expected));
  expect(difference, `${what}: ${String(actual)} is ${String(expected)}`).toBeLessThanOrEqual(1);
}

/** The ids of a list answer, in order. */
export function idsOf(result: ApiResult): string[] {
  return resourcesOf(result).map((resource) => resource.id);
}

/** A list answer's `meta` object. */
export function metaOf(result: ApiResult): Record<string, unknown> {
  const meta = result.body.meta;
  expect(isRecord(meta), `meta in ${show(result)}`).toBe(true);
  return meta as Record<string, unknown>;
}

/**
 * A list answer's paging metadata, `meta.page` (spec p2/40 D5: `number`, `size`, `total`,
 * `totalPages`, and `requestedSize`/`clamped` when the size was clamped).
 */
export function pageOf(result: ApiResult): Record<string, unknown> {
  const page = metaOf(result).page;
  expect(isRecord(page), `meta.page in ${show(result)}`).toBe(true);
  return page as Record<string, unknown>;
}

/** The id a to-one relationship of a resource links (`null` for `data: null`, undefined when absent). */
export function relatedIdOf(resource: Resource, field: string): string | null | undefined {
  const data = relationshipData(resource, field);
  if (data === null) return null;
  return isRecord(data) && typeof data.id === 'string' ? data.id : undefined;
}

/** A list answer's `links` object. */
export function linksOf(result: ApiResult): Record<string, unknown> {
  const links = result.body.links;
  expect(isRecord(links), `links in ${show(result)}`).toBe(true);
  return links as Record<string, unknown>;
}

/** A wire id (kn-dev spec p10/09 R1): three lowercase letters, `_`, 22 base-62 characters. */
export const WIRE_ID = /^[a-z]{3}_[0-9A-Za-z]{22}$/;
/** A UUID in its canonical 36-character form (a claim, a plain UUID field). */
export const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
/** A quoted opaque entity tag. */
export const ETAG = /^"[A-Za-z0-9_-]+"$/;

/** A UUID no record has. */
export const MISSING_ID = wire('rec', '00000000-0000-4000-8000-000000000999');

// ---------------------------------------------------------------------------------------------
// Collections and fields
// ---------------------------------------------------------------------------------------------

/** A field to create: POST /api/fields attributes (`type` is sent as `fieldType`), plus JSON:API relationships if any. */
export interface FieldInput {
  readonly name: string;
  readonly type: string;
  readonly relationships?: Record<string, unknown>;
  readonly [attribute: string]: unknown;
}

export interface UserCollection {
  /** Only the exact optional fixture grant made for this collection. */
  readonly recordAccessGrant?: string;
  readonly id: string;
  readonly name: string;
  /** Field name to field id, for the fields this helper created. */
  readonly fieldIds: Record<string, string>;
}

/** The `referenceCollectionId` relationship of a LOOKUP or MASTER_DETAIL field. */
export function targetOf(collectionId: string): Record<string, unknown> {
  return { referenceCollectionId: { data: { type: 'collections', id: collectionId } } };
}

/** A field value constraint that refuses exactly "INVALID" (the router goldens' fake rule). */
export const NOT_INVALID = { pattern: '^(?!INVALID$).*$' };

/** The collection definition's field names (empty when it is not served; spec p2/40 → `collection-definitions`). */
async function schemaFieldNames(request: APIRequestContext, client: Client, collection: string): Promise<string[]> {
  const schema = await call(request, client, 'GET', `/api/collection-definitions/${collection}`);
  const data = schema.body.data;
  const fields = isRecord(data) && isRecord(data.attributes) ? data.attributes.fields : undefined;
  return schema.status === 200 && Array.isArray(fields) ? fields.filter(isRecord).map((field) => String(field.name)) : [];
}

/** Waits until every replica serves the collection's record route and lists `names` in its schema. */
async function waitForFields(
  request: APIRequestContext,
  client: Client,
  collection: string,
  names: readonly string[],
  recordRoute = true,
): Promise<void> {
  if (recordRoute) await eventually(`record route /api/${collection}`, async () => {
    return (await call(request, client, 'GET', `/api/${collection}?page[size]=1`)).status === 200;
  });
  if (!recordRoute && names.length === 0) await eventually(`definition metadata ${collection}`, async () => {
    return (await call(request, client, 'GET', `/api/collection-definitions/${collection}`)).status === 200;
  });
  if (names.length > 0) {
    await eventually(`schema of ${collection} lists ${names.join(', ')}`, async () => {
      const listed = await schemaFieldNames(request, client, collection);
      return names.every((name) => listed.includes(name));
    });
  }
}

/** POST /api/fields on `collectionId`; returns the reply, asserting nothing. */
export function postField(
  request: APIRequestContext,
  client: Client,
  collectionId: string,
  field: FieldInput,
): Promise<ApiResult> {
  const { relationships, type, ...attributes } = field;
  const data: Record<string, unknown> = {
    type: 'fields',
    attributes: { displayName: attributes.name, fieldType: type, ...attributes },
    relationships: { collectionId: { data: { type: 'collections', id: collectionId } }, ...(relationships ?? {}) },
  };
  return call(request, client, 'POST', '/api/fields', { body: { data } });
}

/**
 * Creates the user collection `name` with `fields` and waits until every replica serves it
 * (`wait` false: no wait, for the spec C21 case). ./collections.ts's `createUserCollection` makes
 * up the name and always waits.
 */
export async function createNamedCollection(
  request: APIRequestContext,
  client: Client,
  name: string,
  fields: readonly FieldInput[],
  wait = true,
  recordAccess?: RecordAccess,
): Promise<UserCollection> {
  // Kn-dev spec p10/09 R7: a collection's `idPrefix` is required; a clash with another is retried.
  let created: ApiResult | undefined;
  for (let salt = 0; salt < 8; salt += 1) {
    created = await call(request, client, 'POST', '/api/collections', {
      body: { data: { type: 'collections', attributes: { name, displayName: `Acc ${name}`, idPrefix: idPrefixFor(name, salt) } } },
    });
    if (created.status !== 409) break;
  }
  if (!created) throw new Error('unreachable');
  expect(created.status, `create collection ${name}: ${show(created)}`).toBe(201);
  const id = resourceOf(created).id;
  const getDefinition = (path: string, timeout: number) => call(request, client, 'GET', path, { timeout });
  if (wait) await waitForOwnedDefinition(getDefinition, { id, name });
  // Grant BEFORE adding fields: wait=false retains the immediate-new-field assertion.
  const recordAccessGrant = await grantOwnedRecordAccess((method, path, body) => call(request, client, method, path, body === undefined ? {} : {body}), eventually, sliceBuilt('p2/14'), {id,name}, recordAccess);
  const fieldIds: Record<string, string> = {};
  for (const field of fields) {
    const added = await postField(request, client, id, field);
    expect(added.status, `create field ${field.name}: ${show(added)}`).toBe(201);
    fieldIds[field.name] = resourceOf(added).id;
    if (wait) await waitForOwnedDefinition(getDefinition, { id, name }, fieldIds);
  }
  if (wait) {
    await waitForFields(request, client, name, fields.map((field) => field.name));
  }
  return { id, name, fieldIds, ...(recordAccessGrant === undefined ? {} : {recordAccessGrant}) };
}

/**
 * Sets the collection's display field (PATCH /api/collections/{id}, `displayFieldId` as a
 * relationship: spec 07 C22; a reference field takes that form on both stacks, R20).
 */
export async function setDisplayField(
  request: APIRequestContext,
  client: Client,
  collection: UserCollection,
  field: string,
): Promise<void> {
  const reply = await call(request, client, 'PATCH', `/api/collections/${collection.id}`, {
    body: {
      data: {
        type: 'collections',
        id: collection.id,
        attributes: {},
        relationships: { displayFieldId: { data: { type: 'fields', id: collection.fieldIds[field] } } },
      },
    },
  });
  expect(reply.status, `display field of ${collection.name}: ${show(reply)}`).toBe(200);
}

/** Deletes a collection with `?confirmDestructive=true`; any status is accepted (cleanup). */
export async function deleteCollection(request: APIRequestContext, client: Client, collection: string | UserCollection): Promise<ApiResult> {
  const id = typeof collection === 'string' ? collection : collection.id;
  const recordAccessGrant = typeof collection === 'string' ? undefined : collection.recordAccessGrant;
  let cleanup: unknown;
  if (recordAccessGrant !== undefined) {
    try { await releaseOwnedRecordAccess((method, path, body) => call(request, client, method, path, body === undefined ? {} : {body}), eventually, recordAccessGrant); }
    catch (failure) { cleanup = failure; }
  }
  const result = await call(request, client, 'DELETE', `/api/collections/${id}?confirmDestructive=true`);
  if (cleanup !== undefined) throw cleanup;
  return result;
}

// ---------------------------------------------------------------------------------------------
// Records
// ---------------------------------------------------------------------------------------------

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
  return call(request, client, 'POST', `/api/${collection}`, { body: { data } });
}

/** Creates a record and returns it; fails the test unless the answer is 201. */
export async function createRecord(
  request: APIRequestContext,
  client: Client,
  collection: string,
  attributes: Record<string, unknown>,
  relationships?: Record<string, unknown>,
): Promise<Resource> {
  const reply = await postRecord(request, client, collection, attributes, relationships);
  expect(reply.status, `seed ${collection}: ${show(reply)}`).toBe(201);
  return resourceOf(reply);
}

/** PATCH /api/<collection>/<id> with attributes (and relationships, if given). */
export function patchRecord(
  request: APIRequestContext,
  client: Client,
  collection: string,
  id: string,
  attributes: Record<string, unknown>,
  options: { relationships?: Record<string, unknown>; headers?: Record<string, string>; method?: 'PATCH' | 'PUT' } = {},
): Promise<ApiResult> {
  const data: Record<string, unknown> = { type: collection, id, attributes };
  if (options.relationships !== undefined) {
    data.relationships = options.relationships;
  }
  return call(request, client, options.method ?? 'PATCH', `/api/${collection}/${id}`, {
    body: { data },
    headers: options.headers,
  });
}

// ---------------------------------------------------------------------------------------------
// The record fixture (Phase 1 field types only)
// ---------------------------------------------------------------------------------------------

/**
 * Three user collections:
 * - `<p>_regions`: name (STRING);
 * - `<p>_accounts`: name (STRING, refuses "INVALID"), slug (STRING, required, unique, the
 *   display field), score (INTEGER), active (BOOLEAN), opened (DATE), region (LOOKUP to regions);
 * - `<p>_contacts`: account (MASTER_DETAIL to accounts), firstName (STRING).
 */
export interface RecordFixture {
  readonly prefix: string;
  readonly regions: UserCollection;
  readonly accounts: UserCollection;
  readonly contacts: UserCollection;
}

export async function createRecordFixture(request: APIRequestContext, client: Client, prefix: string, recordAccess?: RecordAccess): Promise<RecordFixture> {
  const regions = await createNamedCollection(request, client, `${prefix}_regions`, [{ name: 'name', type: 'STRING' }], true, recordAccess);
  const accounts = await createNamedCollection(request, client, `${prefix}_accounts`, [
    { name: 'name', type: 'STRING', constraints: NOT_INVALID },
    { name: 'slug', type: 'STRING', required: true, uniqueConstraint: true },
    { name: 'score', type: 'INTEGER' },
    { name: 'active', type: 'BOOLEAN' },
    { name: 'opened', type: 'DATE' },
    { name: 'region', type: 'LOOKUP', relationshipName: 'Region', relationships: targetOf(regions.id) },
  ], true, recordAccess);
  await setDisplayField(request, client, accounts, 'slug');
  const contacts = await createNamedCollection(request, client, `${prefix}_contacts`, [
    { name: 'account', type: 'MASTER_DETAIL', relationshipName: 'Account', relationships: targetOf(accounts.id) },
    { name: 'firstName', type: 'STRING' },
  ], true, recordAccess);
  return { prefix, regions, accounts, contacts };
}

export async function deleteRecordFixture(request: APIRequestContext, client: Client, fx: RecordFixture | null): Promise<void> {
  if (fx === null) {
    return;
  }
  for (const collection of [fx.contacts, fx.accounts, fx.regions]) {
    await deleteCollection(request, client, collection);
  }
}

/** The seeded rows of a record fixture, by label. */
export type Seed = Record<string, Resource>;

/**
 * Seeds, one at a time so creation order is the default list order (spec R11):
 *   reg-1 North, reg-2 South;
 *   acme      name Acme,      score 10,   active true,  opened 2026-01-15, region reg-1;
 *   beta      name Beta,      score null, active false, opened null,       region null;
 *   gamma     name Gamma,     score 30,   active true,  opened 2026-03-01, region reg-2;
 *   acmelabs  name acme labs, score 20,   active false, opened 2026-02-01, region null;
 *   con-1, con-2 under acme; con-3 under beta.
 */
export async function seedRecordFixture(request: APIRequestContext, client: Client, fx: RecordFixture): Promise<Seed> {
  const seed: Seed = {};
  const region = (id: string) => ({ region: { data: { type: fx.regions.name, id } } });
  seed['reg-1'] = await createRecord(request, client, fx.regions.name, { name: 'North' });
  seed['reg-2'] = await createRecord(request, client, fx.regions.name, { name: 'South' });
  seed.acme = await createRecord(
    request, client, fx.accounts.name,
    { name: 'Acme', slug: 'acme', score: 10, active: true, opened: '2026-01-15' },
    region(seed['reg-1'].id),
  );
  seed.beta = await createRecord(request, client, fx.accounts.name, { name: 'Beta', slug: 'beta', active: false });
  seed.gamma = await createRecord(
    request, client, fx.accounts.name,
    { name: 'Gamma', slug: 'gamma', score: 30, active: true, opened: '2026-03-01' },
    region(seed['reg-2'].id),
  );
  seed.acmelabs = await createRecord(request, client, fx.accounts.name, {
    name: 'acme labs', slug: 'acmelabs', score: 20, active: false, opened: '2026-02-01',
  });
  const account = (id: string) => ({ account: { data: { type: fx.accounts.name, id } } });
  seed['con-1'] = await createRecord(request, client, fx.contacts.name, { firstName: 'Ann' }, account(seed.acme.id));
  seed['con-2'] = await createRecord(request, client, fx.contacts.name, { firstName: 'Bob' }, account(seed.acme.id));
  seed['con-3'] = await createRecord(request, client, fx.contacts.name, { firstName: 'Cid' }, account(seed.beta.id));
  return seed;
}

/** The seed labels of a list answer's rows (an unknown id reads as itself). */
export function labelsOf(result: ApiResult, seed: Seed): string[] {
  const byId = new Map(Object.entries(seed).map(([label, resource]) => [resource.id, label]));
  return idsOf(result).map((id) => byId.get(id) ?? id);
}

/** The caller's user id (`GET /api/me`'s `principals` resource, spec p2/40). */
export async function ownUserId(request: APIRequestContext, client: Client): Promise<string> {
  const reply = await call(request, client, 'GET', '/api/me');
  expect(reply.status, show(reply)).toBe(200);
  return resourceOf(reply).id;
}
