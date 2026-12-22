/**
 * P8.27 R13, R27: each inbox write (a send, a collapse, an `inbox-reads` mark) is a record event
 * on `notifications`, delivered only to the recipient's sockets: the owner's socket gets the
 * `CREATED` frame and an admin's socket on the same collection gets none (the hub's owner gate).
 *
 * Status (2026-12-21): written with the slice, typechecked, not run. Needs an `inapp` template of
 * the tenant (`INAPP_TEMPLATE_KEY`) and `MEMBER_USER_ID`; it skips without them.
 */
import { expect, test } from '@playwright/test';
import { tenantA } from '../support/events';
import { Socket } from '../support/realtime';
import { call, member } from '../support/settings';
import { forSlice } from '../support/slices';

const TEMPLATE = process.env.INAPP_TEMPLATE_KEY;
const MEMBER_USER_ID = process.env.MEMBER_USER_ID;
const QUIET_MS = 1_500;

test.use({ trace: 'off' });

test.describe('P8.27 inbox realtime', forSlice('p8/27'), () => {
  test('only the recipient hears the row they received (R13, R27)', async ({ request }) => {
    test.skip(!TEMPLATE || !MEMBER_USER_ID || !member.token, 'INAPP_TEMPLATE_KEY, MEMBER_USER_ID and a member token name a template and the member');
    const owner = await Socket.subscribed(member.base, member.token as string, 'notifications');
    const other = await Socket.subscribed(tenantA.base, tenantA.token, 'notifications');
    try {
      const sent = await call(request, tenantA, 'POST', '/api/notify/notifications', {
        data: {
          type: 'notifications-send',
          attributes: { templateKey: TEMPLATE, params: { id: 'x' } },
          relationships: { recipient: { data: { type: 'users', id: MEMBER_USER_ID } } },
        },
      });
      expect(sent.status, JSON.stringify(sent.body)).toBeLessThan(300);
      const heard = await owner.next('the owner hears CREATED', (m) => m.collection === 'notifications' && m.changeType === 'CREATED');
      expect(Object.keys(heard).sort()).toEqual(['changeType', 'collection', 'recordId', 'timestamp', 'type']);
      await new Promise((resolve) => setTimeout(resolve, QUIET_MS));
      expect(other.received((m) => m.collection === 'notifications')).toEqual([]);
    } finally {
      owner.close();
      other.close();
    }
  });
});
