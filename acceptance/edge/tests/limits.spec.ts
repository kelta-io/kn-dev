/**
 * P1.10 — request limits on Kelta Next (spec: kn-dev/specs/p1/10-edge.md, Limits and upstream
 * timeouts, pipeline step 5, R16, C15).
 *
 * Kelta Next only. Per-route overrides and the upstream timeouts are kn-edge unit and integration
 * tests (a black-box client cannot slow core down). Each body case sends MAX_BODY_BYTES + 1 bytes
 * (10 MiB by default). (2026-11-01 acceptance run) A head over Pingora's 64 KiB cap is refused
 * before any edge filter and still gets the edge's `431` envelope, never `Server: Pingora`
 * (`expectEdgeError` checks every edge error for a `Server` header). Status: not yet run; every case
 * waits for 06 / 08 / 09a / 10 (gateOnEdgeSlices). Environment: see ../support/edge.ts.
 */
import { expect, test } from '@playwright/test';
import {
  MAX_BODY_BYTES,
  WAITS,
  admin,
  expectEdgeError,
  gateOnEdgeSlices,
  hostOf,
  need,
  optional,
  pathOf,
  send,
  sendBytes,
  sendRaw,
  show,
} from '../support/edge';
import { forSlice } from '../support/slices';

gateOnEdgeSlices();

const TOO_LARGE = `The request body is larger than ${MAX_BODY_BYTES} bytes`;

test.describe('limits', () => {
  test('a body over the limit is 413 with the envelope', async () => {
    // sendRaw: the edge answers before it reads the body and closes (support/edge.ts, `body`)
    const body = Buffer.alloc(MAX_BODY_BYTES + 1, 0x20);
    const reply = await sendRaw(admin, 'POST', '/api/collections', {
      headers: { 'Content-Type': 'application/vnd.api+json' },
      body,
    });
    expectEdgeError(reply, 413, 'PAYLOAD_TOO_LARGE', TOO_LARGE);
  });

  test('a chunked body over the limit is 413', async () => {
    // No Content-Length: the edge counts the bytes as they arrive.
    const chunkSize = 64 * 1024;
    const chunks: Buffer[] = [];
    for (let left = MAX_BODY_BYTES + 1; left > 0; left -= chunkSize) {
      chunks.push(Buffer.alloc(Math.min(chunkSize, left), 0x20));
    }
    const reply = await sendRaw(admin, 'POST', '/api/collections', {
      headers: { 'Content-Type': 'application/vnd.api+json' },
      chunks,
    });
    expectEdgeError(reply, 413, 'PAYLOAD_TOO_LARGE', TOO_LARGE);
  });

  test('headers over the limit are 431', async ({ request }) => {
    // pipeline step 5: edge.request.max-header-bytes (16384 seeded)
    const reply = await send(request, admin, 'GET', '/api/collections', { headers: { 'X-Acc-Pad': 'a'.repeat(20_000) } });
    expectEdgeError(reply, 431, 'REQUEST_HEADERS_TOO_LARGE');
  });

  test('a head over 64 KiB is 431 before the edge reads the rest', async () => {
    // spec Limits → Downstream deadlines (2026-11-01 acceptance run): the fork's 64 KiB head cap
    // answers the edge's 431, then closes. Exactly 65537 bytes and no end of head, so the edge has
    // read every byte when it answers (a close with bytes unread could reset the connection first).
    const start = `GET ${pathOf(admin)}/api/collections HTTP/1.1\r\nHost: ${hostOf(admin)}\r\nX-Acc-Pad: `;
    const head = Buffer.alloc(65_537, 'a');
    head.write(start, 'latin1');
    const reply = await sendBytes(admin, head);
    expectEdgeError(reply, 431, 'REQUEST_HEADERS_TOO_LARGE');
    expect(reply.headers.connection, show(reply)).toBe('close');
  });
});

/**
 * P2.13 — kn-identity's body limit and its `413` (spec: kn-dev/specs/p2/13-edge-identity-knobs.md,
 * R13). The edge enforces the same limit first, so through the edge a client sees the edge's
 * answer; either way it is the JSON:API error document. kn-identity's own answer, without the
 * edge, is kn-identity's integration test. Needs OIDC_ISSUER.
 */
test.describe('P2.13 identity body limit', forSlice('p2/13'), () => {
  test('a body over the limit to the token endpoint is 413 as a JSON:API error', async () => {
    const issuer = need(optional('OIDC_ISSUER'), WAITS.issuer);
    const client = { label: 'token endpoint', base: issuer.replace(/\/+$/, ''), token: null };
    const reply = await sendRaw(client, 'POST', '/oauth2/token', {
      headers: { 'Content-Type': 'application/x-www-form-urlencoded' },
      body: Buffer.alloc(MAX_BODY_BYTES + 1, 0x61),
    });
    expectEdgeError(reply, 413, 'PAYLOAD_TOO_LARGE', TOO_LARGE);
    expect(reply.headers['content-type'] ?? '', show(reply)).toMatch(/^application\/vnd\.api\+json/);
  });
});
