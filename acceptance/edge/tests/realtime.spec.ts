/**
 * P2.02 — Realtime: the edge's part of the socket (spec: kn-dev/specs/p2/02-realtime.md §6): the
 * first `ws` route, its handshake, and where its credential comes from.
 *
 * Kelta Next only: none of these is `@contract` (today's gateway accepts the upgrade first and
 * closes with 1008; Kelta Next refuses the handshake with 401, spec C4). kn-core's part is in
 * kn/platform/tests/realtime.spec.ts.
 *
 * Status (2026-11-02): written with the spec; not yet run. Every case skips until slice p2/02
 * is built (`forSlice('p2/02')`, support/slices.ts, which also tags it `@p2-02`). Environment:
 * support/edge.ts and support/realtime.ts.
 */
import { expect, test } from '@playwright/test';

import { EDGE_SLICES, WAITS, admin, need, noApiAccess, optional, runsWhen, send, slicesBuilt, tenantB } from '../support/edge';
import { PAT_TOKEN, acceptOf, firstError, handshake, withToken } from '../support/realtime';
import { forSlice } from '../support/slices';

test.describe('Realtime handshake', forSlice('p2/02'), () => {
  test.skip(!slicesBuilt(...EDGE_SLICES), runsWhen(...EDGE_SLICES));

  const token = (): string => admin.token ?? '';

  test('a token in the query opens the socket', async () => {
    // spec R1, E1
    const reply = await handshake({ target: withToken(token()) });
    expect(reply.status).toBe(101);
    expect(reply.headers.upgrade?.toLowerCase()).toBe('websocket');
    expect(reply.headers['sec-websocket-accept']).toBe(acceptOf(reply.key));
  });

  test('a token in the Authorization header opens the socket', async () => {
    // spec E2: for clients that can set headers
    const reply = await handshake({ headers: { Authorization: `Bearer ${token()}` } });
    expect(reply.status).toBe(101);
  });

  test('no extension and no subprotocol is negotiated', async () => {
    // spec E9: the edge removes Sec-WebSocket-Extensions and Sec-WebSocket-Protocol
    const reply = await handshake({
      target: withToken(token()),
      headers: { 'Sec-WebSocket-Extensions': 'permessage-deflate', 'Sec-WebSocket-Protocol': 'chat' },
    });
    expect(reply.status).toBe(101);
    expect(reply.headers['sec-websocket-extensions']).toBeUndefined();
    expect(reply.headers['sec-websocket-protocol']).toBeUndefined();
  });

  test('a handshake without a token answers 401', async () => {
    // spec C4: refused before the upgrade, with the edge envelope
    const reply = await handshake();
    expect(reply.status).toBe(401);
    expect(firstError(reply).code).toBe('UNAUTHORIZED');
  });

  test('an invalid token answers 401', async () => {
    // spec C4
    const reply = await handshake({ target: withToken('not-a-jwt') });
    expect(reply.status).toBe(401);
    expect(firstError(reply)).toMatchObject({ code: 'UNAUTHORIZED', detail: 'Invalid or expired JWT token' });
  });

  test('an expired token answers 401', async () => {
    // spec C4, R11
    const expired = need(optional('EXPIRED_TOKEN'), WAITS.expired);
    const reply = await handshake({ target: withToken(expired) });
    expect(reply.status).toBe(401);
    expect(firstError(reply).detail).toBe('Invalid or expired JWT token');
  });

  test('a token in both the header and the query answers 401', async () => {
    // spec E2: one credential per request
    const reply = await handshake({ target: withToken(token()), headers: { Authorization: `Bearer ${token()}` } });
    expect(reply.status).toBe(401);
    expect(firstError(reply).code).toBe('UNAUTHORIZED');
  });

  test('two token parameters answer 401', async () => {
    // spec E2
    const reply = await handshake({ target: `${withToken(token())}&token=${encodeURIComponent(token())}` });
    expect(reply.status).toBe(401);
  });

  test('a personal access token answers 401', async () => {
    // spec E3: the socket takes access tokens only
    const pat = need(PAT_TOKEN, 'needs PAT_TOKEN: a personal access token of a tenant A user (slice p2/01)');
    expect((await handshake({ target: withToken(pat) })).status).toBe(401);
    expect((await handshake({ headers: { Authorization: `Bearer ${pat}` } })).status).toBe(401);
  });

  test('a token in the query of an http route is not read', async ({ request }) => {
    // spec E4: only `ws` routes read the token parameter
    const reply = await send(request, { label: 'no header', base: admin.base, token: null }, 'GET', `/api/collections?token=${encodeURIComponent(token())}`);
    expect(reply.status).toBe(401);
  });

  test('a user without API_ACCESS is refused 403', async () => {
    // spec E5: the route's permission
    const user = need(noApiAccess, WAITS.noApiAccess);
    const reply = await handshake({ target: withToken(user.token ?? '') });
    expect(reply.status).toBe(403);
    expect(firstError(reply).code).toBe('FORBIDDEN');
  });

  test("another tenant's token opens that tenant's socket", async () => {
    // spec E6: the tenant comes from the verified token (tenantFrom: credential)
    const other = need(tenantB, WAITS.tenantB);
    expect((await handshake({ target: withToken(other.token ?? '') })).status).toBe(101);
  });

  test('a request without an upgrade answers 400', async () => {
    // spec E7
    const reply = await handshake({
      target: withToken(token()),
      headers: { Connection: null, Upgrade: null, 'Sec-WebSocket-Key': null, 'Sec-WebSocket-Version': null },
    });
    expect(reply.status).toBe(400);
    expect(firstError(reply).code).toBe('BAD_REQUEST');
  });

  test('an unsupported WebSocket version answers 400', async () => {
    // spec E7: RFC 6455 version 13 only
    const reply = await handshake({ target: withToken(token()), headers: { 'Sec-WebSocket-Version': '8' } });
    expect(reply.status).toBe(400);
  });

  test('a method other than GET answers 405', async () => {
    // spec E7: the route's methods
    const reply = await handshake({ target: withToken(token()), method: 'POST' });
    expect(reply.status).toBe(405);
  });

  test('an upgrade on an http route is not tunnelled', async () => {
    // spec p1/10 Upgrades, kept: only `ws` routes tunnel
    const slug = new URL(admin.base).pathname;
    const reply = await handshake({ target: `${slug}/api/collections`, headers: { Authorization: `Bearer ${token()}` } });
    expect(reply.status).not.toBe(101);
  });
});

