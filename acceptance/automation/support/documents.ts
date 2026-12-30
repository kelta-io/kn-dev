/**
 * Support for the P6.12 documents cases (kn-dev specs/p6/12-documents.md §6): template and asset
 * config items, the block tree's builders, generation, previews, the binary downloads, hidden
 * fields, platform settings and cleanup in dependency order.
 *
 * Kelta Next only. Every path is under the tenant's API base (`API_BASE_URL` names the slug).
 */
import { createHash } from 'node:crypto';

import { expect, type APIRequestContext } from '@playwright/test';

import {
  admin,
  call,
  create,
  isRecord,
  resourceOf,
  resourcesOf,
  show,
  uniqueName,
  type ApiResult,
  type Client,
  type Resource,
  type Scratch,
} from './api';
import { profileId } from './approvals';
import { registerSecret } from './run-secrets';

export const TEMPLATES = '/api/document-templates';
export const ASSETS = '/api/document-assets';
export const DOCUMENTS = '/api/documents';
export const PREVIEWS = '/api/document-previews';
export const OPTIONS = '/api/document-template-options';
export const PDF = 'application/pdf';
export const JSON_API = 'application/vnd.api+json';

/** A 1×1 PNG, base64. */
export const PNG_1X1 =
  'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==';
/** An SVG image, base64: never a document asset (spec C9). */
export const SVG = Buffer.from('<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"/>').toString('base64');

// ---------------------------------------------------------------------------------------------
// The block tree (kn-protocol schemas/documents/document-template.v1.schema.json, spec §1)
// ---------------------------------------------------------------------------------------------

export type Node = Record<string, unknown>;

export function text(value: string, extra: Node = {}): Node {
  return { type: 'text', text: value, ...extra };
}

export function field(path: string, extra: Node = {}): Node {
  return { type: 'field', path, ...extra };
}

export function paragraph(...content: Node[]): Node {
  return { type: 'paragraph', content };
}

/** A paragraph's box, ticked when `when` holds (spec p6/18 R7). */
export function checkbox(when: Node, extra: Node = {}): Node {
  return { type: 'checkbox', when, ...extra };
}

/** A grid's cell holding `blocks` (spec p6/18 R1). */
export function cell(blocks: readonly Node[] = [], extra: Node = {}): Node {
  return { blocks, ...extra };
}

/** A grid of `columns` equal columns, its rows the cells of each (spec p6/18 R1). */
export function grid(columns: number, ...rows: readonly (readonly Node[])[]): Node {
  return {
    type: 'grid',
    columns: Array.from({ length: columns }, () => ({ fr: 1 })),
    rows: rows.map((cells) => ({ cells })),
  };
}

/** The first page's image of a preview (`isPngDataUri` checks it), to compare two drawings. */
export function firstPage(answer: Resource): string {
  const pages = answer.attributes.pages;
  const image: unknown = Array.isArray(pages) && isRecord(pages[0]) ? pages[0].image : undefined;
  if (!isPngDataUri(image)) throw new Error('the preview has no first page image');
  return image as string;
}

/** A template key no other case uses (`^[a-z][a-z0-9-]{0,62}$`). */
export function templateKey(prefix = 'acc-doc'): string {
  return uniqueName(prefix).replace(/_/g, '-');
}

/** A template item's attributes: active, of `collection`, with `body`. */
export function templateAttributes(collection: string, body: readonly Node[], extra: Node = {}): Node {
  return { key: templateKey(), label: 'Acceptance document', collection, active: true, body, ...extra };
}

// ---------------------------------------------------------------------------------------------
// Calls
// ---------------------------------------------------------------------------------------------

export function postTemplate(request: APIRequestContext, client: Client, attributes: Node): Promise<ApiResult> {
  return create(request, client, TEMPLATES, 'document-templates', attributes);
}

/** Creates a template and returns it; asserts 201. */
export async function createTemplate(request: APIRequestContext, client: Client, attributes: Node): Promise<Resource> {
  const created = await postTemplate(request, client, attributes);
  expect(created.status, show(created)).toBe(201);
  return resourceOf(created);
}

export function postAsset(request: APIRequestContext, client: Client, content: string, mediaType: string): Promise<ApiResult> {
  return create(request, client, ASSETS, 'document-assets', {
    key: templateKey('acc-asset'),
    label: 'Acceptance image',
    mediaType,
    content,
  });
}

export interface GenerateInput {
  readonly template: string;
  readonly collection: string;
  readonly record: string;
  readonly idempotencyKey?: string;
}

export function generate(request: APIRequestContext, client: Client, input: GenerateInput): Promise<ApiResult> {
  return create(request, client, DOCUMENTS, 'documents', { ...input });
}

/** Generates and returns the document; asserts 201. */
export async function generated(request: APIRequestContext, client: Client, input: GenerateInput): Promise<Resource> {
  const result = await generate(request, client, input);
  expect(result.status, show(result)).toBe(201);
  return resourceOf(result);
}

export function listDocuments(request: APIRequestContext, client: Client, scratch: Scratch, record: string): Promise<ApiResult> {
  return call(request, client, 'GET', `${DOCUMENTS}?filter[collection]=${scratch.name}&filter[record]=${record}`);
}

/** The ids of a record's documents as `client` lists them; asserts 200. */
export async function documentIds(request: APIRequestContext, client: Client, scratch: Scratch, record: string): Promise<string[]> {
  const listed = await listDocuments(request, client, scratch, record);
  expect(listed.status, show(listed)).toBe(200);
  return resourcesOf(listed).map((document) => document.id);
}

export function preview(request: APIRequestContext, client: Client, attributes: Node): Promise<ApiResult> {
  return create(request, client, PREVIEWS, 'document-previews', attributes);
}

/** Previews and returns the answer; asserts 201. */
export async function previewed(request: APIRequestContext, client: Client, attributes: Node): Promise<Resource> {
  const result = await preview(request, client, attributes);
  expect(result.status, show(result)).toBe(201);
  return resourceOf(result);
}

/** The formatted text a preview placed for the field inline at `pointer` (spec → Preview). */
export function valueAt(answer: Resource, pointer: string): string | undefined {
  const values = answer.attributes.values;
  if (!Array.isArray(values)) return undefined;
  const found = values.find((entry: unknown) => isRecord(entry) && entry.pointer === pointer);
  return isRecord(found) && typeof found.text === 'string' ? found.text : undefined;
}

/** Every Unicode space as one ASCII space, so CLDR's no-break spaces compare plainly. */
export function spaces(value: string | undefined): string {
  return (value ?? '').replace(/[\s  ]+/g, ' ');
}

export interface RawAnswer {
  readonly status: number;
  readonly headers: Record<string, string>;
  readonly bytes: Buffer;
}

/** One call with any `Accept` and extra headers; the body as bytes (the PDF download). */
export async function raw(
  request: APIRequestContext,
  client: Client,
  method: 'GET' | 'PATCH' | 'DELETE',
  path: string,
  headers: Record<string, string>,
  body?: unknown,
): Promise<RawAnswer> {
  if (client.token === null || client.token === '') throw new Error(`${client.label}: a token is required`);
  const all: Record<string, string> = { ...headers, Authorization: `Bearer ${registerSecret(client.token)}` };
  if (body !== undefined) all['Content-Type'] = JSON_API;
  const response = await request.fetch(`${client.base}${path}`, {
    method,
    headers: all,
    data: body === undefined ? undefined : JSON.stringify(body),
    failOnStatusCode: false,
  });
  return { status: response.status(), headers: response.headers(), bytes: await response.body() };
}

export function sha256Hex(bytes: Buffer): string {
  return createHash('sha256').update(bytes).digest('hex');
}

/** A `data:image/png;base64,` URI's bytes start with the PNG signature. */
export function isPngDataUri(value: unknown): boolean {
  const prefix = 'data:image/png;base64,';
  if (typeof value !== 'string' || !value.startsWith(prefix)) return false;
  const bytes = Buffer.from(value.slice(prefix.length), 'base64');
  return bytes.subarray(0, 8).equals(Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]));
}

// ---------------------------------------------------------------------------------------------
// Fields, field security and settings
// ---------------------------------------------------------------------------------------------

/** Adds one field to an existing scratch collection (a rollup once its child exists); asserts 201. */
export async function addField(
  request: APIRequestContext,
  client: Client,
  scratch: Scratch,
  { name, type, ...attributes }: { name: string; type: string; [attribute: string]: unknown },
): Promise<void> {
  const added = await create(
    request,
    client,
    '/api/fields',
    'fields',
    { name, displayName: name, fieldType: type, ...attributes },
    { collectionId: { data: { type: 'collections', id: scratch.id } } },
  );
  expect(added.status, show(added)).toBe(201);
}

export async function fieldId(request: APIRequestContext, scratch: Scratch, name: string): Promise<string> {
  const result = await call(request, admin, 'GET', `/api/fields?filter[collectionId][eq]=${scratch.id}&filter[name][eq]=${name}`);
  expect(result.status, show(result)).toBe(200);
  const [found] = resourcesOf(result);
  expect(found, show(result)).toBeDefined();
  return found.id;
}

/** Hides `scratch.name` from `profile` (spec p2/24); returns the grant's id. */
export async function hideField(request: APIRequestContext, profile: string, scratch: Scratch, name: string): Promise<string> {
  const hidden = await create(
    request,
    admin,
    '/api/profile-field-permissions',
    'profile-field-permissions',
    { visibility: 'HIDDEN' },
    {
      profileId: { data: { type: 'profiles', id: await profileId(request, profile) } },
      fieldId: { data: { type: 'fields', id: await fieldId(request, scratch, name) } },
    },
  );
  expect(hidden.status, show(hidden)).toBe(201);
  return resourceOf(hidden).id;
}

/** Removes a grant `hideField` made; asserts 204. */
export async function unhideField(request: APIRequestContext, grantId: string): Promise<void> {
  await deleted(request, admin, `/api/profile-field-permissions/${grantId}`);
}

// ---------------------------------------------------------------------------------------------
// Cleanup: every delete asserts its status, so a cleanup that leaks fails the run (spec §6)
// ---------------------------------------------------------------------------------------------

/** DELETE `path` as `client`; asserts 204. */
export async function deleted(request: APIRequestContext, client: Client, path: string): Promise<void> {
  const result = await call(request, client, 'DELETE', path);
  expect(result.status, `DELETE ${path}: ${show(result)}`).toBe(204);
}

/** Drops a scratch collection with its records and documents (spec C28); asserts 204. */
export async function drop(request: APIRequestContext, scratch: Scratch | null): Promise<void> {
  if (scratch !== null) await deleted(request, admin, `/api/collections/${scratch.id}?confirmDestructive=true`);
}

/** Deletes one field of a scratch collection (a rollup before its child collection); asserts 204. */
export async function dropField(request: APIRequestContext, scratch: Scratch, name: string): Promise<void> {
  await deleted(request, admin, `/api/fields/${await fieldId(request, scratch, name)}?confirmDestructive=true`);
}

/** The tenant's own id, from `GET /api/me` as the tenant admin. */
async function tenantId(request: APIRequestContext): Promise<string> {
  const result = await call(request, admin, 'GET', '/api/me');
  expect(result.status, show(result)).toBe(200);
  const tenant = resourceOf(result).relationships?.tenant;
  const data = isRecord(tenant) && isRecord(tenant.data) ? tenant.data : {};
  expect(typeof data.id, show(result)).toBe('string');
  return String(data.id);
}

/** Tenant A's platform-admin path for tenant-scope setting values (the quota cases use it too). */
async function tenantSettingValues(request: APIRequestContext): Promise<string> {
  return `/api/admin/tenants/${encodeURIComponent(await tenantId(request))}/setting-values`;
}

/** Tenant A's stored tenant-scope row of `key`, read by the platform admin, or `undefined`. */
async function tenantRow(request: APIRequestContext, operator: Client, key: string): Promise<Resource | undefined> {
  const path = await tenantSettingValues(request);
  const listed = await call(request, operator, 'GET', `${path}?filter%5Bkey%5D=${encodeURIComponent(key)}`);
  expect(listed.status, show(listed)).toBe(200);
  return resourcesOf(listed).find((row) => row.attributes.key === key && row.attributes.scope === 'tenant');
}

/**
 * Records tenant A's tenant-scope state of `key` as the platform admin and returns the step that
 * puts exactly that state back, whatever was written since: the earlier value, or no row. Taken
 * before a write that a broken build might accept, so the case never leaves its value behind or
 * removes one that was there before it.
 */
export async function snapshotTenantSetting(
  request: APIRequestContext,
  operator: Client,
  key: string,
): Promise<() => Promise<void>> {
  const path = await tenantSettingValues(request);
  const before = await tenantRow(request, operator, key);
  return async () => {
    const now = await tenantRow(request, operator, key);
    if (before === undefined) {
      if (now !== undefined) await deleted(request, operator, `${path}/${encodeURIComponent(now.id)}`);
      return;
    }
    if (now === undefined) {
      const made = await create(request, operator, path, 'setting-values', {
        key,
        scope: 'tenant',
        value: before.attributes.value,
      });
      expect(made.status, show(made)).toBe(201);
      return;
    }
    const restored = await call(request, operator, 'PATCH', `${path}/${encodeURIComponent(now.id)}`, {
      data: { type: 'setting-values', id: now.id, attributes: { value: before.attributes.value } },
    });
    expect(restored.status, show(restored)).toBe(200);
  };
}

/**
 * Writes tenant A's tenant-scope value of a protected setting as the platform admin (through
 * `/api/admin/tenants/{id}/setting-values`). The platform value, which every tenant inherits, is
 * never touched; `snapshotTenantSetting` puts the earlier state back.
 */
export async function writeProtectedTenantSetting(
  request: APIRequestContext,
  operator: Client,
  key: string,
  value: unknown,
): Promise<void> {
  const path = await tenantSettingValues(request);
  const now = await tenantRow(request, operator, key);
  if (now === undefined) {
    const made = await create(request, operator, path, 'setting-values', { key, scope: 'tenant', value });
    expect(made.status, show(made)).toBe(201);
    return;
  }
  const written = await call(request, operator, 'PATCH', `${path}/${encodeURIComponent(now.id)}`, {
    data: { type: 'setting-values', id: now.id, attributes: { value } },
  });
  expect(written.status, show(written)).toBe(200);
}
