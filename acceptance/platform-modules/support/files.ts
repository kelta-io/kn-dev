/**
 * Helpers for tests/files.spec.ts: kn-files attachments (kn-dev specs/p6/04-files-attachments.md).
 * Not a test file.
 *
 * Status (2026-11-20): written with spec p6/04 and checked against the slice's code. Every case is
 * declared with `forSlice('p6/04')` and skips until the stack under test has built the slice
 * (KN_PHASE=6 with KN_SLICES naming p6/04). Routes, attribute names and error codes are the spec's.
 *
 * Environment, beyond ./api.ts:
 *   MEMBER_TOKEN       a tenant A user on the Standard User profile: the access cases need it.
 *   PLATFORM_BASE_URL  a platform admin (./observability.ts): the ceiling, budget and link-expiry
 *   PLATFORM_TOKEN     cases change platform settings and restore them.
 *
 * Upload and download links are bearer capabilities: they are registered with the run's secret
 * inventory and never printed.
 */
import { withCollectionPrefix } from '../../support/wire';
import { createHash, randomBytes } from 'node:crypto';

import { expect, type APIRequestContext } from '@playwright/test';

import { grantOwnedRecordAccess, releaseOwnedRecordAccess, type FixtureCall, type FixtureSettle, type RecordAccess } from '../../support/owned-record-access';
import { admin, call, isRecord, resourceOf, show, until, type ApiResult, type Client } from './api';
import { registerSecret } from './run-secrets';
import { sliceBuilt } from './slices';

export const ATTACHMENTS = '/modules/kn-files/attachments';

/** A PNG's signature and a minimal IHDR: sniffs as `image/png` (spec C10). */
export const PNG = Buffer.concat([
  Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
  Buffer.from('0000000d49484452000000010000000108060000001f15c489', 'hex'),
  randomBytes(64),
]);

/** Markup that claims nothing: sniffs as neither text/plain nor any allowed type (spec C10). */
export const HTML = Buffer.from('<!doctype html><script>parent.alert(1)</script>');

/** An executable header (`MZ`): never allowed. */
export const EXE = Buffer.concat([Buffer.from('MZ'), randomBytes(128)]);

export function sha256Hex(bytes: Buffer): string {
  return createHash('sha256').update(bytes).digest('hex');
}

/** A collection name no other case or run uses (`^[a-z][a-z0-9-]*$`). */
export function collectionName(): string {
  return `files-${Date.now().toString(36)}${Math.random().toString(36).slice(2, 7)}`;
}

export interface Parent {
  readonly collectionId: string;
  readonly collection: string;
  readonly record: string;
  readonly grants: string[];
}

function fixtureCall(request: APIRequestContext, client: Client): FixtureCall {
  return async (method, path, body) => {
    const result = await call(request, client, method, path, body);
    return { status: result.status, body: result.body };
  };
}

const settle: FixtureSettle = async (description, check) => {
  const ok = await until(check, (value) => value, 30_000);
  if (!ok) throw new Error(`timed out: ${description}`);
};

/** A user collection with one `title` field and one record, made by tenant A's admin. */
export async function parentRecord(request: APIRequestContext, client: Client = admin): Promise<Parent> {
  const name = collectionName();
  const created = await withCollectionPrefix(name, (idPrefix) => call(request, client, 'POST', '/api/collection-definitions', {
    data: {
      type: 'collection-definitions',
      attributes: { name, displayName: name, idPrefix, displayField: 'title', fields: [{ name: 'title', displayName: 'Title', type: 'STRING' }] },
    },
  }));
  expect([200, 201], show(created)).toContain(created.status);
  // A `collection-definitions` resource is named by the collection's name; the grants and the
  // delete name its `collections` row.
  const found = await call(request, client, 'GET', `/api/collections?filter[name][eq]=${name}`);
  const rows = isRecord(found.body) && Array.isArray(found.body.data) ? found.body.data : [];
  expect(rows.length, show(found)).toBe(1);
  const collectionId = String((rows[0] as { id: unknown }).id);
  const grants: string[] = [];
  const recordAccessGrant = await grantOwnedRecordAccess(fixtureCall(request, client), settle, sliceBuilt('p2/14'),
    { id: collectionId, name }, { canRead: true, canCreate: true });
  if (recordAccessGrant !== undefined) grants.push(recordAccessGrant);
  const routed = await until(() => call(request, client, 'GET', `/api/${name}?page[size]=1`), (r) => r.status === 200, 30_000);
  expect(routed.status, show(routed)).toBe(200);
  const record = await call(request, client, 'POST', `/api/${name}`, { data: { type: name, attributes: { title: 'parent' } } });
  expect(record.status, show(record)).toBe(201);
  return { collectionId, collection: name, record: String(resourceOf(record).id), grants };
}

/** Grants `who`'s profile `access` on the parent's collection (spec p2/14's object grants). */
export async function grant(request: APIRequestContext, parent: Parent, who: Client, access: RecordAccess): Promise<void> {
  const id = await grantOwnedRecordAccess(
    fixtureCall(request, admin),
    settle,
    sliceBuilt('p2/14'),
    { id: parent.collectionId, name: parent.collection },
    access,
    fixtureCall(request, who),
  );
  if (id !== undefined) parent.grants.push(id);
}

export async function dropParent(request: APIRequestContext, parent: Parent): Promise<void> {
  for (const id of parent.grants.splice(0)) await releaseOwnedRecordAccess(fixtureCall(request, admin), settle, id);
  await call(request, admin, 'DELETE', `/api/collections/${parent.collectionId}?confirmDestructive=true`);
}

export interface Upload {
  readonly url: string;
  readonly method: string;
  readonly headers: Record<string, string>;
  readonly expiresAt: string;
}

export interface Declared {
  readonly name?: string;
  readonly size?: number;
  readonly declaredType?: string;
  readonly sha256?: string;
}

/** `POST /attachments` for `bytes`; asserts nothing. `declared` overrides any attribute. */
export function createAttachment(
  request: APIRequestContext,
  client: Client,
  parent: Parent,
  bytes: Buffer,
  declared: Declared = {},
): Promise<ApiResult> {
  return call(request, client, 'POST', ATTACHMENTS, {
    data: {
      type: 'attachments',
      attributes: {
        collection: parent.collection,
        record: parent.record,
        name: declared.name ?? 'photo.png',
        size: declared.size ?? bytes.length,
        declaredType: declared.declaredType ?? 'image/png',
        sha256: declared.sha256 ?? sha256Hex(bytes),
      },
    },
  });
}

export function uploadOf(result: ApiResult): Upload {
  // The resource's own meta (kn-protocol openapi/modules/kn-files.yaml `createdDocument`).
  const data = result.body.data;
  const meta = isRecord(data) ? data.meta : undefined;
  if (!isRecord(meta) || !isRecord(meta.upload)) throw new Error(`no meta.upload: ${show(result)}`);
  const upload = meta.upload;
  const headers = isRecord(upload.headers) ? (upload.headers as Record<string, string>) : {};
  return { url: registerSecret(String(upload.url)), method: String(upload.method), headers, expiresAt: String(upload.expiresAt) };
}

/** `PUT`s `bytes` to an upload link with its headers (overridable); answers the store's status. */
export async function put(
  request: APIRequestContext,
  upload: Upload,
  bytes: Buffer,
  headers: Record<string, string> = {},
): Promise<number> {
  const response = await request.fetch(upload.url, {
    method: 'PUT',
    headers: { ...upload.headers, ...headers },
    data: bytes,
    failOnStatusCode: false,
    maxRedirects: 0,
  });
  return response.status();
}

export function complete(request: APIRequestContext, client: Client, id: string): Promise<ApiResult> {
  return call(request, client, 'POST', `${ATTACHMENTS}/${id}/completions`);
}

/** Create, `PUT` and complete; expects `STORED` and answers the resource's id. */
export async function stored(
  request: APIRequestContext,
  client: Client,
  parent: Parent,
  bytes: Buffer = PNG,
  declared: Declared = {},
): Promise<string> {
  const created = await createAttachment(request, client, parent, bytes, declared);
  expect(created.status, show(created)).toBe(201);
  const id = String(resourceOf(created).id);
  expect(await put(request, uploadOf(created), bytes)).toBe(200);
  const done = await complete(request, client, id);
  expect(done.status, show(done)).toBe(200);
  expect(resourceOf(done).attributes.status).toBe('STORED');
  return id;
}

export function list(request: APIRequestContext, client: Client, parent: Parent): Promise<ApiResult> {
  const query = `filter[collection]=${encodeURIComponent(parent.collection)}&filter[record]=${encodeURIComponent(parent.record)}`;
  return call(request, client, 'GET', `${ATTACHMENTS}?${query}`);
}

export function downloadLink(request: APIRequestContext, client: Client, id: string): Promise<ApiResult> {
  return call(request, client, 'POST', `${ATTACHMENTS}/${id}/download-links`);
}

export function linkOf(result: ApiResult): string {
  return registerSecret(String(resourceOf(result).attributes.url));
}

/** Expects `Cache-Control: no-store` on a kn-files answer (spec → Routes). */
export function expectNoStore(result: ApiResult): void {
  expect(result.headers['cache-control'] ?? '', 'Cache-Control').toContain('no-store');
}
