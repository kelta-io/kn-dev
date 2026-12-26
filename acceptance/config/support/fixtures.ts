/** The collections cases build on, through the same API a tenant uses. Returns ids by name. */
import { expect, type APIRequestContext } from '@playwright/test';
import { withCollectionPrefix } from '../../support/wire';
import { packagePrefix, packagePrefixes } from '../../support/package-prefix';
import { admin, call, isRecord, show, uniqueName, type Client } from './api';

export interface Built {
  readonly name: string;
  readonly id: string;
}

const idOf = (data: unknown): string => {
  if (!isRecord(data) || typeof data.id !== 'string') throw new Error('expected one resource');
  return data.id;
};

/** A new authored tree item selects its immutable prefix without writing a probe collection. */
export async function collectionItem(
  request: APIRequestContext,
  name: string,
  attributes: Record<string, unknown> = {},
): Promise<Record<string, unknown>> {
  const prefixes = await packagePrefixes(request, admin,
    (context, client, method, path) => call(context, method, path, undefined, client), [name]);
  return { name, displayName: name, idPrefix: packagePrefix(prefixes, name), ...attributes };
}

/** A user collection with STRING fields, as `/api/collections` and `/api/fields` make them. */
export async function createCollection(
  request: APIRequestContext,
  fields: readonly string[] = [],
  client: Client = admin,
  name = uniqueName(),
): Promise<Built> {
  const created = await withCollectionPrefix(name, (idPrefix) => call(request, 'POST', '/api/collections', {
    data: { type: 'collections', attributes: { name, displayName: name, idPrefix } },
  }, client));
  expect(created.status, show(created)).toBe(201);
  const built = { name, id: idOf(created.body.data) };
  for (const field of fields) await createField(request, built, field, 'STRING', undefined, client);
  return built;
}

export async function createField(
  request: APIRequestContext,
  collection: Built,
  name: string,
  fieldType = 'STRING',
  relationships: Record<string, unknown> = {},
  client: Client = admin,
): Promise<string> {
  const body = {
    data: {
      type: 'fields',
      attributes: { name, displayName: name, fieldType },
      relationships: { collectionId: { data: { type: 'collections', id: collection.id } }, ...relationships },
    },
  };
  const created = await call(request, 'POST', '/api/fields', body, client);
  expect(created.status, show(created)).toBe(201);
  return idOf(created.body.data);
}

export async function dropCollection(request: APIRequestContext, collection: Built, client: Client = admin): Promise<void> {
  await call(request, 'DELETE', `/api/collections/${collection.id}?confirmDestructive=true`, undefined, client);
}

/** Changes a collection outside any apply: the write a tree does not know about. */
export async function describeCollection(
  request: APIRequestContext,
  collection: Built,
  description: string,
  client: Client = admin,
): Promise<void> {
  const body = { data: { type: 'collections', id: collection.id, attributes: { description } } };
  const result = await call(request, 'PATCH', `/api/collections/${collection.id}`, body, client);
  expect(result.status, show(result)).toBe(200);
}

export async function createRecord(
  request: APIRequestContext,
  collection: Built,
  attributes: Record<string, unknown>,
  client: Client = admin,
): Promise<string> {
  const body = { data: { type: collection.name, attributes } };
  const result = await call(request, 'POST', `/api/${collection.name}`, body, client);
  expect(result.status, show(result)).toBe(201);
  return idOf(result.body.data);
}

/** A field's natural key: `collectionId.name`, the reference part being the collection's key. */
export const fieldKey = (collection: string, name: string): string => `${collection}.${name}`;

/** The authored item of a field. */
export function fieldItem(collection: string, name: string, fieldType = 'STRING'): Record<string, unknown> {
  return { collectionId: collection, name, fieldType, displayName: name };
}

/** The one tenant setting whose value is environment-specific (`x-kn-env`, spec p2/20 → overlays). */
const ENVIRONMENT_SETTING = 'edge.cors.allowed-origin-patterns';

/**
 * Runs `body` while the tenant holds an environment value, so its export carries a `$knEnv`
 * placeholder and an overlay entry; the value is removed afterwards. A guard setting: the admin's
 * signed-in session may write it, a PAT may not.
 */
export async function withEnvironmentValue<T>(request: APIRequestContext, body: () => Promise<T>, client: Client = admin): Promise<T> {
  const made = await call(request, 'POST', '/api/admin/setting-values', {
    data: { type: 'setting-values', attributes: { key: ENVIRONMENT_SETTING, scope: 'tenant', value: ['https://acc-config.example.com'] } },
  }, client);
  expect(made.status, show(made)).toBe(201);
  const id = String((made.body.data as { id?: unknown }).id);
  try {
    return await body();
  } finally {
    const removed = await call(request, 'DELETE', `/api/admin/setting-values/${id}`, undefined, client);
    expect(removed.status, show(removed)).toBe(204);
  }
}
