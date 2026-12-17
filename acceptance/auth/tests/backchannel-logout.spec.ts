/**
 * P10/14 back-channel logout (specs/p10/14-upstream-oidc-broker.md §6 R18-R27): the endpoint is
 * public, every failure answers one `400 invalid_request`, and a token that names nothing is a
 * success that changes nothing. Kelta Next only. The token checks are kn-identity tests.
 */
import { expect, test } from '@playwright/test';
import { forSlice } from '../support/slices';

const BASE = process.env.KN_ISSUER_BASE ?? process.env.BASE_URL ?? '';

test.describe('P10.14 back-channel logout', forSlice('p10/14'), () => {
  test('bcl › an unsigned token is one 400 invalid_request with no store', async ({ request }) => {
    test.skip(!BASE, 'no issuer base');
    const response = await request.post(`${BASE}/federation/backchannel-logout/none`, {
      form: { logout_token: 'a.b.c' },
    });
    expect(response.status()).toBe(400);
    expect(response.headers()['cache-control']).toContain('no-store');
    expect(await response.json()).toEqual({ error: 'invalid_request' });
  });

  test('bcl › a request without logout_token is the same 400', async ({ request }) => {
    test.skip(!BASE, 'no issuer base');
    const response = await request.post(`${BASE}/federation/backchannel-logout/none`, { form: {} });
    expect(response.status()).toBe(400);
    expect(await response.json()).toEqual({ error: 'invalid_request' });
  });
});
