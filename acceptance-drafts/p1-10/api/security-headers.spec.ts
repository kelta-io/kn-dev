/**
 * P1.10 — baseline security headers on API responses (spec: kn-dev/specs/p1/10-edge.md, R12, Q2).
 *
 * `@contract` pending spec Q2: the agent guide's rule 2 list does not name security headers, so
 * the tag holds only if Craig adds the five baseline headers to the contract. If not, this file
 * moves to `kn/edge/` unchanged. It checks a proxied `200` only: today's gateway sets the headers
 * in a filter that responses written earlier in the chain never reach (spec C13), and it checks
 * no CSP, which Kelta Next changes for API responses (spec C13).
 * Status: not yet run. Environment: see ../support.ts.
 */
import { test, expect } from '@playwright/test';
import { admin, send, show } from '../support';

test('API responses carry the baseline security headers', { tag: '@contract' }, async ({ request }) => {
  const reply = await send(request, admin, 'GET', '/api/me/identity');
  expect(reply.status, show(reply)).toBe(200);
  const headers = reply.headers;
  expect(headers['x-content-type-options'], JSON.stringify(headers)).toBe('nosniff');
  expect(headers['x-frame-options'], JSON.stringify(headers)).toBe('DENY');
  expect(headers['strict-transport-security'] ?? '', JSON.stringify(headers)).toMatch(/max-age=\d+/);
  expect(headers['referrer-policy'], JSON.stringify(headers)).toBe('strict-origin-when-cross-origin');
  expect(headers['cache-control'] ?? '', JSON.stringify(headers)).toContain('no-store');
});
