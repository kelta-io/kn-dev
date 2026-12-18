import { withCollectionPrefix } from '../../support/wire';
/** Draft P2/22, P2/23 and P2/28 helpers: config rows, personal rows, the manifest and an owned collection. Not a test file. */
import type { APIRequestContext, Page } from '@playwright/test';
import { waitForOwnedDefinition } from '../../support/owned-definition';
import { grantOwnedRecordAccess, releaseOwnedRecordAccess, type RecordAccess } from '../../support/owned-record-access';
import { api, expect, object, required, resource, type Json } from './runtime';
import { sliceBuilt } from './slices';

export type Reply = Awaited<ReturnType<typeof api>>;
export interface OwnedCollection {
  readonly id: string;
  readonly name: string;
  /** Each created field's id, by name. */
  readonly fields?: Readonly<Record<string, string>>;
  readonly recordAccessGrant?: string;
  readonly memberAccessGrant?: string;
}

export const unique = (prefix: string) => `${prefix}-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`;
export const memberToken = () => required('MEMBER_TOKEN');
export const tenantB = () => ({ base: required('TENANT_B_API_BASE_URL'), token: required('TENANT_B_TOKEN') });
export const tenantPath = (route: string) => `/${required('UI_TENANT_SLUG')}${route}`;

export function jsonapi(type: string, attributes: Json, relationships?: Json, id?: string): Json {
  return { data: { type, ...(id === undefined ? {} : { id }), attributes, ...(relationships === undefined ? {} : { relationships }) } };
}
export function rows(body: Json): Json[] {
  expect(Array.isArray(body.data)).toBe(true);
  return (body.data as unknown[]).filter(object);
}
export function attrs(row: Json): Json { return object(row.attributes) ? row.attributes : {}; }
export function idOf(reply: Reply): string { return String(resource(reply.body).id); }
export function errorsOf(reply: Reply): Json[] { return Array.isArray(reply.body.errors) ? reply.body.errors.filter(object) : []; }
export function pointers(reply: Reply): string[] {
  return errorsOf(reply).map(error => (object(error.source) ? String(error.source.pointer ?? '') : ''));
}
export function expectRefused(reply: Reply, status: number, code?: string): void {
  expect(reply.status, JSON.stringify(reply.body)).toBe(status);
  expect(reply.body.data).toBeUndefined();
  if (code !== undefined) expect(errorsOf(reply).map(error => error.code)).toContain(code);
}

/**
 * The caller's manifest; `included` holds its routes, menus and theme. A 503 (the database busy,
 * a snapshot converging) is retried for 15 s: no case here expects the manifest to refuse.
 */
export async function manifest(request: APIRequestContext, token?: string): Promise<Reply> {
  const deadline = Date.now() + 15_000;
  for (;;) {
    const reply = await api(request, 'GET', '/api/ui/manifest', undefined, { token });
    if (reply.status !== 503 || Date.now() > deadline) return reply;
    await new Promise(resolve => setTimeout(resolve, 250));
  }
}
export function included(reply: Reply, type: string): Json[] {
  expect(reply.status, JSON.stringify(reply.body)).toBe(200);
  return (Array.isArray(reply.body.included) ? reply.body.included : []).filter(object).filter(row => row.type === type);
}
export function manifestMenu(reply: Reply, menu: string): Json | undefined {
  return included(reply, 'ui-menus').map(attrs).find(row => row.name === menu);
}

/** The path of a route by its name, from the manifest (spec p2/41: admin screens are rows, so the manifest is the only list). */
export async function routePath(request: APIRequestContext, name: string, params: Record<string, string> = {}): Promise<string> {
  const route = included(await manifest(request), 'ui-routes').map(attrs).find(row => row.name === name);
  expect(route, `the manifest has the route ${name}`).toBeDefined();
  const filled = String(route?.path).replace(/:([A-Za-z][A-Za-z0-9_]*)/g, (_, key: string) => encodeURIComponent(params[key] ?? `:${key}`));
  return tenantPath(filled);
}

/** Creates one row of `type`, expects 201 and returns its id. */
export async function createRow(request: APIRequestContext, route: string, type: string, attributes: Json, relationships?: Json, token?: string): Promise<string> {
  const made = await api(request, 'POST', route, jsonapi(type, attributes, relationships), { token });
  expect(made.status, JSON.stringify(made.body)).toBe(201);
  return idOf(made);
}
export async function dropRow(request: APIRequestContext, route: string, token?: string): Promise<void> {
  const gone = await api(request, 'DELETE', route, undefined, { token });
  expect([204, 404], `delete only an owned row: ${route}`).toContain(gone.status);
}

/** The caller's own value of `key` through `/api/me/setting-values`. */
export async function writeOwnSetting(request: APIRequestContext, key: string, value: unknown, token?: string): Promise<Reply> {
  const found = await api(request, 'GET', `/api/me/setting-values?filter[key]=${encodeURIComponent(key)}`, undefined, { token });
  const id = found.status === 200 ? rows(found.body)[0]?.id : undefined;
  return id === undefined
    ? api(request, 'POST', '/api/me/setting-values', jsonapi('setting-values', { key, value }), { token })
    : api(request, 'PATCH', `/api/me/setting-values/${String(id)}`, jsonapi('setting-values', { value }, undefined, String(id)), { token });
}
export async function removeOwnSetting(request: APIRequestContext, key: string, token?: string): Promise<void> {
  const found = await api(request, 'GET', `/api/me/setting-values?filter[key]=${encodeURIComponent(key)}`, undefined, { token });
  for (const row of found.status === 200 ? rows(found.body) : []) await dropRow(request, `/api/me/setting-values/${String(row.id)}`, token);
}

/** The tenant's value of `key`, written by the admin token. Returns a restore step for the case's cleanup. */
export async function writeTenantSetting(request: APIRequestContext, key: string, value: unknown): Promise<() => Promise<void>> {
  // The setting-values routes filter by `filter[key]` only (kn-core); the scope is picked here.
  const list = `/api/admin/setting-values?filter[key]=${encodeURIComponent(key)}`;
  const before = rows((await api(request, 'GET', list)).body).find(row => attrs(row).scope === 'tenant');
  const route = (id: unknown) => `/api/admin/setting-values/${String(id)}`;
  if (before === undefined) {
    const id = await createRow(request, '/api/admin/setting-values', 'setting-values', { key, scope: 'tenant', value });
    return () => dropRow(request, route(id));
  }
  const id = String(before.id);
  const write = (next: unknown) => api(request, 'PATCH', route(id), jsonapi('setting-values', { value: next }, undefined, id));
  expect((await write(value)).status).toBe(200);
  return async () => { expect((await write(attrs(before).value)).status).toBe(200); };
}

async function settle(description: string, check: () => Promise<boolean>): Promise<void> {
  const deadline = Date.now() + 30_000;
  while (Date.now() < deadline) {
    if (await check()) return;
    await new Promise(resolve => setTimeout(resolve, 200));
  }
  throw new Error(`${description} did not settle`);
}

/**
 * A collection with `fields`, granted to the fixture's profile as `access` asks, and to
 * `MEMBER_TOKEN`'s profile as `memberAccess` asks.
 */
export async function createCollection(request: APIRequestContext, fields: readonly Json[], access?: RecordAccess, memberAccess?: RecordAccess): Promise<OwnedCollection> {
  const collectionName = `acc_${unique('list').replaceAll('-', '_')}`;
  const options = { timeout: 30_000 };
  const made = await withCollectionPrefix(collectionName, (idPrefix) =>
    api(request, 'POST', '/api/collections', jsonapi('collections', { name: collectionName, displayName: collectionName, idPrefix }), options));
  expect(made.status, JSON.stringify(made.body)).toBe(201);
  const collection = { id: idOf(made), name: collectionName };
  const definition = (route: string, timeout: number) => api(request, 'GET', route, undefined, { timeout });
  await waitForOwnedDefinition(definition, collection);
  const call = (method: 'GET' | 'POST' | 'DELETE', route: string, body?: Json) => api(request, method, route, body, options);
  const recordAccessGrant = await grantOwnedRecordAccess(call, settle, sliceBuilt('p2/14'), collection, access);
  const member = (method: 'GET' | 'POST' | 'DELETE', route: string, body?: Json) => api(request, method, route, body, { ...options, token: memberToken() });
  const memberAccessGrant = memberAccess === undefined ? undefined
    : await grantOwnedRecordAccess(call, settle, sliceBuilt('p2/14'), collection, memberAccess, member);
  const fieldIds: Record<string, string> = {};
  for (const field of fields) {
    const { type, referenceCollectionId, ...rest } = field;
    // A reference's target is a relationship, never an attribute (spec p2/40).
    const target = referenceCollectionId === undefined
      ? {}
      : { referenceCollectionId: { data: { type: 'collections', id: String(referenceCollectionId) } } };
    fieldIds[String(field.name)] = await createRow(request, '/api/fields', 'fields', { displayName: field.name, fieldType: type, ...rest },
      { collectionId: { data: { type: 'collections', id: collection.id } }, ...target });
    await waitForOwnedDefinition(definition, collection, fieldIds);
  }
  return { ...collection, fields: fieldIds, ...(recordAccessGrant === undefined ? {} : { recordAccessGrant }), ...(memberAccessGrant === undefined ? {} : { memberAccessGrant }) };
}
export async function dropCollection(request: APIRequestContext, collection: OwnedCollection, publishedDefinitions = false): Promise<void> {
  const call = (method: 'GET' | 'POST' | 'DELETE', route: string, body?: Json) => api(request, method, route, body, { timeout: 30_000 });
  if (collection.memberAccessGrant !== undefined) await releaseOwnedRecordAccess(call, settle, collection.memberAccessGrant);
  if (collection.recordAccessGrant !== undefined) await releaseOwnedRecordAccess(call, settle, collection.recordAccessGrant);
  const route = `/api/collections/${collection.id}?confirmDestructive=true`;
  if (publishedDefinitions) {
    const result = await api(request, 'DELETE', route);
    expect([204, 404, 409], 'published definitions are sealed').toContain(result.status);
  } else {
    await dropRow(request, route);
  }
}
/** A record; a lookup's value is a relationship (`{field: {data: {type, id}}}`), never an attribute. */
export function createRecord(request: APIRequestContext, collection: string, attributes: Json, relationships?: Json): Promise<string> {
  return createRow(request, `/api/${collection}`, collection, attributes, relationships);
}

/** Every same-origin request path the page makes, for a "never loads" assertion. */
export function requestedPaths(page: Page): string[] {
  const seen: string[] = [];
  page.on('request', sent => seen.push(new URL(sent.url()).pathname));
  return seen;
}
