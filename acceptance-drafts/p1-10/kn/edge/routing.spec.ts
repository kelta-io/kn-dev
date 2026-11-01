/**
 * P1.10 — routing on Kelta Next (spec: kn-dev/specs/p1/10-edge.md, Route registry contract,
 * R15, R18, C4, C21, C23).
 *
 * Kelta Next suite for kn-acceptance `kn/edge/`. Unknown paths, internal APIs and services'
 * actuators never reach a service. Spec 06's `caller-identity.spec.ts › the edge never routes
 * the internal API` covers `/internal/**`; this file adds the rest. The dot-segment cases use
 * `sendRaw`: the Playwright client would remove the segments before sending.
 * Status: not yet run. Environment: see ../../support.ts.
 */
import { test, expect } from '@playwright/test';
import { admin, anonymous, edgeRoot, expectEdgeError, send, sendRaw, show } from '../../support';

test.describe('routing', () => {
  test('root and robots.txt answer as today', async ({ request }) => {
    // spec R15
    const root = await send(request, edgeRoot, 'GET', '/');
    expect(root.status, show(root)).toBe(200);
    expect(root.headers['content-type'] ?? '').toMatch(/^application\/json/);
    expect(Object.keys(root.body).sort(), show(root)).toEqual(['docs', 'service']);

    const robots = await send(request, edgeRoot, 'GET', '/robots.txt');
    expect(robots.status, show(robots)).toBe(200);
    expect(robots.headers['content-type'] ?? '').toMatch(/^text\/plain/);
    expect(robots.text).toBe('User-agent: *\nDisallow: /');
  });

  test('only health and info are public under /actuator', async ({ request }) => {
    // spec R18; spec 01 R7, C13
    expect((await send(request, edgeRoot, 'GET', '/actuator/health/liveness')).status).toBe(200);
    expect((await send(request, edgeRoot, 'GET', '/actuator/info')).status).toBe(200);
    for (const path of ['/actuator/metrics', '/actuator/env', '/actuator/prometheus']) {
      expect((await send(request, edgeRoot, 'GET', path)).status, path).toBe(404);
    }
  });

  test("a service's actuator is not reachable under the slug", async ({ request }) => {
    // spec C23, Validation: no route after a slug may start with `actuator` or `internal`
    for (const client of [anonymous, admin]) {
      for (const path of ['/actuator/health', '/actuator/info', '/actuator/metrics', '/internal/tenants']) {
        const reply = await send(request, client, 'GET', path);
        expect(reply.status, `${client.label} ${path}: ${show(reply)}`).toBe(404);
      }
      const dotted = await sendRaw(client, 'GET', '/api/../internal/tenants');
      expect([400, 404], `${client.label}: ${show(dotted)}`).toContain(dotted.status);
    }
  });

  test('a slug-less /api path is 404 NOT_FOUND', async ({ request }) => {
    // spec C4: every API route is a tenant route
    const reply = await send(request, { ...edgeRoot, token: admin.token }, 'GET', '/api/collections');
    expectEdgeError(reply, 404, 'NOT_FOUND', 'No route for GET /api/collections');
  });

  test('a first segment that is not slug-shaped is 404', async ({ request }) => {
    for (const segment of ['Not_A_Slug', 'ab', 'x'.repeat(70)]) {
      const reply = await send(request, { ...edgeRoot, token: admin.token }, 'GET', `/${segment}/api/collections`);
      expectEdgeError(reply, 404, 'NOT_FOUND');
    }
  });

  test('a dot segment is 400 INVALID_PATH', async () => {
    // spec C21, pipeline step 5: raw or percent-encoded, in any position after the base
    for (const path of ['/api/../collections', '/api/./collections', '/api/%2e%2e/collections', '/api/%2E/collections', '/api/collections/%2e%2E', '/api/.%2e/x']) {
      const reply = await sendRaw(admin, 'GET', path);
      expectEdgeError(reply, 400, 'INVALID_PATH', 'The path contains a dot segment');
    }
  });

  test('TRACE is 405', async () => {
    const reply = await sendRaw(admin, 'TRACE', '/api/collections');
    expectEdgeError(reply, 405, 'METHOD_NOT_ALLOWED', 'Method TRACE is not allowed');
  });
});
