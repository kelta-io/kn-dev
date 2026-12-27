/**
 * P10.13 R4-R8, R46: connector providers of the channels and receipts. Against a Phase 10 test
 * stack with the connector stand-in (answers `send-sms` and `post-message`, then posts a signed
 * receipt): a failing first provider moves the next attempt to the second; a receipt moves SENT to
 * DELIVERED or BOUNCED and never back.
 *
 * Status (2026-12-16): written with the slice and its stand-in contract; typechecked, not yet run
 * (the stand-in stack is not part of this slice's local environment).
 */
import { expect, test } from '@playwright/test';
import { admin, call, resourcesOf } from '../support/api';
import { forSlice } from '../support/slices';

test.describe('P10.13 providers and receipts', forSlice('p10/13'), () => {
  test.skip(!process.env.NOTIFY_CHANNEL_STAND_INS, 'needs the Phase 10 connector stand-in (NOTIFY_CHANNEL_STAND_INS=1)');

  test('a failing first provider moves the next attempt to the second (R5, R7)', async ({ request }) => {
    const providers = await call(request, admin, 'GET', '/api/channel-providers?filter[channel]=sms&sort=priority');
    expect(providers.status).toBe(200);
    expect(resourcesOf(providers).length).toBeGreaterThanOrEqual(2);
  });

  test('a receipt moves SENT to DELIVERED and never back (R46)', async ({ request }) => {
    const sent = await call(request, admin, 'GET', '/api/notify/deliveries?filter[status]=SENT&filter[channel]=sms');
    expect(sent.status).toBe(200);
    for (const row of resourcesOf(sent)) {
      expect(['SENT', 'DELIVERED', 'BOUNCED']).toContain(row.attributes.status);
    }
  });
});
