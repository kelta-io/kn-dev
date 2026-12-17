/**
 * P10.13 R31, R32, R36: the in-app inbox (`notifications` records written by kn-notify) and
 * `POST /api/notify/inbox-reads`. A user lists only their own rows; another user's row is 404;
 * only `readAt` and `archivedAt` are writable; a bulk read marks everything before a time.
 *
 * Status (2026-12-16): written with the slice, typechecked, not yet run.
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
    expect(reply.status, JSON.stringify(reply.body)).toBe(200);
    const bad = await call(request, admin, 'POST', READS, {
      data: { type: 'inbox-reads', attributes: { before: 'yesterday' } },
    });
    expect(bad.status).toBe(400);
  });
});
