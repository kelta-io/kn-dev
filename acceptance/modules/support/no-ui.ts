/**
 * P4.16 — helpers for tests/no-ui-code.spec.ts (kn-dev spec p4/16: a module's UI is catalog views,
 * never code). Not a test file.
 *
 * A record to hang kn-files' attachments view on, tenant views and slot assignments made through
 * the ordinary config API, and the `view-node-<id>` test ids the view runtime gives each node
 * (kn-sdk-web `view-runtime/registry.tsx`: a part's own ids sit under its node's).
 */
import { withCollectionPrefix } from '../../support/wire';
import { randomBytes } from 'node:crypto';

import { expect, type APIRequestContext } from '@playwright/test';

import { grantOwnedRecordAccess, releaseOwnedRecordAccess, type FixtureCall, type FixtureSettle } from '../../support/owned-record-access';
import { admin, call, create, resourceOf, show, until, type Client } from './api';
import { sliceBuilt } from './slices';

export type Json = Record<string, unknown>;

/** The test id of a view node's part: `view-node-<id>` plus the part's suffix (`-table`, `-upload`, …). */
export function nodeId(id: string, part = ''): string {
  return `view-node-${id}${part}`;
}

/** A name in the tenant's own namespace (`tenant.acc-…`). */
export function tenantName(): string {
  return `tenant.acc-${randomBytes(5).toString('hex')}`;
}

/** What a case made, deleted in reverse order by `drop`. */
export class Made {
  private readonly paths: string[] = [];
  private readonly grants: string[] = [];

  add(path: string): void {
    this.paths.push(path);
  }

  grant(id: string | undefined): void {
    if (id !== undefined) this.grants.push(id);
  }

  async drop(request: APIRequestContext): Promise<void> {
    for (const id of this.grants.splice(0).reverse()) await releaseOwnedRecordAccess(fixtureCall(request, admin), settle, id);
    for (const path of this.paths.splice(0).reverse()) await call(request, admin, 'DELETE', path);
  }
}

/** `call` in the shape of the shared owned-record-access helpers. */
export function fixtureCall(request: APIRequestContext, client: Client): FixtureCall {
  return async (method, path, body) => {
    const result = await call(request, client, method, path, body);
    return { status: result.status, body: result.body };
  };
}

export const settle: FixtureSettle = async (description, check) => {
  const ok = await until(check, (value) => value, 30_000);
  if (!ok) throw new Error(`timed out: ${description}`);
};

/** A user collection with one `title` field and one record, made by tenant A's admin. */
export async function parentRecord(request: APIRequestContext, made: Made): Promise<{ collection: string; collectionId: string; record: string }> {
  const collection = `acc_${randomBytes(5).toString('hex')}`;
  const created = await withCollectionPrefix(collection, (idPrefix) => call(request, admin, 'POST', '/api/collection-definitions', {
    data: {
      type: 'collection-definitions',
      attributes: { name: collection, displayName: collection, idPrefix, displayField: 'title', fields: [{ name: 'title', displayName: 'Title', type: 'STRING' }] },
    },
  }));
  expect([200, 201], show(created)).toContain(created.status);
  // A `collection-definitions` resource is keyed by the collection's name; the `collections` row
  // has the id an object grant names.
  const row = await call(request, admin, 'GET', `/api/collections?filter[name]=${collection}`);
  expect(row.status, show(row)).toBe(200);
  const collectionId = String((row.body.data as Array<{ id: string }>)[0]?.id ?? '');
  expect(collectionId, show(row)).not.toBe('');
  made.add(`/api/collections/${collectionId}?confirmDestructive=true`);
  made.grant(await grantOwnedRecordAccess(fixtureCall(request, admin), settle, sliceBuilt('p2/14'),
    { id: collectionId, name: collection }, { canRead: true, canCreate: true }));
  const routed = await until(() => call(request, admin, 'GET', `/api/${collection}?page[size]=1`), (r) => r.status === 200, 30_000);
  expect(routed.status, show(routed)).toBe(200);
  const record = await call(request, admin, 'POST', `/api/${collection}`, { data: { type: collection, attributes: { title: 'parent' } } });
  expect(record.status, show(record)).toBe(201);
  return { collection, collectionId, record: resourceOf(record).id };
}

/** A `ui-slot-assignments` row placing kn-files' attachments view as a record tab of `collection`. */
export async function attachmentsTab(request: APIRequestContext, made: Made, collection: string, title: string): Promise<void> {
  const row = await create(request, admin, '/api/ui-slot-assignments', 'ui-slot-assignments', {
    name: tenantName(),
    active: true,
    slot: 'detail.tab',
    collection,
    title,
    target: { kind: 'view', ref: 'kn-files.attachments' },
  });
  expect(row.status, show(row)).toBe(201);
  made.add(`/api/ui-slot-assignments/${resourceOf(row).id}`);
}

/** A published `app` view of tenant A with `definition`; returns its name. */
export async function tenantView(request: APIRequestContext, made: Made, definition: Json): Promise<string> {
  const name = tenantName();
  const row = await create(request, admin, '/api/ui-views', 'ui-views', {
    name,
    displayName: 'Acceptance p4/16',
    active: true,
    published: true,
    area: 'app',
    definition,
  });
  expect(row.status, show(row)).toBe(201);
  made.add(`/api/ui-views/${resourceOf(row).id}`);
  return name;
}

/** A view definition (`view.v1`) of `nodes` and `sources`. */
export function definition(nodes: readonly Json[], sources: Json = {}): Json {
  return { schemaVersion: 1, state: {}, sources, actions: {}, nodes };
}

/** One component node. */
export function node(id: string, type: string, componentVersion: string, props: Json): Json {
  return { kind: 'component', id, type, componentVersion, props, slots: {}, events: {} };
}
