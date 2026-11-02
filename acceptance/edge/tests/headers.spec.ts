/**
 * P1.10 — response-header profiles on Kelta Next (spec: kn-dev/specs/p1/10-edge.md, Responses →
 * Security headers, R12, C13).
 *
 * Kelta Next only. Checks the seeded profiles (`api`, `identity`); a stack with a changed
 * `edge.response-headers` value fails these cases on purpose. (review 2026-11-01, Q2 and finding
 * 22) Security headers are not external contract: the baseline case, drafted as
 * `api/security-headers.spec.ts` with the former `@contract` tag, moved here untagged. Status:
 * not yet run; every case waits for 06 / 08 / 09a / 10 (gateOnEdgeSlices). Environment: see
 * ../support/edge.ts.
 */
import { test, expect } from '@playwright/test';
import {
  WAITS,
  admin,
  anonymous,
  edgeRoot,
  gateOnEdgeSlices,
  need,
  optional,
  send,
  show,
  type Reply,
} from '../support/edge';

gateOnEdgeSlices();

const API_CSP = "default-src 'none'; frame-ancestors 'none'";

const API_PROFILE: Record<string, string> = {
  'x-content-type-options': 'nosniff',
  'x-frame-options': 'DENY',
  'strict-transport-security': 'max-age=31536000; includeSubDomains',
  'referrer-policy': 'strict-origin-when-cross-origin',
  'permissions-policy': 'camera=(), microphone=(), geolocation=()',
  'cache-control': 'no-store',
  pragma: 'no-cache',
  'content-security-policy': API_CSP,
};

function expectApiProfile(reply: Reply, label: string): void {
  for (const [name, value] of Object.entries(API_PROFILE)) {
    expect(reply.headers[name], `${label}: ${name} in ${JSON.stringify(reply.headers)}`).toBe(value);
  }
}

test.describe('response headers', () => {
  test('API responses carry the baseline security headers', async ({ request }) => {
    // spec R12 (moved from api/, untagged: Q2, finding 22): a proxied core `200`
    const reply = await send(request, admin, 'GET', '/api/me/identity');
    expect(reply.status, show(reply)).toBe(200);
    const headers = reply.headers;
    expect(headers['x-content-type-options'], JSON.stringify(headers)).toBe('nosniff');
    expect(headers['x-frame-options'], JSON.stringify(headers)).toBe('DENY');
    expect(headers['strict-transport-security'] ?? '', JSON.stringify(headers)).toMatch(/max-age=\d+/);
    expect(headers['referrer-policy'], JSON.stringify(headers)).toBe('strict-origin-when-cross-origin');
    expect(headers['cache-control'] ?? '', JSON.stringify(headers)).toContain('no-store');
  });

  test('edge errors carry the api profile', async ({ request }) => {
    expectApiProfile(await send(request, anonymous, 'GET', '/api/collections'), 'edge 401');
    expectApiProfile(await send(request, edgeRoot, 'GET', '/no-such-route'), 'edge 404');
    // (spec 11 review 2026-11-01, X20) `/` is the shell's, with the `shell` profile; a path under
    // a reserved root segment has no route
    expectApiProfile(await send(request, edgeRoot, 'GET', '/ui/no-such-route'), 'no route');
  });

  test('the api CSP is the API policy', async ({ request }) => {
    // spec C13: the profile replaces whatever core sends, on success and on error
    expectApiProfile(await send(request, admin, 'GET', '/api/collections'), 'core 200');
    expectApiProfile(await send(request, admin, 'GET', '/api/acc_p110_no_such_collection'), 'core 404');
  });

  test('identity routes keep their own CSP and Referrer-Policy', async ({ request }) => {
    // spec Security headers: the identity profile leaves CSP, Referrer-Policy and Cache-Control
    // to kn-identity (spec 09a)
    const issuer = need(optional('OIDC_ISSUER'), WAITS.issuer);
    const discovery = await request.get(`${issuer.replace(/\/+$/, '')}/.well-known/openid-configuration`, { failOnStatusCode: false });
    expect(discovery.status()).toBe(200);
    const headers = discovery.headers();
    expect(headers['x-content-type-options']).toBe('nosniff');
    expect(headers['strict-transport-security']).toBe(API_PROFILE['strict-transport-security']);
    expect(headers['content-security-policy']).not.toBe(API_CSP);
    expect(headers['referrer-policy']).not.toBe(API_PROFILE['referrer-policy']);
    // kn-identity's discovery is cacheable (spec 09a); the api profile would make it no-store.
    expect(headers['cache-control']).toBe('public, max-age=300');
  });
});
