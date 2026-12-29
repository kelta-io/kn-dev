import { waitForOwnedDefinition } from '../../support/owned-definition';
import { retryOwnedMetadataWrite } from '../../support/owned-metadata-write';
/**
 * P1.07 — shared environment and helpers for the collection and field specs in ../tests (spec:
 * kn-dev/specs/p1/07-collections-fields.md, reviewed 2026-11-01). Not a test file.
 *
 * Kelta Next only (spec §6): the collection and field admin API,
 * the wizard API and the schema endpoint may change (agent guide rule 2). R14 through a record is
 * ../tests/record-crud.spec.ts › each basic type round-trips through a record.
 *
 * Status (2026-11-01): none has run. Every case needs slices 07 (the rules, the DDL engine), 08
 * (the generic CRUD, router and error envelope that serve collections, fields and records; spec
 * Q14), 06 (tenant resolution, `/api/me`), 09a (the caller's token) and 10 (the edge), and skips
 * with "runs when 06 / 07 / 08 / 09a / 10 land" until KN_SLICES lists them
 * (gateOnCollectionSlices).
 *
 * The HTTP basics (clients, `call`, resources, errors, the slice gate) are ./tenancy.ts's.
 *
 * Fields are written with POST /api/fields, the field type as `fieldType` and the owning
 * collection as the `collectionId` relationship, and listed with
 * GET /api/fields?filter[collectionId][eq]=<id>: Phase 1 serves no child route and no
 * `?include=fields` (spec Q13). A LOOKUP or MASTER_DETAIL target goes in as the
 * `referenceCollectionId` relationship. Reference fields are relationships only (spec p2/40 D6):
 * read them with `relatedId`.
 *
 * Environment (on top of ./tenancy.ts's API_BASE_URL, API_TOKEN, KN_PHASE and KN_SLICES):
 *   READY_TIMEOUT_MS   optional. How long to wait for a definition change to show on every
 *                      replica (default 60000).
 *   WRITE_ROUNDS       optional. How many add-a-field-then-write rounds `fields.spec.ts › a new
 *                      field is writable at once` makes (default 20).
 */
import { expect, test, type APIRequestContext } from '@playwright/test';
import { grantOwnedRecordAccess, releaseOwnedRecordAccess, type RecordAccess } from '../../support/owned-record-access';
import { withCollectionPrefix } from '../../support/wire';
import { sliceBuilt } from './slices';
import {
  admin,
  call,
  relatedId,
  errorsOf,
  isRecord,
  resourceOf,
  resourcesOf,
  runsWhen,
  slicesBuilt,
  toResource,
  type ApiError,
  type ApiResult,
  type Client,
  type Resource,
} from './tenancy';

export {
  call,
  relatedId,
  errorsOf,
  isRecord,
  resourceOf,
  resourcesOf,
  runsWhen,
  slicesBuilt,
  type ApiError,
  type ApiResult,
  type Client,
  type Resource,
};

function optional(name: string): string | null {
  const value = process.env[name];
  return value === undefined || value.trim() === '' ? null : value.trim();
}

export const READY_TIMEOUT_MS = Number(optional('READY_TIMEOUT_MS') ?? '60000');
export const WRITE_ROUNDS = Number(optional('WRITE_ROUNDS') ?? '20');

// ---------------------------------------------------------------------------------------------
// What the stack has built
// ---------------------------------------------------------------------------------------------

/**
 * The Phase 1 slices every collection case needs: 07 (the rules and the DDL engine), 08 (the
 * generic CRUD, router and error envelope; spec Q14), 06 (tenant resolution), 09a (the caller's
 * token) and 10 (the edge in front of core).
 */
export const COLLECTION_SLICES = ['06', '07', '08', '09a', '10'] as const;

/** Skips every case of the calling file until the stack has built COLLECTION_SLICES. */
export function gateOnCollectionSlices(): void {
  test.skip(!slicesBuilt(...COLLECTION_SLICES), runsWhen(...COLLECTION_SLICES));
}

// ---------------------------------------------------------------------------------------------
// HTTP
// ---------------------------------------------------------------------------------------------

/** The tenant A admin (API_TOKEN) every case writes as. */
export const tenantA: Client = admin;

/** A short, readable dump of a reply for assertion messages. */
export function show(result: ApiResult): string {
  return `${result.status} ${JSON.stringify(result.body).slice(0, 2000)}`;
}

/** The `included` resources of a reply. */
export function includedOf(result: ApiResult): Resource[] {
  const included = result.body.included;
  return Array.isArray(included) ? included.filter(isRecord).map(toResource) : [];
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
  const { relationships, type, ...attributes } = field;
  const data: Record<string, unknown> = {
    type: 'fields',
    attributes: { displayName: attributes.name, fieldType: type, ...attributes },
    relationships: { collectionId: { data: { type: 'collections', id: collectionId } }, ...(relationships ?? {}) },
  };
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

/** The collection definition's field names (empty when it is not served; spec p2/40 → `collection-definitions`). */
export async function schemaFieldNames(request: APIRequestContext, client: Client, collection: string): Promise<string[]> {
  const schema = await call(request, client, 'GET', `/api/collection-definitions/${collection}`);
  const fields = definitionOf(schema).fields;
  return schema.status === 200 && Array.isArray(fields) ? fields.filter(isRecord).map((field) => String(field.name)) : [];
}

/** Waits until every replica serves the collection's record route and lists `names` in its schema. */
export async function waitForFields(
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

/**
 * Creates a user collection with `fields` through the admin API and waits until every replica
 * serves it. Kelta Next needs no wait (spec C1, C2, Q10); the wait keeps the setup of other cases
 * independent of that rule, which `fields.spec.ts › a new field is writable at once` checks.
 */
export async function createUserCollection(
  request: APIRequestContext,
  client: Client,
  fields: readonly FieldInput[] = [],
  attributes: Record<string, unknown> = {},
  options: { readonly recordAccess?: RecordAccess; readonly deferRecordRouteUntilAuthorized?: boolean } = {},
): Promise<UserCollection> {
  const name = typeof attributes.name === 'string' ? attributes.name : uniqueName();
  const create = (idPrefix: string) => retryOwnedMetadataWrite(() =>
    postCollection(request, client, { name, displayName: `Acc ${name}`, idPrefix, ...attributes }));
  const created = typeof attributes.idPrefix === 'string'
    ? await create(attributes.idPrefix)
    : await withCollectionPrefix(name, create);
  expect(created.status, `create collection ${name}: ${show(created)}`).toBe(201);
  const id = resourceOf(created).id;
  const getDefinition = (path: string, timeout: number) => call(request, client, 'GET', path, undefined, {}, timeout);
  await waitForOwnedDefinition(getDefinition, { id, name });
  const recordAccessGrant = await grantOwnedRecordAccess((method, path, body) => call(request, client, method, path, body), eventually, sliceBuilt('p2/14'), {id,name}, options.recordAccess);
  const fieldIds: Record<string, string> = {};
  for (const field of fields) {
    const added = await retryOwnedMetadataWrite(() => postField(request, client, id, field));
    expect(added.status, `create field ${field.name}: ${show(added)}`).toBe(201);
    fieldIds[field.name] = resourceOf(added).id;
    await waitForOwnedDefinition(getDefinition, { id, name }, fieldIds);
  }
  await waitForFields(request, client, name, fields.map((field) => field.name), !(sliceBuilt('p2/14') && options.deferRecordRouteUntilAuthorized));
  return { id, name, fieldIds, ...(recordAccessGrant === undefined ? {} : {recordAccessGrant}) };
}

/** Deletes a collection with `?confirmDestructive=true`; any status is accepted (cleanup). */
export async function deleteCollection(request: APIRequestContext, client: Client, collection: string | UserCollection): Promise<ApiResult> {
  const id = typeof collection === 'string' ? collection : collection.id;
  const recordAccessGrant = typeof collection === 'string' ? undefined : collection.recordAccessGrant;
  let cleanup: unknown;
  if (recordAccessGrant !== undefined) {
    try { await releaseOwnedRecordAccess((method, path, body) => call(request, client, method, path, body), eventually, recordAccessGrant); }
    catch (failure) { cleanup = failure; }
  }
  const result = await call(request, client, 'DELETE', `/api/collections/${id}?confirmDestructive=true`);
  if (cleanup !== undefined) throw cleanup;
  return result;
}

/** The attributes of a `collection-definitions` answer (`{}` when there is no resource). */
export function definitionOf(result: ApiResult): Record<string, unknown> {
  const data = result.body.data;
  return isRecord(data) && isRecord(data.attributes) ? data.attributes : {};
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

/** A `{ data: { type, id } }` relationship to a record. */
export function relationTo(collection: string, id: string): Record<string, unknown> {
  return { data: { type: collection, id } };
}

/** The four audit fields, in the order every collection lists them first (spec C16). */
export const AUDIT_FIELDS = ['createdAt', 'createdBy', 'updatedAt', 'updatedBy'] as const;
