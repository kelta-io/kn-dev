/** Draft P2/33–35 fixtures. Each helper writes only rows the case owns; `Owned.drop` removes them. */
import type { APIRequestContext, Page } from '@playwright/test';
import { withCollectionPrefix } from '../../support/wire';
import { grantOwnedRecordAccess, releaseOwnedRecordAccess } from '../../support/owned-record-access';
import { api, attributes, definition, expect, object, required, resource, type Json } from './runtime';

const suffix = () => `${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;
/** A natural key in the `ui-routes.name` grammar; `tenant.` is the tenant-row prefix (p2/33 R18). */
export const key = () => `tenant.acc-${suffix()}`;
export const segment = () => `acc-${suffix()}`;
export const shellPath = (route: string) => `/${required('UI_TENANT_SLUG')}${route}`;

/** Rows a case made, removed newest first: an edge from a later row restricts an earlier one. */
export class Owned {
  private readonly rows: ({ collection: string; id: string } | { undo: () => Promise<void> })[] = [];
  constructor(private readonly request: APIRequestContext) {}
  add(collection: string, id: string): string { this.rows.push({ collection, id }); return id; }
  /** A step of the cleanup that is not a delete, such as clearing what names a later row. */
  undo(step: () => Promise<void>): void { this.rows.push({ undo: step }); }
  async drop(): Promise<void> {
    for (const row of this.rows.reverse()) {
      if ('undo' in row) {
        await row.undo();
        continue;
      }
      if (row.collection === 'profile-object-permissions') {
        await releaseOwnedRecordAccess(fixtureCall(this.request), settle, row.id);
        continue;
      }
      // A delete may drop a table, which takes longer than a read under the gate's load; a `503`
      // (a replica converging) deleted nothing and is sent again.
      const deadline = Date.now() + 30_000;
      let reply = await api(this.request, 'DELETE', `/api/${row.collection}/${row.id}`, undefined, { timeout: 30_000 });
      while (reply.status === 503 && Date.now() < deadline) {
        await new Promise((resolve) => setTimeout(resolve, 250));
        reply = await api(this.request, 'DELETE', `/api/${row.collection}/${row.id}`, undefined, { timeout: 30_000 });
      }
      expect([204, 404], `delete owned ${row.collection}: ${JSON.stringify(reply.body?.errors)}`).toContain(reply.status);
    }
  }
}

export type Reply = Awaited<ReturnType<typeof api>>;
export const write = (request: APIRequestContext, collection: string, values: Json, token?: string, timeout?: number) =>
  api(request, 'POST', `/api/${collection}`, { data: { type: collection, attributes: values } }, { token, timeout });
export const update = (request: APIRequestContext, collection: string, id: string, values: Json, etag?: string) =>
  api(request, 'PATCH', `/api/${collection}/${id}`, { data: { type: collection, id, attributes: values } },
    { headers: etag === undefined ? {} : { 'If-Match': etag } });

export function routeRow(path: string, target: Json, extra: Json = {}): Json {
  return { name: key(), path, area: 'app', chrome: 'app', title: 'Acceptance route', enabled: true, sortOrder: 0, target, ...extra };
}
export async function makeRoute(request: APIRequestContext, owned: Owned, row: Json): Promise<{ id: string; name: string; path: string }> {
  const reply = await write(request, 'ui-routes', row);
  expect(reply.status, `create owned route: ${JSON.stringify(reply.body.errors)}`).toBe(201);
  return { id: owned.add('ui-routes', String(resource(reply.body).id)), name: String(row.name), path: String(row.path) };
}
export async function makeView(request: APIRequestContext, owned: Owned, def = definition(), extra: Json = {}): Promise<{ id: string; name: string }> {
  const name = key();
  const reply = await write(request, 'ui-views', { name, displayName: 'Acceptance view', active: true, published: true, requiredPermission: null, definition: def, ...extra });
  expect(reply.status, `create owned view: ${JSON.stringify(reply.body.errors)}`).toBe(201);
  return { id: owned.add('ui-views', String(resource(reply.body).id)), name };
}
export async function makeSlot(request: APIRequestContext, owned: Owned, values: Json): Promise<{ id: string; name: string }> {
  const name = key();
  const reply = await write(request, 'ui-slot-assignments', { name, active: true, ...values });
  expect(reply.status, `create owned slot assignment: ${JSON.stringify(reply.body.errors)}`).toBe(201);
  return { id: owned.add('ui-slot-assignments', String(resource(reply.body).id)), name };
}

export async function manifest(request: APIRequestContext, token?: string): Promise<{ version: string; included: Json[] }> {
  // Right after a metadata write the manifest answers `503` while authorization converges (view
  // admission); a read is sent again until the converged answer, as a client would.
  const deadline = Date.now() + 30_000;
  let reply = await api(request, 'GET', '/api/ui/manifest', undefined, { token });
  while (reply.status === 503 && Date.now() < deadline) {
    await new Promise(resolve => setTimeout(resolve, 500));
    reply = await api(request, 'GET', '/api/ui/manifest', undefined, { token });
  }
  expect(reply.status).toBe(200);
  return { version: String(attributes(reply.body).version), included: Array.isArray(reply.body.included) ? reply.body.included.filter(object) : [] };
}
export const rowsOf = (document: { included: Json[] }, type: string): Json[] =>
  document.included.filter(item => item.type === type).map(item => item.attributes).filter(object);
export const routeNames = (document: { included: Json[] }): unknown[] => rowsOf(document, 'ui-routes').map(row => row.name);

/** The JSON:API error of `code`, wherever the reply lists it. */
export function errorOf(reply: Reply, code: string): Json | undefined {
  const errors = Array.isArray(reply.body.errors) ? reply.body.errors.filter(object) : [];
  return errors.find(error => error.code === code);
}
export function expectFieldError(reply: Reply, code: string, attribute: string): void {
  expect(reply.status, code).toBe(400);
  expect(errorOf(reply, code), code).toMatchObject({ source: { pointer: `/data/attributes/${attribute}` } });
}
export function expectViewDiagnostic(reply: Reply, diagnostic: string): void {
  expect(reply.status, diagnostic).toBe(422);
  expect(errorOf(reply, 'VIEW_INVALID'), diagnostic).toMatchObject({ meta: { diagnostic } });
}

/** A marker that a document reload would lose; proves a change arrived in place. */
export async function markDocument(page: Page): Promise<void> {
  await page.evaluate(() => { (window as unknown as Record<string, boolean>).__knNoReload = true; });
}
export async function expectNoReload(page: Page): Promise<void> {
  expect(await page.evaluate(() => (window as unknown as Record<string, boolean>).__knNoReload)).toBe(true);
}

/** Fixture writes that change a collection's schema: under gate load they can take longer than five seconds. */
const SCHEMA_WRITE_MS = 30_000;

/** An owned collection with one text field and one record: the record pages' fixture. */
export async function makeRecord(request: APIRequestContext, owned: Owned): Promise<{ collection: string; collectionId: string; fieldId: string; record: string }> {
  const collection = `acc_${suffix().replace('-', '_')}`;
  // Kn-dev spec p10/09 R7: `idPrefix` is required.
  const made = await withCollectionPrefix(collection, (idPrefix) =>
    write(request, 'collections', { name: collection, displayName: 'Acceptance records', idPrefix }, undefined, SCHEMA_WRITE_MS));
  expect(made.status, 'create owned collection').toBe(201);
  const id = String(resource(made.body).id);
  const field = await api(request, 'POST', '/api/fields', { data: { type: 'fields',
    attributes: { name: 'subject', displayName: 'Subject', fieldType: 'STRING', required: true },
    relationships: { collectionId: { data: { type: 'collections', id } } } } }, { timeout: SCHEMA_WRITE_MS });
  expect(field.status, 'create owned field').toBe(201);
  const row = await write(request, collection, { subject: 'Acceptance subject' }, undefined, SCHEMA_WRITE_MS);
  expect(row.status, 'create owned record').toBe(201);
  owned.add('collections', `${id}?confirmDestructive=true`);
  return { collection, collectionId: id, fieldId: String(resource(field.body).id), record: String(resource(row.body).id) };
}

/** Names the collection's records by the field `fieldId` (`makeRecord`'s is `subject`): without a display field a record has no title of its own. */
export async function displaySubject(request: APIRequestContext, fixture: { collectionId: string; fieldId: string }): Promise<void> {
  const reply = await api(request, 'PATCH', `/api/collections/${fixture.collectionId}`, { data: { type: 'collections', id: fixture.collectionId,
    attributes: {}, relationships: { displayFieldId: { data: { type: 'fields', id: fixture.fieldId } } } } }, { timeout: SCHEMA_WRITE_MS });
  expect(reply.status, JSON.stringify(reply.body)).toBe(200);
}

async function settle(description: string, check: () => Promise<boolean>): Promise<void> {
  const deadline = Date.now() + 30_000;
  while (Date.now() < deadline) {
    if (await check()) return;
    await new Promise(resolve => setTimeout(resolve, 200));
  }
  throw new Error(`${description} did not settle`);
}
const fixtureCall = (request: APIRequestContext, token?: string) =>
  (method: 'GET' | 'POST' | 'DELETE', route: string, body?: Json) => api(request, method, route, body, { token, timeout: 30_000 });

/**
 * Lets `MEMBER_TOKEN`'s profile read the owned collection of `makeRecord`, and do what else `access` asks (a new collection grants
 * no profile anything, spec p2/04), and waits until the member reads `record`.
 */
export async function grantMemberRead(request: APIRequestContext, owned: Owned,
  fixture: { collection: string; collectionId: string; record: string }, access: { canCreate?: boolean; canEdit?: boolean } = {}): Promise<void> {
  const member = required('MEMBER_TOKEN');
  const grant = await grantOwnedRecordAccess(fixtureCall(request), settle, true,
    { id: fixture.collectionId, name: fixture.collection }, { canRead: true, ...access }, fixtureCall(request, member));
  owned.add('profile-object-permissions', String(grant));
  await expect.poll(async () => (await api(request, 'GET', `/api/${fixture.collection}/${fixture.record}`, undefined, { token: member })).status,
    { message: 'the member reads the owned record', timeout: 15_000 }).toBe(200);
}

/** The natural key (`name`) of a profile, which `ui-slot-assignments.profile` holds (spec p2/34 R14). */
export async function profileName(request: APIRequestContext, id: string): Promise<string> {
  const reply = await api(request, 'GET', `/api/profiles/${encodeURIComponent(id)}`);
  expect(reply.status, 'read profile').toBe(200);
  return String(attributes(reply.body).name);
}
