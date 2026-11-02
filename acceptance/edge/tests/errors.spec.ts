/**
 * P1.10 — the edge's own answers on Kelta Next (spec: kn-dev/specs/p1/10-edge.md, Responses → Edge
 * errors, Request id, R3, C5, C6, C12).
 *
 * Kelta Next only. Every edge error is spec 08's envelope with a reason-phrase title and `meta
 * {requestId, path}`; every response carries the edge's `X-Request-Id`. The 502, 503 and 504 rows
 * need a failing upstream: kn-edge integration tests (`proxy_it`) and
 * `acceptance/platform/edge-lifecycle.sh`. (review 2026-11-01) New rows: `400` `BAD_REQUEST` for a
 * `Connection` header nominating an edge header (finding 2, R10), and the CORS `403` (finding 16);
 * `INVALID_PATH` has one detail for every ambiguous path (finding 3). Status: not yet run; every
 * case waits for 06 / 08 / 09a / 10 (gateOnEdgeSlices). Environment: see ../support/edge.ts.
 */
import { test, expect } from '@playwright/test';
import {
  MAX_BODY_BYTES,
  UUID_V7_PATTERN,
  admin,
  anonymous,
  at,
  edgeRoot,
  expectEdgeError,
  gateOnEdgeSlices,
  send,
  sendRaw,
  show,
  unknownSlug,
  withToken,
  type Reply,
} from '../support/edge';
import { forSlice } from '../support/slices';

gateOnEdgeSlices();

test.describe('edge errors', () => {
  test('every edge error is the envelope with requestId', async ({ request }) => {
    // One case per row of the spec's Edge errors table that a client can reach.
    const cases: [string, () => Promise<Reply>, number, string, string][] = [
      // (review 2026-11-01, finding 3) every ambiguous path, dot segments included
      ['dot segment', () => sendRaw(admin, 'GET', '/api/%2e%2e/x'), 400, 'INVALID_PATH', 'Bad Request'],
      // (review 2026-11-01, finding 2) a Connection header that nominates a header the edge sets
      [
        'Connection nominates an edge header',
        () => sendRaw(admin, 'GET', '/api/collections', { headers: { Connection: 'Kn-Assertion' } }),
        400,
        'BAD_REQUEST',
        'Bad Request',
      ],
      ['no credential', () => send(request, anonymous, 'GET', '/api/collections'), 401, 'UNAUTHORIZED', 'Unauthorized'],
      [
        'other scheme',
        () => send(request, anonymous, 'GET', '/api/collections', { headers: { Authorization: 'Basic eDp5' } }),
        401,
        'UNAUTHORIZED',
        'Unauthorized',
      ],
      ['bad token', () => send(request, withToken(admin, 'abc.def.ghi'), 'GET', '/api/collections'), 401, 'UNAUTHORIZED', 'Unauthorized'],
      // (review 2026-11-01, finding 16) any origin no pattern allows; `.invalid` never matches
      [
        'disallowed origin',
        () => send(request, admin, 'GET', '/api/collections', { headers: { Origin: 'https://acc-p110.invalid' } }),
        403,
        'FORBIDDEN',
        'Forbidden',
      ],
      ['unknown tenant', () => send(request, at(unknownSlug()), 'GET', '/api/collections'), 404, 'TENANT_NOT_FOUND', 'Not Found'],
      // (spec 11 review 2026-11-01, X20) every GET under a tenant is a shell page: a path under a
      // reserved root segment has no route
      ['no route', () => send(request, edgeRoot, 'GET', '/ui/no-such-route'), 404, 'NOT_FOUND', 'Not Found'],
      ['TRACE', () => sendRaw(admin, 'TRACE', '/api/collections'), 405, 'METHOD_NOT_ALLOWED', 'Method Not Allowed'],
      [
        'body too large',
        // sendRaw: the edge answers before it reads the body and closes (support/edge.ts, `body`)
        () => sendRaw(admin, 'POST', '/api/collections', { body: Buffer.alloc(MAX_BODY_BYTES + 1, 0x20) }),
        413,
        'PAYLOAD_TOO_LARGE',
        'Payload Too Large',
      ],
      [
        'headers too large',
        () => send(request, admin, 'GET', '/api/collections', { headers: { 'X-Acc-Pad': 'a'.repeat(20_000) } }),
        431,
        'REQUEST_HEADERS_TOO_LARGE',
        'Request Header Fields Too Large',
      ],
    ];
    for (const [label, run, status, code, title] of cases) {
      const reply = await run();
      const error = expectEdgeError(reply, status, code);
      expect(error.title, `${label}: ${show(reply)}`).toBe(title);
      if (code === 'INVALID_PATH') {
        expect(error.detail, `${label}: ${show(reply)}`).toBe('The request path is not in canonical form');
      }
      if (code === 'BAD_REQUEST') {
        expect(error.detail, `${label}: ${show(reply)}`).toBe('The request is malformed');
      }
    }
  });

  test('401 envelope has the path after the slug', async ({ request }) => {
    // spec R3, Edge errors: meta.path as today's gateway reports it, without the query
    const reply = await send(request, anonymous, 'GET', '/api/collections?page[size]=1');
    const error = expectEdgeError(reply, 401, 'UNAUTHORIZED', 'Missing Authorization header');
    expect(error.meta?.path, show(reply)).toBe('/api/collections');
  });

  test('401 carries WWW-Authenticate', async ({ request }) => {
    // spec C6
    const none = await send(request, anonymous, 'GET', '/api/collections');
    expect(none.status).toBe(401);
    expect(none.headers['www-authenticate'] ?? '', show(none)).toMatch(/^Bearer\b/);
    expect(none.headers['www-authenticate'] ?? '').not.toContain('invalid_token');

    const bad = await send(request, withToken(admin, 'abc.def.ghi'), 'GET', '/api/collections');
    expect(bad.status).toBe(401);
    expect(bad.headers['www-authenticate'] ?? '', show(bad)).toMatch(/^Bearer\b/);
    expect(bad.headers['www-authenticate'] ?? '', show(bad)).toContain('error="invalid_token"');
  });

  test("X-Request-Id is a UUIDv7 and replaces the client's", async ({ request }) => {
    // spec C12, Request id
    const sent = 'client-chosen-id';
    for (const [label, reply] of [
      ['core 200', await send(request, admin, 'GET', '/api/collections', { headers: { 'X-Request-Id': sent } })],
      ['edge 401', await send(request, anonymous, 'GET', '/api/collections', { headers: { 'X-Request-Id': sent } })],
      ['core 404', await send(request, admin, 'GET', '/api/acc_p110_no_such_collection', { headers: { 'X-Request-Id': sent } })],
    ] as const) {
      expect(reply.headers['x-request-id'] ?? '', `${label}: ${show(reply)}`).toMatch(UUID_V7_PATTERN);
    }
  });

  test('meta.requestId equals the header', async ({ request }) => {
    // spec C12; spec 08 C4: core's errors carry the id the edge set
    const edge = await send(request, anonymous, 'GET', '/api/collections');
    expectEdgeError(edge, 401, 'UNAUTHORIZED');
    const core = await send(request, admin, 'GET', '/api/acc_p110_no_such_collection');
    expect(core.status, show(core)).toBe(404);
    const coreError = Array.isArray(core.body.errors) ? (core.body.errors[0] as { meta?: { requestId?: unknown } }) : undefined;
    expect(coreError?.meta?.requestId, show(core)).toBe(core.headers['x-request-id']);
  });
});

/**
 * P2.40 — every edge refusal on an API path is a JSON:API document, whatever the client's `Accept`
 * (spec: kn-dev/specs/p2/40-jsonapi-conformance.md, A24, rule 1; replaces spec p1/10's
 * "application/json unless Accept names JSON:API", X9).
 */
test.describe('P2.40 edge refusals', forSlice('p2/40'), () => {
  test('an edge refusal is a JSON:API document whatever Accept says', async () => {
    const refusals: [string, (headers: Record<string, string>) => Promise<Reply>, number][] = [
      ['no credential', (headers) => sendRaw(anonymous, 'GET', '/api/collections', { headers }), 401],
      ['bad token', (headers) => sendRaw(withToken(admin, 'abc.def.ghi'), 'GET', '/api/collections', { headers }), 401],
      ['unknown tenant', (headers) => sendRaw(at(unknownSlug()), 'GET', '/api/collections', { headers }), 404],
      ['tenantless /api', (headers) => sendRaw(edgeRoot, 'GET', '/api/collections', { headers }), 404],
      ['TRACE', (headers) => sendRaw(admin, 'TRACE', '/api/collections', { headers }), 405],
    ];
    // `Accept` as a non-JSON:API client sends it, a wildcard, and none at all (sendRaw sends no
    // header given as '': Node's `http` adds no `Accept` of its own).
    const accepts: [string, Record<string, string>][] = [
      ['Accept: application/json', { Accept: 'application/json' }],
      ['Accept: */*', { Accept: '*/*' }],
      ['no Accept', { Accept: '' }],
    ];
    for (const [label, run, status] of refusals) {
      for (const [acceptLabel, headers] of accepts) {
        const reply = await run(headers);
        const where = `${label}, ${acceptLabel}: ${show(reply)}`;
        expect(reply.status, where).toBe(status);
        expect(reply.headers['content-type'], where).toBe('application/vnd.api+json');
        const errors = reply.body.errors;
        expect(Array.isArray(errors) && errors.length > 0, where).toBe(true);
        for (const error of errors as unknown[]) {
          expect(typeof (error as { status?: unknown }).status, where).toBe('string');
          expect((error as { status?: unknown }).status, where).toBe(String(status));
        }
        expect((reply.body.jsonapi as { version?: unknown } | undefined)?.version, where).toBe('1.1');
      }
    }
  });
});
