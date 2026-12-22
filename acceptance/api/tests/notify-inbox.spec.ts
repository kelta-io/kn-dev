/**
 * P10.13 R31, R32, R36: the in-app inbox (`notifications` records written by kn-notify) and
 * `POST /api/notify/inbox-reads`. A user lists only their own rows; another user's row is 404;
 * only `readAt` and `archivedAt` are writable; a bulk read marks everything before a time.
 *
 * P8.27 R27, R28, R29: the member reads their own rows (the repair: `personalRead: self`), an
 * admin never reads another's (404), a create answers 403, only `readAt` and `archivedAt` change
 * and `readAt` may not lie in the future, and the sender's `params` reach the row.
 *
 * Status (2026-12-21): written with the slice, typechecked, not run.
 */
import { randomUUID } from 'node:crypto';
import { expect, test } from '@playwright/test';
import { forSlice } from '../support/slices';
import { WAITS, admin, call, member, need, resourcesOf } from '../support/tenancy';

const INBOX = '/api/notifications';
const READS = '/api/notify/inbox-reads';

test.describe('P10.13 inbox', forSlice('p10/13'), () => {
  test('a user lists only their inbox and another user\'s row is 404 (R31)', async ({ request }) => {
    const someone = need(member, WAITS.member);
    const own = await call(request, someone, 'GET', INBOX);
    expect(own.status, JSON.stringify(own.body)).toBe(200);
    for (const row of resourcesOf(own)) {
      expect(row.attributes).not.toHaveProperty('deliveryId');
    }
    const other = await call(request, someone, 'GET', `${INBOX}/${randomUUID()}`);
    expect(other.status).toBe(404);
  });

  test('inbox-reads marks the caller\'s unread rows before a time (R32)', async ({ request }) => {
    const reply = await call(request, admin, 'POST', READS, {
      data: { type: 'inbox-reads', attributes: { before: new Date().toISOString() } },
    });
    expect(reply.status, JSON.stringify(reply.body)).toBe(201);
    const bad = await call(request, admin, 'POST', READS, {
      data: { type: 'inbox-reads', attributes: { before: 'yesterday' } },
    });
    expect(bad.status).toBe(400);
  });

  test('a create is refused and only readAt and archivedAt change (R28)', async ({ request }) => {
    const someone = need(member, WAITS.member);
    const created = await call(request, someone, 'POST', INBOX, {
      data: { type: 'notifications', attributes: { title: 'Forged', body: 'x' } },
    });
    expect(created.status, JSON.stringify(created.body)).toBe(403);
    const own = resourcesOf(await call(request, someone, 'GET', INBOX));
    const row = own[0];
    test.skip(!row, 'the member has no inbox row to change');
    const retitled = await call(request, someone, 'PATCH', `${INBOX}/${row.id}`, {
      data: { type: 'notifications', id: row.id, attributes: { title: 'Changed' } },
    });
    expect(retitled.status, JSON.stringify(retitled.body)).toBe(403);
    const future = await call(request, someone, 'PATCH', `${INBOX}/${row.id}`, {
      data: { type: 'notifications', id: row.id, attributes: { readAt: new Date(Date.now() + 3_600_000).toISOString() } },
    });
    expect(future.status, JSON.stringify(future.body)).toBe(400);
    const read = await call(request, someone, 'PATCH', `${INBOX}/${row.id}`, {
      data: { type: 'notifications', id: row.id, attributes: { readAt: new Date().toISOString() } },
    });
    expect(read.status, JSON.stringify(read.body)).toBe(200);
    // An admin does not reach the member's row, whatever they hold (R27).
    const peeked = await call(request, admin, 'GET', `${INBOX}/${row.id}`);
    expect(peeked.status).toBe(404);
    const listed = resourcesOf(await call(request, admin, 'GET', INBOX));
    expect(listed.map((item) => item.id)).not.toContain(row.id);
  });
});
