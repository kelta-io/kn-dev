/**
 * P1.10 — the route check on Kelta Next (spec: kn-dev/specs/p1/10-edge.md, Route check, R8, C11).
 *
 * Kelta Next only. Every core API route needs `API_ACCESS` for a signed-in caller; the edge answers
 * `403` before core. The portal rule (R9) is a kn-edge unit test: Phase 1 has no portal sign-in.
 * Status: not yet run; every case waits for 06 / 08 / 09a / 10 (gateOnEdgeSlices). Environment: see
 * ../support/edge.ts.
 */
import { test, expect } from '@playwright/test';
import { WAITS, anonymous, expectEdgeError, gateOnEdgeSlices, need, noApiAccess, send, show } from '../support/edge';

gateOnEdgeSlices();

const DENIED = 'Insufficient permissions: API_ACCESS required';

test.describe('route check', () => {
  test('a user without API_ACCESS gets 403 on every core route', async ({ request }) => {
    const client = need(noApiAccess, WAITS.noApiAccess);
    for (const path of ['/api/collections', '/api/users', '/api/me/identity', '/api/admin/tenants', '/api/tenants']) {
      const reply = await send(request, client, 'GET', path);
      expectEdgeError(reply, 403, 'FORBIDDEN', DENIED);
    }
    // A write is refused the same way, before core reads the body.
    const write = await send(request, client, 'POST', '/api/users', { body: '{"data":' });
    expectEdgeError(write, 403, 'FORBIDDEN', DENIED);
  });

  test('the anonymous tenant view has no route check', async ({ request }) => {
    // spec Route registry → Sources: the anonymous tenant view is `optional`; without a
    // credential there is no principal and no check (spec 06 R8)
    const reply = await send(request, anonymous, 'GET', '/api/tenants');
    expect(reply.status, show(reply)).toBe(200);
  });
});
