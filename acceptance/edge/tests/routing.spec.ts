/**
 * P1.10 — routing on Kelta Next (spec: kn-dev/specs/p1/10-edge.md, Route registry contract, R15,
 * R18, R21, C4, C21, C23).
 *
 * Kelta Next only. Unknown paths, internal APIs and services' actuators never reach a service. Spec
 * 06's `caller-identity.spec.ts › the edge never routes the internal API` covers `/internal/**`;
 * this file adds the rest. The dot-segment cases use `sendRaw`: the Playwright client would remove
 * the segments before sending. (review 2026-11-01, finding 3) Every ambiguous path answers `400`
 * `INVALID_PATH` with one detail; (finding 14) a first segment `internal` or `actuator` after the
 * slug is `404` on every base, the issuer's included. (2026-11-01 acceptance run) The heads Pingora
 * refuses before any edge filter (an absolute-form authority that differs from `Host`, a head it
 * cannot parse or validate, `CONNECT`) still get the edge's envelope, never `Server: Pingora`
 * (`expectEdgeError` checks every edge error for a `Server` header); `sendBytes` writes them raw.
 * Status: not yet run; every case waits for 06 / 08 / 09a / 10 (gateOnEdgeSlices). Environment:
 * see ../support/edge.ts.
 */
import { test, expect } from '@playwright/test';
import {
  ALLOW_MUTATION,
  WAITS,
  admin,
  anonymous,
  edgeRoot,
  eventually,
  expectEdgeError,
  gateOnEdgeSlices,
  hostOf,
  need,
  optional,
  pathOf,
  platform,
  send,
  sendBytes,
  sendRaw,
  show,
} from '../support/edge';
import { forSlice } from '../support/slices';

gateOnEdgeSlices();

const NOT_CANONICAL = 'The request path is not in canonical form';

test.describe('routing', () => {
  test('robots.txt answers as today', async ({ request }) => {
    // spec R15 ((spec 11 review 2026-11-01, X20) only robots.txt is kept)
    const robots = await send(request, edgeRoot, 'GET', '/robots.txt');
    expect(robots.status, show(robots)).toBe(200);
    expect(robots.headers['content-type'] ?? '').toMatch(/^text\/plain/);
    expect(robots.text).toBe('User-agent: *\nDisallow: /');
  });

  test('/ is the shell, or 503 without one', async ({ request }) => {
    // spec R15, C22 ((spec 11 review 2026-11-01, X20) `/` is the shell's workspace chooser; the
    // kn-shell upstream is optional, and without KN_SHELL_URL its routes answer 503)
    const root = await send(request, edgeRoot, 'GET', '/');
    if (root.status === 503) {
      expectEdgeError(root, 503, 'SERVICE_UNAVAILABLE');
    } else {
      expect(root.status, show(root)).toBe(200);
      expect(root.headers['content-type'] ?? '').toMatch(/^text\/html/);
    }
    // Never today's JSON root document.
    expect(Object.keys(root.body), show(root)).not.toEqual(expect.arrayContaining(['service', 'docs']));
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
      // (review 2026-11-01, finding 3) path hygiene runs before routing: 400, never 404 or 200
      const dotted = await sendRaw(client, 'GET', '/api/../internal/tenants');
      expectEdgeError(dotted, 400, 'INVALID_PATH', NOT_CANONICAL);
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
      expectEdgeError(reply, 400, 'INVALID_PATH', NOT_CANONICAL);
    }
  });

  test('an ambiguous path is 400 INVALID_PATH', async () => {
    // spec R21, Matching 6 (review 2026-11-01, finding 3): refused, never decoded
    const paths = [
      '/%61pi/collections', // an encoded unreserved character is not read as `api`
      '/api/%63ollections',
      '/api/collections/%7Ex',
      '/api//collections', // an empty segment
      '/api/collections;jsessionid=x', // matrix parameters
      '/api/collections\\x', // a raw backslash
      '/api/collections/%00', // encoded control characters
      '/api/collections/%1f',
      '/api/collections/%7F',
    ];
    for (const path of paths) {
      const reply = await sendRaw(admin, 'GET', path);
      expectEdgeError(reply, 400, 'INVALID_PATH', NOT_CANONICAL);
    }
    // `%2F` stays inside one segment: no route has that literal, so 404, not 400. (spec 11 review
    // 2026-11-01, X20) Every GET under a tenant is a shell page, so the shell answers it; a POST
    // reaches no route and is never core's collections route either.
    const slash = await sendRaw(admin, 'POST', '/api%2Fcollections');
    expectEdgeError(slash, 405, 'METHOD_NOT_ALLOWED');
    const rootSlash = await sendRaw(edgeRoot, 'GET', '/ui%2Fshell/x');
    expect(rootSlash.status, show(rootSlash)).toBe(404);
  });

  test('an absolute-form target is 400', async () => {
    // spec Matching 6 (review 2026-11-01, finding 3): only origin-form targets, so an authority in
    // the target can never differ from Host
    const base = new URL(admin.base);
    const pathname = base.pathname.replace(/\/+$/, '');
    for (const authority of [base.origin, 'http://acc-p110.invalid']) {
      const reply = await sendRaw(admin, 'GET', '', { rawTarget: `${authority}${pathname}/api/collections` });
      expectEdgeError(reply, 400, 'INVALID_PATH', NOT_CANONICAL);
    }
  });

  test('a head the edge cannot parse or validate is 400 BAD_REQUEST', async () => {
    // spec Responses → Edge errors, Limits → Framing (2026-11-01 acceptance run): Pingora refuses
    // these before any edge filter; the answer is still the edge's envelope, and the connection
    // closes
    const target = `${pathOf(admin)}/api/collections`;
    const host = hostOf(admin);
    const heads: [string, string][] = [
      ['two Host headers', `GET ${target} HTTP/1.1\r\nHost: ${host}\r\nHost: acc-p110.invalid\r\n\r\n`],
      ['a header line without a colon', `GET ${target} HTTP/1.1\r\nHost: ${host}\r\nacc-p110 no colon\r\n\r\n`],
      [
        'Content-Length with Transfer-Encoding',
        `POST ${target} HTTP/1.1\r\nHost: ${host}\r\nContent-Length: 5\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n`,
      ],
    ];
    for (const [label, head] of heads) {
      const reply = await sendBytes(admin, Buffer.from(head, 'latin1'));
      expectEdgeError(reply, 400, 'BAD_REQUEST', 'The request is malformed');
      expect(reply.headers.connection, `${label}: ${show(reply)}`).toBe('close');
    }
  });

  test('CONNECT is 405 METHOD_NOT_ALLOWED', async () => {
    // spec Responses → Edge errors (2026-11-01 acceptance run): the edge never tunnels; the 405 is
    // its envelope, not Pingora's bare answer
    const head = 'CONNECT acc-p110.invalid:443 HTTP/1.1\r\nHost: acc-p110.invalid:443\r\n\r\n';
    const reply = await sendBytes(admin, Buffer.from(head, 'latin1'));
    expectEdgeError(reply, 405, 'METHOD_NOT_ALLOWED', 'Method CONNECT is not allowed');
    expect(reply.headers.connection, show(reply)).toBe('close');
  });

  test('internal and actuator under the issuer are 404', async ({ request }) => {
    // spec Matching 3a, C23 (review 2026-11-01, finding 14): kn-identity's `/{slug}/**` never
    // reaches an upstream's internal API or actuator
    const issuer = need(optional('OIDC_ISSUER'), WAITS.issuer).replace(/\/+$/, '');
    for (const token of [null, admin.token]) {
      const client = { label: token === null ? 'issuer, anonymous' : 'issuer, admin token', base: issuer, token };
      for (const path of ['/internal/jwks', '/internal/tenants', '/actuator/health', '/actuator/metrics']) {
        const reply = await send(request, client, 'GET', path);
        expectEdgeError(reply, 404, 'NOT_FOUND');
      }
    }
  });

  test('TRACE is 405', async () => {
    const reply = await sendRaw(admin, 'TRACE', '/api/collections');
    expectEdgeError(reply, 405, 'METHOD_NOT_ALLOWED', 'Method TRACE is not allowed');
  });
});

/**
 * P2.13 — `/robots.txt` is the platform setting `edge.robots-txt` (spec:
 * kn-dev/specs/p2/13-edge-identity-knobs.md, R2). Writes a platform value, so it needs
 * PLATFORM_BASE_URL, PLATFORM_TOKEN and ALLOW_MUTATION=1, and puts back what was there.
 */
test.describe('P2.13 robots.txt', forSlice('p2/13'), () => {
  test('robots.txt answers edge.robots-txt', async ({ request }) => {
    const operator = need(platform, 'needs PLATFORM_BASE_URL and PLATFORM_TOKEN: a platform admin');
    test.skip(!ALLOW_MUTATION, 'writes a platform setting every tenant sees; set ALLOW_MUTATION=1 on a throwaway stack');
    const path = '/api/admin/settings/edge.robots-txt/platform';
    const before = await send(request, operator, 'GET', '/api/admin/settings/edge.robots-txt');
    expect(before.status, show(before)).toBe(200);
    const chain = ((before.body.data as Record<string, unknown>)?.attributes as Record<string, unknown>)?.chain;
    const stored = Array.isArray(chain)
      ? (chain as Array<Record<string, unknown>>).find((entry) => entry.scope === 'platform' && entry.set === true)
      : undefined;
    const body = `User-agent: *\nAllow: /\n# acc-p213-${Date.now()}`;
    const value = (v: unknown) => ({ data: { type: 'setting-values', attributes: { value: v } } });
    try {
      const put = await send(request, operator, 'PUT', path, { body: value(body), contentType: 'application/vnd.api+json' });
      expect(put.status, show(put)).toBe(200);
      await eventually('robots.txt follows the setting', async () => {
        const robots = await send(request, edgeRoot, 'GET', '/robots.txt');
        return robots.status === 200 && robots.text === body;
      });
      const robots = await send(request, edgeRoot, 'GET', '/robots.txt');
      expect(robots.headers['content-type'] ?? '').toMatch(/^text\/plain/);
    } finally {
      const restore =
        stored !== undefined
          ? await send(request, operator, 'PUT', path, { body: value(stored.value), contentType: 'application/vnd.api+json' })
          : await send(request, operator, 'DELETE', path);
      expect([200, 204], show(restore)).toContain(restore.status);
    }
  });
});
