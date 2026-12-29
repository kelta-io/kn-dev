/**
 * P2.08 — the config read API, the schema rules and the walker, as the suite sees them (kn-dev
 * spec p2/08 → API, Schema generation, The x-kn- vocabulary, The walker, Canonical
 * serialization). Not a test file.
 *
 * schemas/ holds kn-protocol's `schemas/config/config-type-schema.v1.schema.json`,
 * `config-graph.v1.schema.json` and `schemas/jsonapi/document.schema.json` (with
 * `error-document.schema.json`, which it names): copy them again when they change. The gate
 * tooling's `metadata-contract-copies.test.mjs` fails when a meta-schema copy differs.
 */
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { expect, type APIRequestContext } from '@playwright/test';
import Ajv2020, { type ValidateFunction } from 'ajv/dist/2020.js';
import addFormats from 'ajv-formats';
import { registerEmbeddedResources } from './compound-schema';
import { call, codePointCompare, isRecord, resourcesOf, show, type ApiResult } from './api';

type Json = null | boolean | number | string | Json[] | { [key: string]: Json };
export type JsonObject = { [key: string]: Json };

const here = dirname(fileURLToPath(import.meta.url));
const vendored = (name: string): JsonObject => JSON.parse(readFileSync(join(here, '..', 'schemas', name), 'utf8')) as JsonObject;

/** The x-kn- annotation vocabulary (kn-protocol schemas/config/README.md). */
export const KN_VOCABULARY = [
  'x-kn-type',
  'x-kn-package',
  'x-kn-natural-key',
  'x-kn-natural-key-separator',
  'x-kn-display-field',
  'x-kn-personal',
  'x-kn-node',
  'x-kn-order',
  'x-kn-field-type',
  'x-kn-ref',
  'x-kn-principal-email',
  'x-kn-icon',
  'x-kn-id-prefix',
  'x-kn-schema-from',
  'x-kn-immutable',
  'x-kn-unique',
  'x-kn-derived',
  'x-kn-env',
  'x-kn-widget',
  'x-kn-check',
  'x-kn-placeholder',
  'x-kn-picklist',
  'x-kn-operators',
  'x-kn-sidecar',
  'x-kn-numeric-string',
  'x-kn-access',
  'x-kn-filled',
  'x-kn-replace-on-change',
  'x-kn-grants',
  'x-kn-encrypted',
  'x-kn-classification',
  'x-kn-secret',
  'x-kn-computed',
  'x-kn-formula-return-type',
  'x-kn-formula-type',
  'x-kn-bindable',
  'x-kn-writes',
  'x-kn-contrast-pairs',
  'x-kn-chart-contrast',
  'x-kn-collection-from',
  'x-kn-record-from',
  'x-kn-field',
  'x-kn-template-from',
];

/** A strict 2020-12 validator with formats and the x-kn- vocabulary. */
export function newAjv(): Ajv2020 {
  const ajv = new Ajv2020({ allErrors: true, strict: true, strictTypes: false, strictRequired: false });
  addFormats(ajv);
  ajv.addVocabulary(KN_VOCABULARY);
  return ajv;
}

/** Compile the served self-contained schema with its own embedded resource identities. */
export function compileSchema(schema: JsonObject): ValidateFunction {
  const ajv = newAjv();
  registerEmbeddedResources(ajv, schema);
  return ajv.compile(schema);
}

const contractAjv = newAjv();
contractAjv.addSchema(vendored('config-type-schema.v1.schema.json'));
contractAjv.addSchema(vendored('jsonapi-error-document.schema.json'));
contractAjv.addSchema(vendored('jsonapi-document.schema.json'));
contractAjv.addSchema(vendored('config-graph.v1.schema.json'));
const GRAPH = 'https://schemas.kelta.io/kn-protocol/schemas/config/config-graph.v1.schema.json';

function validator(ref: string): ValidateFunction {
  const fn = contractAjv.getSchema(ref);
  if (fn === undefined) throw new Error(`no schema ${ref}`);
  return fn;
}

export const checks = {
  configTypeSchema: validator('https://schemas.kelta.io/kn-protocol/schemas/config/config-type-schema.v1.schema.json'),
  graphDocument: validator(GRAPH),
  dependencyDocument: validator(`${GRAPH}#/$defs/dependencyDocument`),
  configTypeAttributes: validator(`${GRAPH}#/$defs/configTypeAttributes`),
  configItemAttributes: validator(`${GRAPH}#/$defs/configItemAttributes`),
};

/** Expects `value` to pass `check`, with ajv's errors in the message. */
export function expectValid(check: ValidateFunction, value: unknown, what: string): void {
  const ok = check(value);
  expect(ok, `${what}: ${JSON.stringify(check.errors ?? [])}`).toBe(true);
}

// ---------------------------------------------------------------------------------------------
// The read API
// ---------------------------------------------------------------------------------------------

export interface ConfigType {
  readonly name: string;
  readonly displayName: string;
  readonly description: string | null;
  readonly package: string;
  readonly readOnly: boolean;
  readonly naturalKey: string[];
  readonly naturalKeySeparator: string;
  readonly displayField: string | null;
  readonly personalField: string | null;
  readonly schemaId: string;
  readonly schemaHash: string;
}

export async function configTypes(request: APIRequestContext): Promise<ConfigType[]> {
  const result = await call(request, 'GET', '/api/admin/config/types');
  expect(result.status, show(result)).toBe(200);
  return resourcesOf(result).map((r) => r.attributes as unknown as ConfigType);
}

export interface ServedSchema {
  readonly result: ApiResult;
  readonly schema: JsonObject;
  /** The `config-types` resource's attributes, `schema` included. */
  readonly attributes: JsonObject;
}

/** `GET /api/admin/config/types/{type}`: the type, its schema in attribute `schema` (spec p2/40 S4). */
export async function typeSchema(request: APIRequestContext, type: string): Promise<ServedSchema> {
  const result = await call(request, 'GET', `/api/admin/config/types/${encodeURIComponent(type)}`);
  expect(result.status, show(result)).toBe(200);
  const data = isRecord(result.body.data) ? result.body.data : {};
  const attributes = (isRecord(data.attributes) ? data.attributes : {}) as JsonObject;
  expect(isRecord(attributes.schema), `${type}: attribute schema`).toBe(true);
  return { result, schema: attributes.schema as JsonObject, attributes };
}

/** A `config-items` resource's attributes, with `type` = its `configType` (an attribute may not be named `type`, spec p2/40 S9). */
export interface ConfigItem {
  readonly type: string;
  readonly configType: string;
  readonly key: string;
  readonly provenance: string;
  readonly modified: boolean;
  readonly personal: boolean;
  readonly inTree: boolean;
  readonly content: JsonObject;
}

/** Read one page of config items with the same bounded replica-convergence retry for every caller. */
async function readItemsPage(
  request: APIRequestContext,
  type: string,
  page: number,
  size: number,
  filters: Record<string, string>,
): Promise<ApiResult> {
  const query = Object.entries(filters)
    .map(([k, v]) => `&filter[${k}]=${encodeURIComponent(v)}`)
    .join('');
  const url = `/api/admin/config/types/${type}/items?page[number]=${page}&page[size]=${size}${query}`;
  // A `503` (the database is busy, or a replica converges) asks for a retry: read again for up to 15 s.
  const deadline = Date.now() + 15_000;
  let result = await call(request, 'GET', url);
  while (result.status === 503 && Date.now() < deadline) {
    await new Promise((resolve) => setTimeout(resolve, 250));
    result = await call(request, 'GET', url);
  }
  expect(result.status, show(result)).toBe(200);
  return result;
}

/** The number of matching config items (spec p2/40 D5), without walking the full catalog. */
export async function itemCount(
  request: APIRequestContext,
  type: string,
  filters: Record<string, string> = {},
): Promise<number> {
  const result = await readItemsPage(request, type, 1, 1, filters);
  const meta = isRecord(result.body.meta) && isRecord(result.body.meta.page) ? result.body.meta.page : {};
  const total = meta.total;
  expect(typeof total === 'number' && Number.isSafeInteger(total) && total >= 0, `${type}: matching item count`).toBe(true);
  return Number(total);
}

/** Every item of `type` matching `filters` (`filter[...]` without the prefix), through every page. */
export async function items(
  request: APIRequestContext,
  type: string,
  filters: Record<string, string> = {},
): Promise<ConfigItem[]> {
  const out: ConfigItem[] = [];
  for (let page = 1; ; page++) {
    const result = await readItemsPage(request, type, page, 1000, filters);
    const batch = resourcesOf(result);
    for (const r of batch) {
      expectValid(checks.configItemAttributes, r.attributes, `${type} item ${r.id}`);
      expect(r.type).toBe('config-items');
      expect(r.id).toBe(`${String(r.attributes.configType)}/${String(r.attributes.key)}`);
      out.push({ ...(r.attributes as unknown as ConfigItem), type: String(r.attributes.configType) });
    }
    const meta = isRecord(result.body.meta) && isRecord(result.body.meta.page) ? result.body.meta.page : {};
    if (batch.length === 0 || page >= Number(meta.totalPages ?? 1)) return out;
  }
}

export async function item(request: APIRequestContext, type: string, key: string): Promise<ConfigItem | undefined> {
  const found = await items(request, type, { key });
  expect(found.length, `${type}/${key}`).toBeLessThanOrEqual(1);
  return found[0];
}

export interface ItemRef {
  readonly type: string;
  readonly key: string;
}
export interface Edge {
  readonly from: ItemRef;
  readonly to: ItemRef & { readonly scope: 'tenant' | 'platform' };
  readonly path: string;
  readonly onDelete: 'restrict' | 'cascade';
  readonly required: boolean;
  readonly missing: boolean;
}
export interface Graph {
  readonly nodes: (ItemRef & { provenance: string; modified: boolean; personal: boolean; inTree: boolean })[];
  readonly edges: Edge[];
  readonly order: ItemRef[];
  readonly deferred: Edge[];
  readonly cycles: ItemRef[][];
  readonly nodeCount: number;
  readonly edgeCount: number;
  readonly hasCycle: boolean;
}

export async function graph(request: APIRequestContext, types?: string[]): Promise<Graph> {
  const filter = types === undefined ? '' : `?filter[type]=${types.map(encodeURIComponent).join(',')}`;
  const result = await call(request, 'GET', `/api/admin/config/graph${filter}`);
  expect(result.status, show(result)).toBe(200);
  expectValid(checks.graphDocument, result.body, 'graph answer');
  const data = isRecord(result.body.data) ? result.body.data : {};
  expect(data.type).toBe('config-graphs');
  expect(data.id).toBe('current');
  return data.attributes as unknown as Graph;
}

/** `…/types/{type}/items/{key}/dependants` (or `dependencies`), with `maxDepth` when given. */
export function dependencyPath(type: string, key: string, direction: 'dependants' | 'dependencies', maxDepth?: string | number): string {
  const path = `/api/admin/config/types/${encodeURIComponent(type)}/items/${encodeURIComponent(key)}/${direction}`;
  return maxDepth === undefined ? path : `${path}?maxDepth=${encodeURIComponent(String(maxDepth))}`;
}

/** A dependants or dependencies answer: each item's ref, distance and (at distance 1) edges. */
export interface Reached {
  readonly ref: ItemRef;
  readonly distance: number;
  readonly edges: { path: string; onDelete: string; required: boolean; missing: boolean }[] | undefined;
}

export function reachedOf(result: ApiResult): { found: boolean; transitiveCount: number; items: Reached[] } {
  expectValid(checks.dependencyDocument, result.body, 'dependency answer');
  const meta = isRecord(result.body.meta) ? result.body.meta : {};
  const data = Array.isArray(result.body.data) ? result.body.data.filter(isRecord) : [];
  const items = data.map((raw) => {
    const r = { attributes: isRecord(raw.attributes) ? raw.attributes : {} };
    const m = isRecord(raw.meta) ? raw.meta : {};
    return {
      ref: { type: String(r.attributes.configType), key: String(r.attributes.key) },
      distance: Number(m.distance),
      edges: m.edges as Reached['edges'],
    };
  });
  return { found: meta.found === true, transitiveCount: Number(meta.transitiveCount), items };
}

export const nodeId = (ref: ItemRef): string => `${ref.type}/${ref.key}`;
export const compareRefs = (a: ItemRef, b: ItemRef): number => codePointCompare(a.type, b.type) || codePointCompare(a.key, b.key);
export const edgeId = (e: { readonly from: ItemRef; readonly to: ItemRef; readonly path: string }): string => `${nodeId(e.from)} ${e.path} -> ${nodeId(e.to)}`;

// ---------------------------------------------------------------------------------------------
// Canonical serialization (kn-protocol schemas/config/README.md)
// ---------------------------------------------------------------------------------------------

/** `text` without whitespace outside strings: the compact form of a canonical pretty text. */
export function compactOf(text: string): string {
  let out = '';
  let inString = false;
  let escaped = false;
  for (const c of text) {
    if (inString) {
      out += c;
      if (escaped) escaped = false;
      else if (c === '\\') escaped = true;
      else if (c === '"') inString = false;
    } else if (c === '"') {
      inString = true;
      out += c;
    } else if (!/\s/.test(c)) {
      out += c;
    }
  }
  return out;
}

/** The pretty layout of a compact text, or null when an object's keys are out of code-point order. */
export function prettyOf(compact: string): string | null {
  let out = '';
  let depth = 0;
  let inString = false;
  let escaped = false;
  let start = 0;
  const frames: { object: boolean; expectKey: boolean; last: string | null }[] = [];
  const pad = (): string => '  '.repeat(depth);
  for (let i = 0; i < compact.length; i++) {
    const c = compact[i];
    if (inString) {
      out += c;
      if (escaped) escaped = false;
      else if (c === '\\') escaped = true;
      else if (c === '"') {
        inString = false;
        const frame = frames[frames.length - 1];
        if (frame !== undefined && frame.object && frame.expectKey) {
          const key = JSON.parse(`"${compact.slice(start, i)}"`) as string;
          if (frame.last !== null && codePointCompare(frame.last, key) >= 0) return null;
          frame.last = key;
          frame.expectKey = false;
        }
      }
      continue;
    }
    if (c === '"') {
      inString = true;
      start = i + 1;
      out += c;
    } else if (c === '{' || c === '[') {
      const close = c === '{' ? '}' : ']';
      if (compact[i + 1] === close) {
        out += c + close;
        i++;
        continue;
      }
      frames.push({ object: c === '{', expectKey: c === '{', last: null });
      depth++;
      out += `${c}\n${pad()}`;
    } else if (c === '}' || c === ']') {
      frames.pop();
      depth--;
      out += `\n${pad()}${c}`;
    } else if (c === ',') {
      const frame = frames[frames.length - 1];
      if (frame !== undefined && frame.object) frame.expectKey = true;
      out += `,\n${pad()}`;
    } else if (c === ':') {
      out += ': ';
    } else {
      out += c;
    }
  }
  return `${out}\n`;
}

/** The canonical compact text of a JSON value: object keys in code-point order, no whitespace. */
export function canonicalCompact(value: Json): string {
  if (Array.isArray(value)) return `[${value.map(canonicalCompact).join(',')}]`;
  if (value !== null && typeof value === 'object') {
    const keys = Object.keys(value).sort(codePointCompare);
    return `{${keys.map((k) => `${JSON.stringify(k)}:${canonicalCompact((value as JsonObject)[k])}`).join(',')}}`;
  }
  return JSON.stringify(value);
}

export function sha256Hex(text: string): string {
  return createHash('sha256').update(text, 'utf8').digest('hex');
}

// ---------------------------------------------------------------------------------------------
// Natural keys and the walker
// ---------------------------------------------------------------------------------------------

/** R30 over an item form: references already hold their targets' keys. */
export function naturalKeyOf(schema: JsonObject, content: JsonObject): string {
  const parts = schema['x-kn-natural-key'] as string[];
  const separator = schema['x-kn-natural-key-separator'] as string;
  return parts
    .map((part) => {
      const value = content[part];
      // An optional part a row leaves out is not in its key (ui-messages' `messageSet`).
      if (value === undefined || value === null) return undefined;
      if (Array.isArray(value)) return value.map(String).sort(codePointCompare).join(',');
      return String(value);
    })
    .filter((part): part is string => part !== undefined)
    .join(separator);
}

export interface XknRef {
  readonly type: string;
  readonly by: 'id' | 'key';
  readonly scope: 'tenant' | 'platform';
  readonly onDelete: 'restrict' | 'cascade';
  readonly within?: 'self' | { readonly attribute: string } | { readonly member: string };
}

export interface FoundRef {
  readonly path: string;
  readonly ref: XknRef;
  readonly value: string;
  /** The object that holds the reference (for an array item, the object that holds the array). */
  readonly holder: JsonObject;
}

export interface WalkResult {
  readonly refs: FoundRef[];
  /** Locations whose schema comes from another row (x-kn-schema-from): not walked here. */
  readonly schemaFrom: string[];
}

const escapePointer = (s: string): string => s.replace(/~/g, '~0').replace(/\//g, '~1');
const unescapePointer = (s: string): string => s.replace(/~1/g, '/').replace(/~0/g, '~');

/**
 * Walks `content` against its type's schema as spec p2/08 → The walker says: properties, items,
 * prefixItems, additionalProperties, $ref (local and embedded resources), allOf, and only the
 * anyOf / oneOf / if branches the value matches.
 */
export function walk(schema: JsonObject, content: Json): WalkResult {
  return walker(schema)(content);
}

/** `walk` for many items of one type: one ajv instance and one compiled branch check each. */
export function walker(schema: JsonObject): (content: Json) => WalkResult {
  const ajv = newAjv();
  registerEmbeddedResources(ajv, schema);
  ajv.addSchema(schema);
  const resources = new Map<string, JsonObject>();
  const collect = (s: JsonObject): void => {
    if (typeof s.$id === 'string') resources.set(s.$id, s);
    const defs = s.$defs;
    if (isRecord(defs)) for (const d of Object.values(defs)) if (isRecord(d)) collect(d as JsonObject);
  };
  collect(schema);
  const compiled = new Map<string, ValidateFunction>();
  const matches = (baseId: string, pointer: string, value: Json): boolean => {
    const ref = `${baseId}#${pointer}`;
    let fn = compiled.get(ref);
    if (fn === undefined) {
      fn = ajv.compile({ $ref: ref });
      compiled.set(ref, fn);
    }
    return fn(value);
  };
  let refs: FoundRef[] = [];
  let schemaFrom: string[] = [];

  const visit = (node: Json, baseId: string, pointer: string, value: Json, path: string, holder: JsonObject): void => {
    if (!isRecord(node)) return;
    const s = node as JsonObject;
    if (typeof s.$ref === 'string') {
      const [uri, fragment = ''] = s.$ref.split('#');
      const target = uri === '' ? baseId : uri;
      const doc = resources.get(target);
      if (doc === undefined) throw new Error(`unresolved $ref ${s.$ref}`);
      let sub: Json = doc;
      for (const seg of fragment.split('/').slice(1)) sub = isRecord(sub) ? (sub as JsonObject)[unescapePointer(seg)] : null;
      visit(sub, target, fragment, value, path, holder);
    }
    if (isRecord(s['x-kn-ref']) && typeof value === 'string') refs.push({ path, ref: s['x-kn-ref'] as unknown as XknRef, value, holder });
    if (isRecord(s['x-kn-schema-from'])) schemaFrom.push(path);
    if (isRecord(value)) {
      const props = isRecord(s.properties) ? (s.properties as JsonObject) : {};
      for (const [k, v] of Object.entries(value as JsonObject)) {
        const childPath = `${path}/${escapePointer(k)}`;
        const own = value as JsonObject;
        if (k in props) visit(props[k], baseId, `${pointer}/properties/${escapePointer(k)}`, v, childPath, own);
        else if (isRecord(s.additionalProperties)) visit(s.additionalProperties, baseId, `${pointer}/additionalProperties`, v, childPath, own);
      }
    }
    if (Array.isArray(value)) {
      const prefix = Array.isArray(s.prefixItems) ? s.prefixItems : [];
      value.forEach((v, i) => {
        if (i < prefix.length) visit(prefix[i], baseId, `${pointer}/prefixItems/${i}`, v, `${path}/${i}`, holder);
        else if (isRecord(s.items)) visit(s.items, baseId, `${pointer}/items`, v, `${path}/${i}`, holder);
      });
    }
    if (Array.isArray(s.allOf)) s.allOf.forEach((sub, i) => visit(sub, baseId, `${pointer}/allOf/${i}`, value, path, holder));
    for (const keyword of ['anyOf', 'oneOf'] as const) {
      const branches = s[keyword];
      if (Array.isArray(branches)) {
        branches.forEach((sub, i) => {
          if (matches(baseId, `${pointer}/${keyword}/${i}`, value)) visit(sub, baseId, `${pointer}/${keyword}/${i}`, value, path, holder);
        });
      }
    }
    if (s.if !== undefined) {
      if (matches(baseId, `${pointer}/if`, value)) visit(s.then ?? null, baseId, `${pointer}/then`, value, path, holder);
      else visit(s.else ?? null, baseId, `${pointer}/else`, value, path, holder);
    }
  };
  return (content) => {
    refs = [];
    schemaFrom = [];
    visit(schema, schema.$id as string, '', content, '', isRecord(content) ? (content as JsonObject) : {});
    return { refs, schemaFrom };
  };
}

/**
 * The key of the item a reference names (spec p2/08 → x-kn-ref): `within: "self"` prefixes the
 * referencing item's key, `within: {attribute}` the value of that attribute of the item form (the
 * owner's key, as a list view's columns name fields of its `collectionId`), `within: {member}` the
 * value of that sibling member of the object that holds the reference (kn-dev spec p3/07 C2: a
 * rollup's `field` and `relationshipField` name fields of its `childCollection`).
 */
export function targetKey(
  found: FoundRef,
  fromKey: string,
  separators: ReadonlyMap<string, string>,
  content: JsonObject = {},
): string {
  const within = found.ref.within;
  const separator = separators.get(found.ref.type) ?? ':';
  if (within === 'self') return `${fromKey}${separator}${found.value}`;
  if (isRecord(within) && 'member' in within) return `${String(found.holder[within.member])}${separator}${found.value}`;
  if (isRecord(within) && 'attribute' in within) return `${String(content[within.attribute])}${separator}${found.value}`;
  return found.value;
}

/** The properties a body may carry: neither read-only nor derived. */
export function writableProperties(schema: JsonObject): [string, JsonObject][] {
  const props = isRecord(schema.properties) ? (schema.properties as JsonObject) : {};
  return Object.entries(props)
    .filter(([, p]) => isRecord(p) && p.readOnly !== true && p['x-kn-derived'] !== true)
    .map(([name, p]) => [name, p as JsonObject]);
}
