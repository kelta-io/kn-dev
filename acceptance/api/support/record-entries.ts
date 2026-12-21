/**
 * P8.25 — shared helpers of the record-entries suites (kn-dev spec specs/p8/25-record-notes-and-composer.md).
 * Not a test file. Every case takes `forSlice('p8/25')`.
 *
 * `member` (MEMBER_TOKEN, a Standard User) is the second caller; a case that needs one skips without it.
 */
import { expect, type APIRequestContext } from '@playwright/test';
import { createUserCollection, deleteCollection, tenantA, type UserCollection } from './collections';
import { call, errorsOf, identityOf, isRecord, member, resourceOf, resourcesOf, type ApiResult, type Client } from './tenancy';

export { call, errorsOf, identityOf, member, resourceOf, resourcesOf, tenantA, type ApiResult, type Client };

export const ENTRIES = '/api/record-entries';

export interface Parent {
  readonly collection: UserCollection;
  readonly recordId: string;
}

/** A user collection whose composer lists `composer`, one record in it. */
export async function parentWith(
  request: APIRequestContext,
  composer: readonly string[],
  access = { canRead: true, canCreate: true, canEdit: true, canDelete: true },
): Promise<Parent> {
  const collection = await createUserCollection(request, tenantA, [{ name: 'title', type: 'STRING' }], {}, { recordAccess: access });
  const set = await call(request, tenantA, 'PATCH', `/api/collections/${collection.id}`, {
    data: { type: 'collections', id: collection.id, attributes: { composer } },
  });
  expect(set.status, JSON.stringify(set.body)).toBe(200);
  const record = await call(request, tenantA, 'POST', `/api/${collection.name}`, {
    data: { type: collection.name, attributes: { title: 'Roof' } },
  });
  expect(record.status, JSON.stringify(record.body)).toBe(201);
  return { collection, recordId: resourceOf(record).id };
}

export function dropParent(request: APIRequestContext, parent: Parent | undefined): Promise<unknown> {
  return parent === undefined ? Promise.resolve() : deleteCollection(request, tenantA, parent.collection);
}

export function doc(text: string): Record<string, unknown> {
  return { type: 'doc', version: 1, children: [{ type: 'paragraph', children: [{ type: 'text', text }] }] };
}

/** The body of a create: `entryType` and the rest of `attributes`, the record and optional assignee. */
export function entryBody(parent: Parent, attributes: Record<string, unknown>, assignee?: string): Record<string, unknown> {
  const relationships: Record<string, unknown> = { record: { data: { type: parent.collection.name, id: parent.recordId } } };
  if (assignee !== undefined) relationships.assignee = { data: { type: 'users', id: assignee } };
  return { data: { type: 'record-entries', attributes, relationships } };
}

export function note(parent: Parent, text = 'Called'): Record<string, unknown> {
  return entryBody(parent, { entryType: 'note', body: doc(text) });
}

export function task(parent: Parent, attributes: Record<string, unknown> = {}, assignee?: string): Record<string, unknown> {
  return entryBody(parent, { entryType: 'task', title: 'Order tiles', ...attributes }, assignee);
}

export function createEntry(request: APIRequestContext, client: Client, body: Record<string, unknown>): Promise<ApiResult> {
  return call(request, client, 'POST', ENTRIES, body);
}

/** The two read shapes of R8. */
export function listFor(request: APIRequestContext, client: Client, parent: Parent): Promise<ApiResult> {
  const query = `filter[recordCollection]=${parent.collection.name}&filter[record]=${parent.recordId}`;
  return call(request, client, 'GET', `${ENTRIES}?${query}`);
}

export function myTasks(request: APIRequestContext, client: Client, userId: string, extra = ''): Promise<ApiResult> {
  return call(request, client, 'GET', `${ENTRIES}?filter[assignee][eq]=${userId}${extra}`);
}

export function codes(reply: ApiResult): string[] {
  return errorsOf(reply).map((e) => String(e.code));
}

export function metaOf(reply: ApiResult): Record<string, unknown> {
  const meta = reply.body.meta;
  return isRecord(meta) ? meta : {};
}

export async function ownId(request: APIRequestContext, client: Client): Promise<string> {
  return (await identityOf(request, client)).userId;
}

export { resourcesOf as rows };
