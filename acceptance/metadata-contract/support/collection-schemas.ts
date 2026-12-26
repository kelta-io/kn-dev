import { waitForOwnedDefinition } from '../../support/owned-definition';
/**
 * P2.10 — the collection schema as the suite sees it (kn-dev spec specs/p2/10-sdk.md → The
 * collection schema, K1–K8). Not a test file.
 *
 * Every collection's JSON Schema is the `schema` attribute of its `collection-definitions`
 * resource (spec p2/40), written by spec p2/08's generator. `@kn/sdk` generates record types from
 * it, so the record API must agree with it (K7): a by-id `x-kn-ref` property is a relationship,
 * every other property an attribute, plus the four audit members of the record envelope.
 *
 * schemas/collection-type-schema.v1.schema.json and config-type-schema.v1.schema.json are
 * kn-protocol's at 2b78014 (kelta-io/kn-protocol#29): copy them again when they change.
 */
import { withCollectionPrefix } from '../../support/wire';
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { expect, type APIRequestContext } from '@playwright/test';
import type { ValidateFunction } from 'ajv/dist/2020.js';
import { call, isRecord, resourceOf, show, uniqueName, type ApiResult } from './api';
import { registerEmbeddedResources } from './compound-schema';
import { newAjv, sha256Hex, type JsonObject } from './config';
import { grantOwnedRecordAccess, releaseOwnedRecordAccess } from '../../support/owned-record-access';
import { sliceBuilt } from './slices';

type Json = null | boolean | number | string | Json[] | { [key: string]: Json };

const here = dirname(fileURLToPath(import.meta.url));
const vendored = (name: string): JsonObject => JSON.parse(readFileSync(join(here, '..', 'schemas', name), 'utf8')) as JsonObject;

const metaAjv = newAjv();
metaAjv.addSchema(vendored('config-type-schema.v1.schema.json'));
metaAjv.addSchema(vendored('collection-type-schema.v1.schema.json'));

/** kn-protocol's `collection-type-schema.v1`: the meta-schema of every collection schema. */
export function collectionTypeSchemaCheck(): ValidateFunction {
  const fn = metaAjv.getSchema('https://schemas.kelta.io/kn-protocol/schemas/metadata/collection-type-schema.v1.schema.json');
  if (fn === undefined) throw new Error('collection-type-schema.v1 is not vendored');
  return fn;
}

/** The record envelope (openapi/core/records.yaml, spec p2/40 D6): never schema properties. */
export const AUDIT_ATTRIBUTES = ['createdAt', 'updatedAt'] as const;
export const AUDIT_RELATIONSHIPS = ['createdBy', 'updatedBy'] as const;
/**
 * Computed attributes a record extension adds to every answer (kn-core `RecordExtension`): not
 * fields of the collection, so not in its schema. Their contract is kn-protocol's resource schema
 * (tenant-modules: schemas/modules/tenant-module.v1.schema.json, spec p4/04 C20, C31; p4/05 C17).
 */
export const COMPUTED_ATTRIBUTES: Readonly<Record<string, readonly string[]>> = {
  'tenant-modules': ['resolvedSettings', 'health', 'deadLetters'],
  // P3/14 C14: computed public URL, outside the collection's schema and config item.
  flows: ['webhookUrl'],
};

export interface Definition {
  readonly name: string;
  readonly schema: JsonObject;
  readonly schemaHash: string;
}

/** The suite's API_BASE_URL path (`/<slug>`): links are `/<slug>/api/…` (spec p2/40 D8). */
function basePath(): string {
  const base = process.env.API_BASE_URL ?? '';
  return new URL(base.endsWith('/') ? base.slice(0, -1) : base).pathname.replace(/\/+$/, '');
}

/** A link of an answer, as a path `call` takes (relative to API_BASE_URL). */
export function linkPath(link: string): string {
  const base = process.env.API_BASE_URL ?? 'http://invalid';
  const url = new URL(link, base);
  const prefix = basePath();
  expect(url.pathname.startsWith(`${prefix}/api/`), `link ${link} is under ${prefix}/api/`).toBe(true);
  return `${url.pathname.slice(prefix.length)}${url.search}`;
}

function definitionOf(item: unknown): Definition {
  expect(isRecord(item), `a resource: ${JSON.stringify(item)}`).toBe(true);
  const r = item as Record<string, unknown>;
  const attributes = isRecord(r.attributes) ? r.attributes : {};
  expect(r.type).toBe('collection-definitions');
  expect(isRecord(attributes.schema), `${String(r.id)} has a schema`).toBe(true);
  expect(attributes.schemaHash, `${String(r.id)} has a schemaHash`).toMatch(/^[0-9a-f]{64}$/);
  return { name: String(r.id), schema: attributes.schema as JsonObject, schemaHash: String(attributes.schemaHash) };
}

/** Every page of `path` (a collection read), following `links.next`; at most 100 pages. */
export async function allPages(request: APIRequestContext, path: string): Promise<{ pages: ApiResult[]; data: unknown[] }> {
  const pages: ApiResult[] = [];
  const data: unknown[] = [];
  let next: string | null = path;
  while (next !== null && pages.length < 100) {
    const page = await call(request, 'GET', next);
    expect(page.status, show(page)).toBe(200);
    pages.push(page);
    expect(Array.isArray(page.body.data), show(page)).toBe(true);
    data.push(...(page.body.data as unknown[]));
    const links = isRecord(page.body.links) ? page.body.links : {};
    next = typeof links.next === 'string' ? linkPath(links.next) : null;
  }
  return { pages, data };
}

/** `GET /api/collection-definitions`, every page (K5). */
export async function definitions(request: APIRequestContext): Promise<Definition[]> {
  const { data } = await allPages(request, '/api/collection-definitions?page[size]=50');
  return data.map(definitionOf);
}

/** `GET /api/collection-definitions/{name}` (K1). */
export async function definition(request: APIRequestContext, name: string): Promise<Definition> {
  const result = await call(request, 'GET', `/api/collection-definitions/${encodeURIComponent(name)}`);
  expect(result.status, show(result)).toBe(200);
  return definitionOf(result.body.data);
}

/** The canonical compact form (spec p2/08): keys sorted by code point, no whitespace. Integers only. */
export function canonicalCompact(value: Json): string {
  if (value === null || typeof value === 'boolean' || typeof value === 'string') return JSON.stringify(value);
  if (typeof value === 'number') {
    if (!Number.isInteger(value)) throw new Error(`canonicalCompact: ${value} is not an integer (Java's Double.toString form is kn-core's unit test's)`);
    return String(value);
  }
  if (Array.isArray(value)) return `[${value.map(canonicalCompact).join(',')}]`;
  const keys = Object.keys(value).sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));
  return `{${keys.map((k) => `${JSON.stringify(k)}:${canonicalCompact(value[k] as Json)}`).join(',')}}`;
}

export function schemaHashOf(schema: JsonObject): string {
  return sha256Hex(canonicalCompact(schema as Json));
}

/** How a collection's records look, derived from its schema alone (K7). */
export interface RecordForm {
  /** Schema properties served as attributes (everything but by-id references). */
  readonly attributes: string[];
  /** By-id references: relationship name → target type. */
  readonly relationships: Map<string, string>;
  /**
   * Polymorphic references (a `LOOKUP` with a `typeField` and no `collection`, spec p3/11 C3):
   * the schema gives no `x-kn-ref`, since the target type is the sibling field's value. Each is
   * served as a relationship whose linkage type is that value; with no type to link to (an empty
   * sibling), core serves it as a null attribute.
   */
  readonly polymorphic: Set<string>;
  /** Validates a record's attributes with nulls and the audit members removed. */
  readonly checkAttributes: ValidateFunction;
}

/** A `LOOKUP` whose schema names no target: the target type is a sibling field's value. */
function isPolymorphic(property: Json): boolean {
  return isRecord(property) && property['x-kn-field-type'] === 'LOOKUP' && property['x-kn-ref'] === undefined;
}

function byIdTarget(property: Json): string | null {
  if (!isRecord(property)) return null;
  const ref = property['x-kn-ref'];
  return isRecord(ref) && ref.by === 'id' && typeof ref.type === 'string' ? ref.type : null;
}

export function recordFormOf(schema: JsonObject): RecordForm {
  const properties = isRecord(schema.properties) ? (schema.properties as JsonObject) : {};
  const attributes: string[] = [];
  const relationships = new Map<string, string>();
  const polymorphic = new Set<string>();
  const attributeProperties: JsonObject = {};
  for (const [name, property] of Object.entries(properties)) {
    const target = byIdTarget(property);
    if (isPolymorphic(property)) {
      polymorphic.add(name);
    } else if (target === null) {
      attributes.push(name);
      attributeProperties[name] = property;
    } else {
      relationships.set(name, target);
    }
  }
  const required = (Array.isArray(schema.required) ? (schema.required as string[]) : []).filter((n) => n in attributeProperties);
  const { $id: _id, ...rest } = schema;
  const attributesSchema: JsonObject = { ...rest, properties: attributeProperties, required };
  // A compound schema (a config type that embeds another resource by `$id`) compiles with its
  // embedded resources registered first, as the config tests do.
  const ajv = newAjv();
  registerEmbeddedResources(ajv, attributesSchema);
  return { attributes, relationships, polymorphic, checkAttributes: ajv.compile(attributesSchema) };
}

/** Every way `resource` (a record of `collection`) disagrees with `form`; empty when it agrees. */
export function disagreements(collection: string, form: RecordForm, resource: unknown): string[] {
  const problems: string[] = [];
  if (!isRecord(resource)) return [`${collection}: not a resource`];
  const where = `${collection}/${String(resource.id)}`;
  if (resource.type !== collection) problems.push(`${where}: type ${String(resource.type)}`);
  const computed = COMPUTED_ATTRIBUTES[collection] ?? [];
  const attributes = Object.fromEntries(
    Object.entries(isRecord(resource.attributes) ? resource.attributes : {}).filter(([name]) => !computed.includes(name)),
  );
  const relationships = isRecord(resource.relationships) ? resource.relationships : {};
  // A polymorphic reference with no target type is a null attribute; otherwise a relationship.
  const untyped = [...form.polymorphic].filter((name) => name in attributes && attributes[name] === null);
  const expectedAttributes = [...form.attributes, ...untyped, ...AUDIT_ATTRIBUTES].sort();
  const servedAttributes = Object.keys(attributes).sort();
  if (JSON.stringify(servedAttributes) !== JSON.stringify(expectedAttributes)) {
    problems.push(`${where}: attributes ${JSON.stringify(servedAttributes)}, schema says ${JSON.stringify(expectedAttributes)}`);
  }
  const typed = [...form.polymorphic].filter((name) => !untyped.includes(name));
  const expectedRelationships = [...form.relationships.keys(), ...typed, ...AUDIT_RELATIONSHIPS].sort();
  // A relationship with links and no linkage is navigation to a child collection (a collection's
  // `fields`, a profile's grants), not a field of the record: the schema lists the linkage ones.
  const servedRelationships = Object.keys(relationships)
    .filter((name) => !(isRecord(relationships[name]) && !('data' in (relationships[name] as object)) && 'links' in (relationships[name] as object)))
    .sort();
  if (JSON.stringify(servedRelationships) !== JSON.stringify(expectedRelationships)) {
    problems.push(`${where}: relationships ${JSON.stringify(servedRelationships)}, schema says ${JSON.stringify(expectedRelationships)}`);
  }
  const targets = new Map<string, string>([...form.relationships, ['createdBy', 'users'], ['updatedBy', 'users']]);
  for (const [name, target] of targets) {
    const rel = relationships[name];
    if (!isRecord(rel) || !('data' in rel)) {
      problems.push(`${where}: relationship ${name} has no data`);
      continue;
    }
    const linkage = rel.data;
    if (linkage === null) continue;
    if (!isRecord(linkage) || linkage.type !== target || typeof linkage.id !== 'string' || linkage.id === '') {
      problems.push(`${where}: relationship ${name} is ${JSON.stringify(linkage)}, expected null or {type: ${target}, id}`);
    }
  }
  for (const name of typed) {
    const rel = relationships[name];
    if (!isRecord(rel) || !('data' in rel)) continue; // reported above as a missing relationship
    const linkage = rel.data;
    if (linkage === null) continue;
    if (!isRecord(linkage) || typeof linkage.type !== 'string' || linkage.type === '' || typeof linkage.id !== 'string' || linkage.id === '') {
      problems.push(`${where}: polymorphic relationship ${name} is ${JSON.stringify(linkage)}, expected null or {type, id}`);
    }
  }
  const values: Record<string, unknown> = {};
  for (const [name, value] of Object.entries(attributes)) {
    if (value !== null && !(AUDIT_ATTRIBUTES as readonly string[]).includes(name)) values[name] = value;
  }
  if (!form.checkAttributes(values)) problems.push(`${where}: attributes fail the schema: ${JSON.stringify(form.checkAttributes.errors)}`);
  for (const audit of AUDIT_ATTRIBUTES) {
    if (typeof attributes[audit] !== 'string') problems.push(`${where}: ${audit} is ${JSON.stringify(attributes[audit])}`);
  }
  return problems;
}

/**
 * A value valid for `property` by its schema alone (K8): the first `enum` value, else one that
 * meets the type, format and bounds. `undefined` for a property the suite cannot fill from its
 * schema alone (a pattern, a `$ref` or `x-kn-schema-from` value).
 */
export function sampleValue(property: JsonObject): Json | undefined {
  if (Array.isArray(property.enum) && property.enum.length > 0) return property.enum[0] as Json;
  switch (property.type) {
    case 'string': {
      if (property.format === 'date') return '2026-01-02';
      if (property.format === 'date-time') return '2026-01-02T03:04:05Z';
      if (typeof property.pattern === 'string') return undefined;
      const min = typeof property.minLength === 'number' ? property.minLength : 1;
      return 'x'.repeat(Math.max(1, min));
    }
    case 'integer':
    case 'number': {
      const min = typeof property.minimum === 'number' ? property.minimum : 1;
      const max = typeof property.maximum === 'number' ? property.maximum : min + 1;
      return Math.ceil(Math.min(Math.max(1, min), max));
    }
    case 'boolean':
      return true;
    case undefined:
      return isRecord(property['x-kn-schema-from']) || typeof property.$ref === 'string' ? undefined : {};
    default:
      return undefined;
  }
}

// ---------------------------------------------------------------------------------------------
// The suite's own collections (spec p2/40 shapes: references are relationships)
// ---------------------------------------------------------------------------------------------

export const PREFIX = 'acc_p210';

export async function createCollection(request: APIRequestContext, name = uniqueName(PREFIX)): Promise<{ id: string; name: string }> {
  const created = await withCollectionPrefix(name, (idPrefix) => call(request, 'POST', '/api/collections', {
    data: { type: 'collections', attributes: { name, displayName: `Acc ${name}`, idPrefix } },
  }));
  expect(created.status, `create collection ${name}: ${show(created)}`).toBe(201);
  return { id: resourceOf(created).id, name };
}

export interface FieldSpec {
  readonly name: string;
  readonly type: string;
  readonly required?: boolean;
  /** For a LOOKUP: the target collection's id. */
  readonly reference?: string;
}

export async function createField(request: APIRequestContext, collectionId: string, field: FieldSpec): Promise<string> {
  const relationships: Record<string, unknown> = { collectionId: { data: { type: 'collections', id: collectionId } } };
  if (field.reference !== undefined) relationships.referenceCollectionId = { data: { type: 'collections', id: field.reference } };
  const created = await call(request, 'POST', '/api/fields', {
    data: {
      type: 'fields',
      attributes: { name: field.name, displayName: field.name, fieldType: field.type, required: field.required ?? false },
      relationships,
    },
  });
  expect(created.status, `create field ${field.name}: ${show(created)}`).toBe(201);
  return resourceOf(created).id;
}

/** Deletes a collection with its records, confirmed (spec p2/40 C19); any status (cleanup). */
export async function dropCollection(request: APIRequestContext, id: string): Promise<void> {
  await call(request, 'DELETE', `/api/collections/${id}?confirmDestructive=true`);
}

/**
 * Two user collections: `target` (a `name` field) and `subject`, with one field of each Phase 1
 * type, a required STRING `title` and a required LOOKUP `account` to `target`.
 */
export interface Fixture {
  readonly target: { readonly id: string; readonly name: string };
  readonly subject: { readonly id: string; readonly name: string };
}

export const SUBJECT_FIELDS: readonly FieldSpec[] = [
  { name: 'title', type: 'STRING', required: true },
  { name: 'count', type: 'INTEGER' },
  { name: 'amount', type: 'DOUBLE' },
  { name: 'done', type: 'BOOLEAN' },
  { name: 'dueOn', type: 'DATE' },
  { name: 'seenAt', type: 'DATETIME' },
  { name: 'details', type: 'JSON' },
];

const fixtureGrants = new Map<string, string>();
const settleGrant = async (description: string, check: () => Promise<boolean>): Promise<void> => {
  const deadline = Date.now() + 20_000;
  do {
    if (await check()) return;
    await new Promise(resolve => setTimeout(resolve, 100));
  } while (Date.now() < deadline);
  throw new Error(`metadata fixture did not settle: ${description}`);
};

export async function createFixture(request: APIRequestContext): Promise<Fixture> {
  const getDefinition = (path: string, timeout: number) => call(request, 'GET', path, undefined, undefined, timeout);
  const target = await createCollection(request);
  await waitForOwnedDefinition(getDefinition, target);
  const targetFields = { name: await createField(request, target.id, { name: 'name', type: 'STRING' }) };
  await waitForOwnedDefinition(getDefinition, target, targetFields);
  const subject = await createCollection(request);
  await waitForOwnedDefinition(getDefinition, subject);
  const subjectFields: Record<string, string> = {};
  for (const field of SUBJECT_FIELDS) {
    subjectFields[field.name] = await createField(request, subject.id, field);
    await waitForOwnedDefinition(getDefinition, subject, subjectFields);
  }
  subjectFields.account = await createField(request, subject.id, { name: 'account', type: 'LOOKUP', required: true, reference: target.id });
  await waitForOwnedDefinition(getDefinition, subject, subjectFields);
  // These two positive P2/10 jobs explicitly create and read records. Metadata-only
  // builders and negative authorization cases receive no implicit object grants.
  for (const collection of [target, subject]) {
    const grant = await grantOwnedRecordAccess(
      (method, path, body) => call(request, method, path, body), settleGrant,
      sliceBuilt('p2/14'), collection, {canRead: true, canCreate: true},
    );
    if (grant) fixtureGrants.set(collection.id, grant);
  }
  return { target, subject };
}

export async function dropFixture(request: APIRequestContext, fixture: Fixture): Promise<void> {
  for (const collection of [fixture.subject, fixture.target]) {
    const grant = fixtureGrants.get(collection.id);
    if (grant) {
      await releaseOwnedRecordAccess((method, path, body) => call(request, method, path, body), settleGrant, grant);
      fixtureGrants.delete(collection.id);
    }
  }
  await dropCollection(request, fixture.subject.id);
  await dropCollection(request, fixture.target.id);
}
