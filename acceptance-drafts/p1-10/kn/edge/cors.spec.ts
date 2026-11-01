/**
 * P1.10 — CORS on Kelta Next (spec: kn-dev/specs/p1/10-edge.md, Responses → CORS, R13, R14,
 * C14, C26).
 *
 * Kelta Next suite for kn-acceptance `kn/edge/`. Needs CORS_ORIGIN, an origin the stack's
 * `edge.cors.allowed-origin-patterns` allows for tenant A. The disallowed origin is under
 * `.invalid` (RFC 2606), which no pattern may match. That a tenant value replaces the platform
 * value is a kn-edge unit test (it needs a settings write).
 * Status: not yet run. Environment: see ../../support.ts.
 */
import { test, expect } from '@playwright/test';
import { WAITS, admin, anonymous, errorsOf, expectEdgeError, need, optional, send, show, type Reply } from '../../support';

const DISALLOWED = 'https://acc-p110.invalid';

function allowedOrigin(): string {
  return need(optional('CORS_ORIGIN'), WAITS.cors);
}

function expectCors(reply: Reply, origin: string): void {
  expect(reply.headers['access-control-allow-origin'], show(reply)).toBe(origin);
  expect(reply.headers['access-control-allow-credentials'], show(reply)).toBe('true');
  expect((reply.headers.vary ?? '').toLowerCase(), show(reply)).toContain('origin');
}

test.describe('CORS', () => {
  test('a preflight needs no credential and is not forwarded', async ({ request }) => {
    // spec R14: answered by the edge with 204 before any credential is read
    const origin = allowedOrigin();
    const reply = await send(request, anonymous, 'OPTIONS', '/api/collections/x', {
      headers: {
        Origin: origin,
        'Access-Control-Request-Method': 'PATCH',
        'Access-Control-Request-Headers': 'authorization, content-type, if-match',
      },
    });
    expect(reply.status, show(reply)).toBe(204);
    expect(reply.text).toBe('');
    expectCors(reply, origin);
    expect(reply.headers['access-control-allow-methods'] ?? '', show(reply)).toContain('PATCH');
    const allowed = (reply.headers['access-control-allow-headers'] ?? '').toLowerCase();
    for (const name of ['authorization', 'content-type', 'if-match']) {
      expect(allowed, show(reply)).toContain(name);
    }
    expect(reply.headers['access-control-max-age'], show(reply)).toBe('3600');
  });

  test('an allowed origin gets credentials and exposed headers', async ({ request }) => {
    const origin = allowedOrigin();
    const reply = await send(request, admin, 'GET', '/api/collections', { headers: { Origin: origin } });
    expect(reply.status, show(reply)).toBe(200);
    expectCors(reply, origin);
    expect(reply.headers['access-control-expose-headers'] ?? '', show(reply)).not.toBe('');
  });

  test('X-Request-Id and ETag are exposed', async ({ request }) => {
    // spec C14
    const origin = allowedOrigin();
    const reply = await send(request, admin, 'GET', '/api/collections', { headers: { Origin: origin } });
    const exposed = (reply.headers['access-control-expose-headers'] ?? '').toLowerCase();
    expect(exposed, show(reply)).toContain('x-request-id');
    expect(exposed, show(reply)).toContain('etag');
  });

  test('errors carry CORS headers', async ({ request }) => {
    const origin = allowedOrigin();
    const edge = await send(request, anonymous, 'GET', '/api/collections', { headers: { Origin: origin } });
    expect(edge.status).toBe(401);
    expectCors(edge, origin);
    const core = await send(request, admin, 'GET', '/api/acc_p110_no_such_collection', { headers: { Origin: origin } });
    expect(core.status).toBe(404);
    expectCors(core, origin);
  });

  test('a disallowed origin is 403', async ({ request }) => {
    const preflight = await send(request, anonymous, 'OPTIONS', '/api/collections', {
      headers: { Origin: DISALLOWED, 'Access-Control-Request-Method': 'GET' },
    });
    expectEdgeError(preflight, 403, 'FORBIDDEN', 'Invalid CORS request');
    expect(preflight.headers['access-control-allow-origin'], show(preflight)).toBeUndefined();

    const actual = await send(request, admin, 'GET', '/api/collections', { headers: { Origin: DISALLOWED } });
    expectEdgeError(actual, 403, 'FORBIDDEN', 'Invalid CORS request');
  });

  test("identity routes get kn-identity's CORS, not the edge's", async ({ request }) => {
    // spec C26: the edge passes OPTIONS and Origin through on `cors: upstream` routes, so the
    // answer is never the edge's CORS refusal and carries no edge CORS header
    const issuer = need(optional('OIDC_ISSUER'), WAITS.issuer);
    const identity = { label: 'tenant A issuer', base: issuer.replace(/\/+$/, ''), token: null };
    const reply = await send(request, identity, 'OPTIONS', '/oauth2/token', {
      headers: { Origin: DISALLOWED, 'Access-Control-Request-Method': 'POST' },
    });
    const edgeRefusal = errorsOf(reply).some((error) => error.code === 'FORBIDDEN' && error.detail === 'Invalid CORS request');
    expect(edgeRefusal, show(reply)).toBe(false);
    expect(reply.headers['access-control-allow-origin'], show(reply)).toBeUndefined();
  });
});
