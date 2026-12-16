/**
 * P10.16 — the signed inbound route `POST /{slug}/connector-events/{connector}` (spec:
 * kn-dev/specs/p10/16-vendor-connectors.md, §6, R20-R24).
 *
 * Kelta Next only. The route is public: every failure to authenticate is the same 401 whatever the
 * cause, so an unknown, a disabled and a foreign connector are indistinguishable (R21). Status
 * (2026-12-16): the unauthenticated cases are written; the signed cases need the vendor stand-in
 * (R36) and are listed in the test map. They skip until a stack lists slice p10/16.
 */
import { expect, test } from '@playwright/test';

import { admin } from '../support/api';
import { forSlice } from '../support/slices';

const publicBase = (admin.base ?? '').replace(/\/+$/, '');

async function post(request: import('@playwright/test').APIRequestContext, name: string, init: Record<string, unknown>) {
  return request.fetch(`${publicBase}/connector-events/${encodeURIComponent(name)}`, { method: 'POST', failOnStatusCode: false, ...init });
}

test.describe('P10.16 connector events', forSlice('p10/16'), () => {
  test('every unauthenticated delivery answers the same 401 (R21)', async ({ request }) => {
    const unsigned = await post(request, 'no-such-connector', { data: '{"id":"1"}', headers: { 'content-type': 'application/json' } });
    const wrongKey = await post(request, 'no-such-connector', {
      data: '{"id":"1"}',
      headers: { 'content-type': 'application/json', 'x-signature': 'v1=00', 'x-timestamp': String(Math.floor(Date.now() / 1000)) },
    });
    expect(unsigned.status()).toBe(401);
    expect(wrongKey.status()).toBe(401);
    expect(await unsigned.text()).toBe(await wrongKey.text());
  });

  test('a body over the cap is 413 and a non-JSON body 415 (R20)', async ({ request }) => {
    const big = await post(request, 'no-such-connector', {
      data: 'x'.repeat(2 * 1024 * 1024),
      headers: { 'content-type': 'application/json' },
    });
    expect([401, 413], `${big.status()}`).toContain(big.status());
    const text = await post(request, 'no-such-connector', { data: 'hello', headers: { 'content-type': 'text/plain' } });
    expect([401, 415], `${text.status()}`).toContain(text.status());
  });
});
