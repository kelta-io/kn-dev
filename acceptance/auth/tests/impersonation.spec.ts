/**
 * P10/14 staff impersonation (specs/p10/14-upstream-oidc-broker.md §6 R38-R58), the checks that need
 * no signed-in staff user: the routes take only a user's code-flow token and answer no body to a
 * caller without one. The mint, the cap, the step-up and the cascade are kn-identity's DB tests
 * (`it::impersonation::*`). Kelta Next only.
 */
import { expect, test } from '@playwright/test';
import { forSlice } from '../support/slices';

const BASE = process.env.KN_ISSUER_BASE ?? process.env.BASE_URL ?? '';

test.describe('P10.14 impersonation', forSlice('p10/14'), () => {
  test('imp › opening one needs a signed-in caller', async ({ request }) => {
    test.skip(!BASE, 'no issuer base');
    const response = await request.post(`${BASE}/impersonations`, {
      headers: { 'content-type': 'application/vnd.api+json', accept: 'application/vnd.api+json' },
      data: JSON.stringify({ data: { type: 'impersonations', attributes: { reason: 'no caller at all' } } }),
    });
    expect(response.status()).toBe(401);
    expect(response.headers()['cache-control']).toContain('no-store');
  });

  test('imp › the list and the end need a signed-in caller too', async ({ request }) => {
    test.skip(!BASE, 'no issuer base');
    const list = await request.get(`${BASE}/impersonations`, { headers: { accept: 'application/vnd.api+json' } });
    expect(list.status()).toBe(401);
    const end = await request.delete(`${BASE}/impersonations/00000000-0000-7000-8000-000000000001`, {
      headers: { accept: 'application/vnd.api+json' },
    });
    expect(end.status()).toBe(401);
  });
});
