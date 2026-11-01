/**
 * P1.08 — shared environment and helpers for the HTTP drafts in this folder
 * (spec: kn-dev/specs/p1/08-record-crud.md). Not a test file.
 *
 * Status: not yet run.
 *
 * The same helpers serve the `@contract` drafts (`api/`), which run on today's Kelta and on
 * Kelta Next, and the Kelta Next suites (`kn/api/`), which run on Kelta Next only. Nothing here
 * branches on the stack; `KELTA_NEXT` only lets a `@contract` case skip what Kelta Next serves
 * from a later phase. When a draft lands in kn-acceptance it uses that suite's own support
 * instead (README.md → Landing).
 *
 * Collections and fields are written with POST /api/collections and POST /api/fields with
 * `collectionId` (spec 07 Q13), a reference target as the `referenceCollectionId`
 * relationship: the shapes kn-acceptance's `api/support/collections.ts` uses on today's Kelta.
 * Only Phase 1 field types are used, so the fixture exists on both stacks (spec Q1).
 *
 * Environment:
 *   API_BASE_URL        required. Base URL up to, not including, "/api", for tenant A. Through
 *                       the gateway or edge that is "<host>/<tenant slug>".
 *   API_TOKEN           required. Bearer token (access token or PAT) of a tenant A admin.
 *   TENANT_B_BASE_URL   optional. The same for a second tenant B; the cross-tenant case skips
 *   TENANT_B_TOKEN      without both. TENANT_B_TOKEN is a tenant B admin.
 *   MEMBER_TOKEN        optional. Bearer token of a tenant A user who has API_ACCESS but neither
 *                       CUSTOMIZE_APPLICATION nor MODIFY_ALL_DATA; the permission case
 *                       (spec C34) skips without it.
 *   READY_TIMEOUT_MS    optional. How long to wait for a new collection or field to be usable
 *                       on every replica (default 60000). Kelta Next needs no wait (spec C21).
 *   KN_PHASE            optional. The highest phase the stack under test has built (default 1).
 *                       Every Kelta Next run sets it; a run on today's Kelta sets neither KN_PHASE
 *                       nor KN_SLICES (KELTA_NEXT below).
 *   KN_SLICES           optional. Comma-separated Phase 1 slices the stack has built, e.g.
 *                       "01,02,03,05,07,08". A case that needs a slice not listed skips with
 *                       "runs when … lands" (spec §6). Unset, or KN_PHASE 2 or later, means
 *                       every Phase 1 slice: the gate run, where nothing skips for this reason.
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
export const KN_PHASE = Number(optional('KN_PHASE') ?? '1');

/**
 * True on a Kelta Next run, which always sets KN_PHASE or KN_SLICES. A `@contract` case uses it
 * only to skip what Kelta Next serves from a later phase (spec C33), never to change what it
 * asserts.
 */
export const KELTA_NEXT = optional('KN_PHASE') !== null || optional('KN_SLICES') !== null;

// ---------------------------------------------------------------------------------------------
// What the stack has built
// ---------------------------------------------------------------------------------------------

/** "8" and "08" name the same slice; "9a" is "09a". */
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

/**
 * Every case here writes collections and records: slices 07 and 08. Slice 06 serves
 * `/api/me/identity`, which the audit case reads.
 */
export const HTTP_SLICES = ['07', '08'] as const;

// ---------------------------------------------------------------------------------------------
// HTTP
// ---------------------------------------------------------------------------------------------

export interface Client {
  readonly label: string;
  readonly base: string;
  /** Bearer token; empty for an anonymous caller (no Authorization header). */
  readonly token: string;
}

function trimBase(value: string): string {
  return value.replace(/\/+$/, '');
}

export const tenantA: Client = {
  label: 'tenant A admin',
  base: trimBase(required('API_BASE_URL')),
  token: required('API_TOKEN'),
};

const tenantBBase = optional('TENANT_B_BASE_URL');
const tenantBToken = optional('TENANT_B_TOKEN');
export const tenantB: Client | null =
  tenantBBase !== null && tenantBToken !== null
    ? { label: 'tenant B admin', base: trimBase(tenantBBase), token: tenantBToken }
    : null;

const memberToken = optional('MEMBER_TOKEN');
/** A tenant A user without the setup permissions (spec C34), or null. */
export const memberA: Client | null =
  memberToken === null ? null : { label: 'tenant A member', base: tenantA.base, token: memberToken };

/** The same base URL with no credential. */
export function anonymous(client: Client): Client {
  return { label: `anonymous on ${client.label}`, base: client.base, token: '' };
}

/** The same credential with `token` instead (a bad credential case). */
export function withToken(client: Client, token: string): Client {
  return { label: `${client.label} with another token`, base: client.base, token };
}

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

export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

export type Method = 'GET' | 'POST' | 'PUT' | 'PATCH' | 'DELETE';

export interface CallOptions {
  /** A JSON body, sent as `application/vnd.api+json` unless `contentType` says otherwise. */
  readonly body?: unknown;
  /** A body sent as is (with `contentType`, default `application/json`). */
  readonly raw?: string;
  readonly contentType?: string;
  /** Default `application/vnd.api+json, application/json`. */
  readonly accept?: string;
  readonly headers?: Record<string, string>;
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
    Accept: options.accept ?? 'application/vnd.api+json, application/json',
    ...(options.headers ?? {}),
  };
  if (client.token !== '') {
    headers.Authorization = `Bearer ${client.token}`;
  }
  let data: string | undefined;
  if (options.raw !== undefined) {
    data = options.raw;
    headers['Content-Type'] = options.contentType ?? 'application/json';
  } else if (options.body !== undefined) {
    data = JSON.stringify(options.body);
    headers['Content-Type'] = options.contentType ?? 'application/vnd.api+json';
  }
  const response = await request.fetch(`${client.base}${path}`, {
    method,
    headers,
    data,
    failOnStatusCode: false,
  });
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
  const headers: Record<string, string> = { Accept: 'application/vnd.api+json, application/json' };
  if (client.token !== '') {
    headers.Authorization = `Bearer ${client.token}`;
  }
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

/** A list answer's `links` object. */
export function linksOf(result: ApiResult): Record<string, unknown> {
  const links = result.body.links;
  expect(isRecord(links), `links in ${show(result)}`).toBe(true);
  return links as Record<string, unknown>;
}

/** RFC 3339 / ISO-8601 instant in UTC. */
export const INSTANT = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d{1,9})?Z$/;
/** A UUID in its canonical 36-character form (v4 today, v7 on Kelta Next). */
export const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
/** A quoted opaque entity tag. */
export const ETAG = /^"[A-Za-z0-9_-]+"$/;

/** The ETag rule of spec R29: the served `updatedAt`, base64url without padding, quoted. */
export function etagOf(updatedAt: unknown): string {
  return `"${Buffer.from(String(updatedAt), 'utf8').toString('base64url')}"`;
}

/** A UUID no record has. */
export const MISSING_ID = '00000000-0000-4000-8000-000000000999';

/** A name no other run uses: `<prefix>_<time>_<random>`, lower-case letters, digits and `_`. */
export function uniqueName(prefix = 'acc_p108'): string {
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
// Collections and fields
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

/** A field value constraint that refuses exactly "INVALID" (the router goldens' fake rule). */
export const NOT_INVALID = { pattern: '^(?!INVALID$).*$' };

/** The schema endpoint's field names (empty when it is not served). */
async function schemaFieldNames(request: APIRequestContext, client: Client, collection: string): Promise<string[]> {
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
  return call(request, client, 'POST', '/api/fields', { body: { data } });
}

/**
 * Creates a user collection with `fields` and waits until every replica serves it (`wait`
 * false: no wait, for the spec C21 case).
 */
export async function createUserCollection(
  request: APIRequestContext,
  client: Client,
  name: string,
  fields: readonly FieldInput[],
  wait = true,
): Promise<UserCollection> {
  const created = await call(request, client, 'POST', '/api/collections', {
    body: { data: { type: 'collections', attributes: { name, displayName: `Acc ${name}` } } },
  });
  expect(created.status, `create collection ${name}: ${show(created)}`).toBe(201);
  const id = resourceOf(created).id;
  const fieldIds: Record<string, string> = {};
  for (const field of fields) {
    const added = await postField(request, client, id, field);
    expect(added.status, `create field ${field.name}: ${show(added)}`).toBe(201);
    fieldIds[field.name] = resourceOf(added).id;
  }
  if (wait) {
    await waitForFields(request, client, name, fields.map((field) => field.name));
  }
  return { id, name, fieldIds };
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

/** Deletes a collection with `?force=true`; any status is accepted (cleanup). */
export function deleteCollection(request: APIRequestContext, client: Client, id: string): Promise<ApiResult> {
  return call(request, client, 'DELETE', `/api/collections/${id}?force=true`);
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

/** The relationship data of `field` on a resource: `{type, id}`, `null`, or undefined. */
export function relationshipData(resource: Resource, field: string): unknown {
  const entry = resource.relationships?.[field];
  return isRecord(entry) ? entry.data : undefined;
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

export async function createRecordFixture(request: APIRequestContext, client: Client, prefix: string): Promise<RecordFixture> {
  const regions = await createUserCollection(request, client, `${prefix}_regions`, [{ name: 'name', type: 'STRING' }]);
  const accounts = await createUserCollection(request, client, `${prefix}_accounts`, [
    { name: 'name', type: 'STRING', constraints: NOT_INVALID },
    { name: 'slug', type: 'STRING', required: true, uniqueConstraint: true },
    { name: 'score', type: 'INTEGER' },
    { name: 'active', type: 'BOOLEAN' },
    { name: 'opened', type: 'DATE' },
    { name: 'region', type: 'LOOKUP', relationshipName: 'Region', relationships: targetOf(regions.id) },
  ]);
  await setDisplayField(request, client, accounts, 'slug');
  const contacts = await createUserCollection(request, client, `${prefix}_contacts`, [
    { name: 'account', type: 'MASTER_DETAIL', relationshipName: 'Account', relationships: targetOf(accounts.id) },
    { name: 'firstName', type: 'STRING' },
  ]);
  return { prefix, regions, accounts, contacts };
}

export async function deleteRecordFixture(request: APIRequestContext, client: Client, fx: RecordFixture | null): Promise<void> {
  if (fx === null) {
    return;
  }
  for (const collection of [fx.contacts, fx.accounts, fx.regions]) {
    await deleteCollection(request, client, collection.id);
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

/** The caller's user id (`GET /api/me/identity`, spec 06). */
export async function ownUserId(request: APIRequestContext, client: Client): Promise<string> {
  const reply = await call(request, client, 'GET', '/api/me/identity');
  expect(reply.status, show(reply)).toBe(200);
  const userId = reply.body.userId;
  expect(typeof userId, show(reply)).toBe('string');
  return String(userId);
}
