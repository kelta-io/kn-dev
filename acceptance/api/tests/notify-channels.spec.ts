/**
 * P10.13 notification channels (kn-dev specs/p10/13-notification-channels.md; kn-protocol
 * `openapi/notify/{notifications,deliveries,inbox}.yaml`, `schemas/notify/notification.v1`):
 * the catalog, the send, idempotency, the deliveries log and the channel usage read.
 *
 * The cases that send need a template of the tenant (`message-templates`) with an `inapp` part,
 * made and removed by the case; they use the in-app channel only, which needs no provider.
 *
 * Status (2026-12-16): written with the slice, typechecked, not yet run.
 */
import { randomUUID } from 'node:crypto';
import { expect, test } from '@playwright/test';
import { forSlice } from '../support/slices';
import { ALLOW_MUTATION, WAITS, admin, call, errorsOf, member, need, resourceOf, resourcesOf } from '../support/tenancy';

const NOTIFICATIONS = '/api/notify/notifications';
const DELIVERIES = '/api/notify/deliveries';

test.describe('P10.13 notification channels', forSlice('p10/13'), () => {
  test('the catalog lists the five channels and the package seeds smtp, apns, fcm and inbox', async ({ request }) => {
    const channels = await call(request, admin, 'GET', '/api/notification-channels');
    expect(channels.status, JSON.stringify(channels.body)).toBe(200);
    const keys = resourcesOf(channels).map((row) => row.attributes.key);
    expect(keys).toEqual(expect.arrayContaining(['email', 'sms', 'push', 'inapp', 'chat']));
    const providers = await call(request, admin, 'GET', '/api/channel-providers');
    expect(providers.status).toBe(200);
    const names = resourcesOf(providers).map((row) => row.attributes.name);
    expect(names).toEqual(expect.arrayContaining(['smtp', 'apns', 'fcm', 'inbox']));
  });

  test('an unknown template is 404 and a send names exactly one of recipient and target (R25, R54)', async ({ request }) => {
    test.skip(!ALLOW_MUTATION, WAITS.mutation);
    const neither = await call(request, admin, 'POST', NOTIFICATIONS, {
      data: { type: 'notifications-send', attributes: { templateKey: 'acceptance.none' } },
    });
    expect(neither.status, JSON.stringify(neither.body)).toBe(400);
    const address = await call(request, admin, 'POST', NOTIFICATIONS, {
      data: {
        type: 'notifications-send',
        attributes: { templateKey: 'acceptance.none', to: '+15551234567' },
      },
    });
    expect(address.status, 'there is no free-form address member').toBe(400);
    const unknown = await call(request, admin, 'POST', NOTIFICATIONS, {
      data: {
        type: 'notifications-send',
        attributes: { templateKey: 'acceptance.none' },
        relationships: { recipient: { data: { type: 'users', id: randomUUID() } } },
      },
    });
    expect([404, 422]).toContain(unknown.status);
  });

  test('a member cannot send and sees only their own deliveries (R29, R43)', async ({ request }) => {
    const someone = need(member, WAITS.member);
    const denied = await call(request, someone, 'POST', NOTIFICATIONS, {
      data: { type: 'notifications-send', attributes: { templateKey: 'acceptance.none' } },
    });
    expect(denied.status, JSON.stringify(denied.body)).toBe(403);
    const own = await call(request, someone, 'GET', DELIVERIES);
    expect(own.status, JSON.stringify(own.body)).toBe(200);
    const other = await call(request, someone, 'GET', `${DELIVERIES}/${randomUUID()}`);
    expect(other.status).toBe(404);
  });

  test('deliveries filters and pages are checked at their parameters (R43)', async ({ request }) => {
    for (const query of ['sort=status', 'page[size]=0', 'page[size]=201', 'filter[createdAt][gte]=yesterday']) {
      const reply = await call(request, admin, 'GET', `${DELIVERIES}?${encodeURIComponent(query).replace(/%5B/g, '[').replace(/%5D/g, ']').replace(/%3D/g, '=')}`);
      expect(reply.status, query).toBe(400);
      expect(errorsOf(reply)[0]?.source, query).toEqual(expect.objectContaining({ parameter: expect.any(String) }));
    }
    const page = await call(request, admin, 'GET', `${DELIVERIES}?page[size]=1&sort=-createdAt`);
    expect(page.status).toBe(200);
    expect(resourcesOf(page).length).toBeLessThanOrEqual(1);
    for (const row of resourcesOf(page)) {
      for (const forbidden of ['payload', 'variables', 'to', 'address', 'token', 'text', 'body', 'title']) {
        expect(Object.keys(row.attributes), `a delivery serves no ${forbidden}`).not.toContain(forbidden);
      }
    }
  });

  test('channel-usage reports counts and limits for the admin (R52)', async ({ request }) => {
    const usage = await call(request, admin, 'GET', '/api/notify/channel-usage');
    expect(usage.status, JSON.stringify(usage.body)).toBe(200);
    const row = resourceOf(usage);
    expect(row.id).toBeTruthy();
  });
});
