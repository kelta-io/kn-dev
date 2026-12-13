/**
 * P9.12 — node lifecycle helpers: templates, provisions, offboardings, their export files and
 * tombstones (spec: kn-dev/specs/p9/12-node-lifecycle.md). Not a test file.
 *
 * The export routes answer bytes, not JSON:API (spec R35), so `fetchBytes` reads them raw.
 */
import { expect, type APIRequestContext } from '@playwright/test';
import { createHash } from 'node:crypto';
import { gunzipSync } from 'node:zlib';

import { admin, call, isRecord, resourceOf, resourcesOf, RUN, sleep, type ApiResult, type Client, type Resource } from './org-tree';
import { nodeOf, type Collection } from './reach';

export const TEMPLATES = 'org-node-templates';
export const PROVISIONS = '/api/org-node-provisions';
export const OFFBOARDINGS = 'org-node-offboardings';
export const TOMBSTONES = 'org-node-tombstones';
export const PURGE_DELAY = 'org-tree.offboarding.purge-delay-hours';
export const OFFBOARDING_WAIT_MS = Number(process.env.OFFBOARDING_WAIT_MS ?? '120000');

export function show(result: ApiResult): string {
  return JSON.stringify(result.body);
}

// ---------------------------------------------------------------------------------------------
// Templates (spec R1–R6)
// ---------------------------------------------------------------------------------------------

export interface Seed {
  readonly collection: string;
  readonly key: string;
  readonly attributes: Record<string, unknown>;
  readonly relationships?: Record<string, { collection: string; key: string }>;
}

/** A seed of `collection` (support/reach.ts: `name` and a self-`ref`), optionally referencing another seed. */
export function seed(collection: Collection, key: string, name: string, refKey?: string): Seed {
  return {
    collection: collection.name,
    key,
    attributes: { name },
    relationships: refKey === undefined ? undefined : { ref: { collection: collection.name, key: refKey } },
  };
}

export function templateName(tag: string): string {
  return `acc-p912-${tag}-${RUN}`.toLowerCase().replace(/[^a-z0-9-]/g, '-').slice(0, 63);
}

export function postTemplate(request: APIRequestContext, client: Client, attributes: Record<string, unknown>): Promise<ApiResult> {
  return call(request, client, 'POST', `/api/${TEMPLATES}`, { data: { type: TEMPLATES, attributes } });
}

export async function createTemplate(request: APIRequestContext, attributes: Record<string, unknown>): Promise<string> {
  const result = await postTemplate(request, admin, { displayName: 'P9.12 template', ...attributes });
  expect(result.status, `create template: ${show(result)}`).toBe(201);
  return resourceOf(result).id;
}

export async function deleteTemplate(request: APIRequestContext, id: string): Promise<void> {
  const result = await call(request, admin, 'DELETE', `/api/${TEMPLATES}/${encodeURIComponent(id)}`);
  expect([204, 404], `clean up template ${id}: ${show(result)}`).toContain(result.status);
}

// ---------------------------------------------------------------------------------------------
// Provisions (spec R7–R15)
// ---------------------------------------------------------------------------------------------

export interface ProvisionInput {
  readonly template: string;
  readonly parent: string;
  readonly name: string;
  readonly externalKey?: string;
  readonly admin?: Record<string, unknown>;
}

export function provisionDocument(input: ProvisionInput): unknown {
  const attributes: Record<string, unknown> = { name: input.name };
  if (input.externalKey !== undefined) attributes.externalKey = input.externalKey;
  if (input.admin !== undefined) attributes.admin = input.admin;
  return {
    data: {
      type: 'org-node-provisions',
      attributes,
      relationships: {
        template: { data: { type: TEMPLATES, id: input.template } },
        parent: { data: { type: 'org-nodes', id: input.parent } },
      },
    },
  };
}

export function provision(request: APIRequestContext, client: Client, input: ProvisionInput): Promise<ApiResult> {
  return call(request, client, 'POST', PROVISIONS, provisionDocument(input));
}

/** Provisions as `client`, asserts `201`, returns the new node's id. */
export async function provisioned(request: APIRequestContext, client: Client, input: ProvisionInput): Promise<string> {
  const result = await provision(request, client, input);
  expect(result.status, `provision ${input.name}: ${show(result)}`).toBe(201);
  return resourceOf(result).id;
}

/** The records of `collection` at `node`, as the admin (a root binding). */
export async function recordsAt(request: APIRequestContext, collection: Collection, node: string): Promise<Resource[]> {
  const result = await call(request, admin, 'GET', `/api/${collection.name}?page[size]=200`);
  expect(result.status, show(result)).toBe(200);
  return resourcesOf(result).filter((row) => nodeOf(row) === node);
}

/**
 * Empties a provisioned node so it can be deleted: its records in `collections` and its node
 * values, then the node itself. Assignments are the caller's to retire first. Best effort, checked.
 */
export async function clearNode(request: APIRequestContext, node: string, collections: readonly Collection[]): Promise<void> {
  for (const collection of collections) {
    for (const row of await recordsAt(request, collection, node)) {
      const result = await call(request, admin, 'DELETE', `/api/${collection.name}/${row.id}`);
      expect([204, 404], `clean up record ${row.id}: ${show(result)}`).toContain(result.status);
    }
  }
  const values = await call(request, admin, 'GET', `/api/admin/setting-values?filter[orgNodeId]=${encodeURIComponent(node)}`);
  if (values.status === 200) {
    for (const row of resourcesOf(values)) {
      const result = await call(request, admin, 'DELETE', `/api/admin/setting-values/${row.id}`);
      expect([204, 404], `clean up value ${row.id}: ${show(result)}`).toContain(result.status);
    }
  }
  const result = await call(request, admin, 'DELETE', `/api/org-nodes/${encodeURIComponent(node)}`);
  expect([204, 404], `clean up node ${node}: ${show(result)}`).toContain(result.status);
}

// ---------------------------------------------------------------------------------------------
// Offboardings (spec R22–R40)
// ---------------------------------------------------------------------------------------------

export function startOffboarding(request: APIRequestContext, client: Client, node: string): Promise<ApiResult> {
  return call(request, client, 'POST', `/api/${OFFBOARDINGS}`, {
    data: { type: OFFBOARDINGS, attributes: {}, relationships: { orgNode: { data: { type: 'org-nodes', id: node } } } },
  });
}

export async function offboard(request: APIRequestContext, node: string): Promise<string> {
  const result = await startOffboarding(request, admin, node);
  expect(result.status, `offboard ${node}: ${show(result)}`).toBe(202);
  return resourceOf(result).id;
}

export function patchOffboarding(request: APIRequestContext, client: Client, id: string, attributes: Record<string, unknown>): Promise<ApiResult> {
  return call(request, client, 'PATCH', `/api/${OFFBOARDINGS}/${id}`, { data: { type: OFFBOARDINGS, id, attributes } });
}

/** Reads the offboarding as the admin until its status is one of `statuses`. */
export async function offboardingIn(request: APIRequestContext, id: string, statuses: readonly string[]): Promise<Resource> {
  const deadline = Date.now() + OFFBOARDING_WAIT_MS;
  let last: ApiResult = { status: 0, body: {} };
  while (Date.now() < deadline) {
    last = await call(request, admin, 'GET', `/api/${OFFBOARDINGS}/${id}`);
    if (last.status === 200 && statuses.includes(String(resourceOf(last).attributes.status))) {
      return resourceOf(last);
    }
    await sleep(500);
  }
  throw new Error(`offboarding ${id} not in ${statuses.join('|')} after ${OFFBOARDING_WAIT_MS} ms: ${show(last)}`);
}

export interface Bytes {
  readonly status: number;
  readonly bytes: Buffer;
  readonly headers: Record<string, string>;
}

/** A raw GET with `client`'s token: the export files are not JSON:API (spec R35). */
export async function fetchBytes(request: APIRequestContext, client: Client, path: string): Promise<Bytes> {
  const response = await request.fetch(`${client.base}${path}`, {
    method: 'GET',
    headers: { Authorization: `Bearer ${client.token}` },
    failOnStatusCode: false,
  });
  return { status: response.status(), bytes: await response.body(), headers: response.headers() };
}

export function sha256(bytes: Buffer): string {
  return createHash('sha256').update(bytes).digest('hex');
}

export interface Part {
  readonly n: number;
  readonly name: string;
  readonly kind: string;
  readonly sha256: string;
  readonly rows?: number;
}

export interface Manifest {
  readonly bytes: Buffer;
  readonly body: Record<string, unknown>;
  readonly parts: Part[];
}

export async function manifestOf(request: APIRequestContext, client: Client, id: string): Promise<Manifest> {
  const fetched = await fetchBytes(request, client, `/api/${OFFBOARDINGS}/${id}/export/manifest`);
  expect(fetched.status, `manifest of ${id}: ${fetched.bytes.toString('utf8').slice(0, 300)}`).toBe(200);
  const body = JSON.parse(fetched.bytes.toString('utf8')) as Record<string, unknown>;
  const parts = Array.isArray(body.parts) ? (body.parts as Part[]) : [];
  return { bytes: fetched.bytes, body, parts };
}

/** The rows of one `ndjson` part (gzip JSON Lines, spec R32), checked against its digest. */
export async function rowsOf(request: APIRequestContext, client: Client, id: string, part: Part): Promise<Record<string, unknown>[]> {
  const fetched = await fetchBytes(request, client, `/api/${OFFBOARDINGS}/${id}/export/parts/${part.n}`);
  expect(fetched.status, `part ${part.name}`).toBe(200);
  expect(sha256(fetched.bytes), `part ${part.name} matches the manifest`).toBe(part.sha256);
  return gunzipSync(fetched.bytes)
    .toString('utf8')
    .split('\n')
    .filter((line) => line.trim() !== '')
    .map((line) => JSON.parse(line) as Record<string, unknown>);
}

/** Every row of the parts whose name starts with `prefix`. */
export async function exportRows(request: APIRequestContext, client: Client, id: string, manifest: Manifest, prefix: string): Promise<Record<string, unknown>[]> {
  const rows: Record<string, unknown>[] = [];
  for (const part of manifest.parts.filter((p) => p.kind === 'ndjson' && p.name.startsWith(prefix))) {
    rows.push(...(await rowsOf(request, client, id, part)));
  }
  return rows;
}

export function idsOf(rows: readonly Record<string, unknown>[]): string[] {
  return rows.map((row) => String(row.id)).sort();
}

/** The tenant's own value of `key` at scope tenant, through the admin's setting values. */
export async function ownTenantValue(request: APIRequestContext, key: string): Promise<{ id: string; value: unknown } | null> {
  const result = await call(request, admin, 'GET', `/api/admin/setting-values?filter[key]=${encodeURIComponent(key)}&filter[scope]=tenant`);
  expect(result.status, show(result)).toBe(200);
  const rows = resourcesOf(result).filter((row) => row.attributes.key === key && row.attributes.scope === 'tenant');
  return rows.length === 0 ? null : { id: rows[0].id, value: rows[0].attributes.value };
}

/** Sets the tenant's own value of `key`; returns what was there before, for `putBack`. */
export async function setOwnTenantValue(request: APIRequestContext, key: string, value: unknown): Promise<{ id: string; value: unknown } | null> {
  const before = await ownTenantValue(request, key);
  const result =
    before === null
      ? await call(request, admin, 'POST', '/api/admin/setting-values', { data: { type: 'setting-values', attributes: { key, scope: 'tenant', value } } })
      : await call(request, admin, 'PATCH', `/api/admin/setting-values/${before.id}`, { data: { type: 'setting-values', id: before.id, attributes: { value } } });
  expect([200, 201], `set ${key}: ${show(result)}`).toContain(result.status);
  return before;
}

export async function putBack(request: APIRequestContext, key: string, before: { id: string; value: unknown } | null): Promise<void> {
  if (before !== null) {
    await setOwnTenantValue(request, key, before.value);
    return;
  }
  const now = await ownTenantValue(request, key);
  if (now !== null) {
    const result = await call(request, admin, 'DELETE', `/api/admin/setting-values/${now.id}`);
    expect([204, 404], show(result)).toContain(result.status);
  }
}

export function metaOf(result: ApiResult): Record<string, unknown> {
  const errors = Array.isArray(result.body.errors) ? result.body.errors : [];
  const first = errors.length > 0 && isRecord(errors[0]) ? errors[0] : {};
  return isRecord(first.meta) ? first.meta : {};
}
