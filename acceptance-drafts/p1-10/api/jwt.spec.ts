/**
 * P1.10 — access-token authentication at the edge (spec: kn-dev/specs/p1/10-edge.md, R3–R5).
 *
 * `@contract`: every case must pass on today's Kelta first, then on Kelta Next. Bodies differ on
 * purpose (spec C5): today a broken signature answers `401` with an empty body, Kelta Next with
 * the envelope. So the broken-signature case checks only the status; the other two cases check
 * the status and the envelope's code, which both stacks send. (review 2026-11-01, finding 31) The
 * expired-token case checks the status only, for the same reason; it needs EXPIRED_TOKEN on each
 * stack.
 * Status: not yet run. Environment: see ../support.ts.
 */
import { test, expect } from '@playwright/test';
import { WAITS, admin, anonymous, breakSignature, decodeJwt, errorsOf, need, optional, send, show, withToken } from '../support';

test.describe('access tokens', () => {
  test('no Authorization header is 401 UNAUTHORIZED', { tag: '@contract' }, async ({ request }) => {
    // spec R3
    const reply = await send(request, anonymous, 'GET', '/api/collections');
    expect(reply.status, show(reply)).toBe(401);
    const error = errorsOf(reply)[0];
    expect(error?.code, show(reply)).toBe('UNAUTHORIZED');
    expect(error?.detail, show(reply)).toBe('Missing Authorization header');
    expect(error?.meta?.path, show(reply)).toBe('/api/collections');
  });

  test('a non-Bearer scheme is 401 UNAUTHORIZED', { tag: '@contract' }, async ({ request }) => {
    // spec R4
    const reply = await send(request, anonymous, 'GET', '/api/collections', {
      headers: { Authorization: `Basic ${Buffer.from('user:password').toString('base64')}` },
    });
    expect(reply.status, show(reply)).toBe(401);
    expect(errorsOf(reply)[0]?.code, show(reply)).toBe('UNAUTHORIZED');
  });

  test('a token with a broken signature is 401', { tag: '@contract' }, async ({ request }) => {
    // spec R5: the header and claims are the admin's; only the signature is wrong
    const reply = await send(request, withToken(admin, breakSignature(admin.token ?? '')), 'GET', '/api/collections');
    expect(reply.status, show(reply)).toBe(401);
    expect(reply.body.data, show(reply)).toBeUndefined();
    // The real token still works, so the refusal was the signature.
    expect((await send(request, admin, 'GET', '/api/collections')).status).toBe(200);
  });

  test('an expired token is 401', { tag: '@contract' }, async ({ request }) => {
    // spec R5 check 8 (review 2026-11-01, finding 31): a once-valid token of tenant A, expired
    // for more than the clock skew; passes on today's Kelta
    const expired = need(optional('EXPIRED_TOKEN'), WAITS.expired);
    expect(Number(decodeJwt(expired).claims.exp) * 1000).toBeLessThan(Date.now() - 120_000);
    const reply = await send(request, withToken(admin, expired, 'expired'), 'GET', '/api/collections');
    expect(reply.status, show(reply)).toBe(401);
    expect(reply.body.data, show(reply)).toBeUndefined();
  });
});
