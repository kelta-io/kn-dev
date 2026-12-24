/** Kn-dev spec p8/27 fixtures: an inbox row for the signed-in admin, and the collection's New-menu flag. */
import type { APIRequestContext } from '@playwright/test';
import { api, expect, object, resource } from './runtime';
import { memberToken } from './config';
import { enableComposer, type Fixture } from './entries';
import { Owned, grantMemberRead } from './routing';

/** The signed-in admin's own user id. */
export async function ownUserId(request: APIRequestContext): Promise<string> {
  const me = await api(request, 'GET', '/api/me');
  expect(me.status, JSON.stringify(me.body)).toBe(200);
  return String(resource(me.body).id);
}

/** Ticks or clears `inNewMenu` on a collection (p8/27 R10). */
export async function setInNewMenu(request: APIRequestContext, collectionId: string, on: boolean): Promise<void> {
  const reply = await api(request, 'PATCH', `/api/collections/${collectionId}`,
    { data: { type: 'collections', id: collectionId, attributes: { inNewMenu: on } } }, { timeout: 30_000 });
  expect(reply.status, JSON.stringify(reply.body)).toBe(200);
}

/**
 * Gives the admin one unread inbox row: the member assigns the admin a task, and core's seeded
 * assignment notice lands in the admin's inbox. Answers the row's id once it is there.
 */
export async function inboxRowForAdmin(request: APIRequestContext, owned: Owned, fixture: Fixture, title: string): Promise<string> {
  await enableComposer(request, fixture.collectionId, ['task']);
  // A task is written by who may edit its record (p8/25 R10).
  await grantMemberRead(request, owned, fixture, { canEdit: true });
  const assignee = { data: { type: 'users', id: await ownUserId(request) } };
  const made = await api(request, 'POST', '/api/record-entries', { data: { type: 'record-entries',
    attributes: { entryType: 'task', title },
    relationships: { assignee, record: { data: { type: fixture.collection, id: fixture.record } } } } },
    { token: memberToken() });
  expect(made.status, JSON.stringify(made.body)).toBe(201);
  let found = '';
  await expect.poll(async () => {
    const inbox = await api(request, 'GET', '/api/notifications?sort=-createdAt&page[size]=50');
    const rows = Array.isArray(inbox.body.data) ? inbox.body.data.filter(object) : [];
    found = String(rows.find((row) => JSON.stringify(row.attributes).includes(title))?.id ?? '');
    return found;
  }, { timeout: 60_000 }).not.toBe('');
  return found;
}
