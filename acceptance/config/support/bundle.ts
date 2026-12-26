/** A bundle as a client sends it: `files` plus `bundle` (spec p2/36 R3). */
import { expect, type APIRequestContext } from '@playwright/test';
import { admin, attributesOf, call, isRecord, show, type ApiResult, type Client } from './api';
import { fileOf, planOf, type TreeFile } from './tree';
import { withCollectionPrefix } from '../../support/wire';

export interface SeedRecord {
  readonly collection: string;
  readonly key: string;
  readonly attributes: Record<string, unknown>;
  readonly relationships?: Record<string, { collection: string; key: string }>;
}

export function manifest(name: string, version: string, requires: Record<string, unknown> = {}): Record<string, unknown> {
  return { formatVersion: 1, name, version, title: name, requires };
}

export function bundleOf(bundle: Record<string, unknown>, seed: readonly SeedRecord[] = []): Record<string, unknown> {
  return { manifest: bundle, seed };
}

export async function planBundle(
  request: APIRequestContext,
  files: readonly TreeFile[],
  bundle: Record<string, unknown>,
  client: Client = admin,
): Promise<ApiResult> {
  const body = { data: { type: 'config-plans', attributes: { environment: 'default', files, bundle } } };
  return call(request, 'POST', '/api/admin/config/plans', body, client);
}

/**
 * A sealed tree of one new collection. Sealing is p2/20's: a real export of a scratch collection
 * limited to that root, so its manifest and hashes are the server's, not this suite's.
 */
export async function sealedTree(
  request: APIRequestContext,
  name: string,
  fields: readonly string[] = ['title'],
  selfLookup?: string,
  exactPrefix?: string,
): Promise<TreeFile[]> {
  const create = (idPrefix: string) => call(request, 'POST', '/api/collections', {
    data: { type: 'collections', attributes: { name, displayName: name, idPrefix } },
  });
  const created = exactPrefix === undefined ? await withCollectionPrefix(name, create) : await create(exactPrefix);
  expect(created.status, show(created)).toBe(201);
  const id = String((created.body.data as { id?: unknown }).id);
  for (const field of fields) {
    const made = await call(request, 'POST', '/api/fields', {
      data: {
        type: 'fields',
        attributes: { name: field, displayName: field, fieldType: 'STRING' },
        relationships: { collectionId: { data: { type: 'collections', id } } },
      },
    });
    expect(made.status, show(made)).toBe(201);
  }
  if (selfLookup !== undefined) {
    const reference = { data: { type: 'collections', id } };
    const made = await call(request, 'POST', '/api/fields', {
      data: {
        type: 'fields',
        attributes: { name: selfLookup, displayName: selfLookup, fieldType: 'LOOKUP' },
        relationships: { collectionId: reference, referenceCollectionId: reference },
      },
    });
    expect(made.status, show(made)).toBe(201);
  }
  const body = { data: { type: 'config-exports', attributes: { roots: [{ type: 'collections', key: name }], closure: 'dependants-with-dependencies' } } };
  const exported = await call(request, 'POST', '/api/admin/config/exports', body);
  expect(exported.status, show(exported)).toBe(200);
  const files = attributesOf(exported).files;
  if (!Array.isArray(files)) throw new Error('export has no files');
  await call(request, 'DELETE', `/api/collections/${id}?confirmDestructive=true`);
  return files.filter(isRecord).map((file) => ({ path: String(file.path), content: String(file.content) }));
}

/** Retain the immutable collection identity across adoption and package versions. */
export function collectionPrefix(files: readonly TreeFile[], name: string): string {
  const idPrefix: unknown = JSON.parse(fileOf(files, 'collections', name).content).idPrefix;
  if (typeof idPrefix !== 'string' || !/^[a-z]{3}$/.test(idPrefix)) throw new Error(`collection ${name} has no valid prefix`);
  return idPrefix;
}

export async function install(
  request: APIRequestContext,
  files: readonly TreeFile[],
  bundle: Record<string, unknown>,
  allowDestructive = false,
): Promise<ApiResult> {
  const planned = planOf(await planBundle(request, files, bundle));
  const body = { data: { type: 'config-applies', attributes: { environment: 'default', files, bundle, planDigest: planned.digest, allowDestructive } } };
  return call(request, 'POST', '/api/admin/config/applies', body);
}

export const seed = (collection: string, key: string, attributes: Record<string, unknown>): SeedRecord => ({ collection, key, attributes });

export async function rows(request: APIRequestContext, collection: string): Promise<Record<string, unknown>[]> {
  const list = await call(request, 'GET', `/api/${collection}?page[size]=200`);
  expect(list.status, show(list)).toBe(200);
  return Array.isArray(list.body.data) ? list.body.data.filter(isRecord) : [];
}
