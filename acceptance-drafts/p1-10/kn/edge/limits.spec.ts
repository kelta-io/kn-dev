/**
 * P1.10 — request limits on Kelta Next (spec: kn-dev/specs/p1/10-edge.md, Limits and upstream
 * timeouts, pipeline step 5, R16, C15).
 *
 * Kelta Next suite for kn-acceptance `kn/edge/`. Per-route overrides and the upstream timeouts
 * are kn-edge unit and integration tests (a black-box client cannot slow core down). Each body
 * case sends MAX_BODY_BYTES + 1 bytes (10 MiB by default).
 * Status: not yet run. Environment: see ../../support.ts.
 */
import { test } from '@playwright/test';
import { MAX_BODY_BYTES, admin, expectEdgeError, send, sendRaw } from '../../support';

const TOO_LARGE = `The request body is larger than ${MAX_BODY_BYTES} bytes`;

test.describe('limits', () => {
  test('a body over the limit is 413 with the envelope', async ({ request }) => {
    const body = Buffer.alloc(MAX_BODY_BYTES + 1, 0x20);
    const reply = await send(request, admin, 'POST', '/api/collections', { body, contentType: 'application/vnd.api+json' });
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
});
