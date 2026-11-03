/**
 * P2.02 — Realtime: the edge's part of the socket (spec: kn-dev/specs/p2/02-realtime.md §6): the
 * first `ws` route, its handshake, and where its credential comes from: the subprotocol entry
 * `kn.bearer.<token>` or `Authorization`, never the URL (spec E2, D3).
 *
 * Kelta Next only (today's gateway accepts the upgrade first and closes with 1008; Kelta Next
 * refuses the handshake with 401, spec C4). kn-core's part is in
 * acceptance/platform/tests/realtime.spec.ts.
 *
 * Status (2026-11-02): written with the spec; not yet run. Every case skips until slice p2/02
 * is built (`forSlice('p2/02')`, support/slices.ts, which also tags it `@p2-02`). Environment:
 * support/edge.ts and support/realtime.ts.
 */
import { expect, test } from '@playwright/test';
import { randomUUID } from 'node:crypto';
import { registerRunSecret } from '../../identity/support/run-secrets';

import { EDGE_SLICES, WAITS, admin, isRecord, need, noApiAccess, optional, runsWhen, send, slicesBuilt, tenantB } from '../support/edge';
import { PAT_TOKEN, PROTOCOL, acceptOf, bearer, firstError, handshake, socketTarget } from '../support/realtime';
import { forSlice } from '../support/slices';

// Credentials minted by these jobs are inventoried, never retained in browser traces.
test.use({trace: 'off'});

test.describe('Realtime handshake', forSlice('p2/02'), () => {
  test.skip(!slicesBuilt(...EDGE_SLICES), runsWhen(...EDGE_SLICES));

  const token = (): string => admin.token ?? '';

  test('a token in the subprotocol opens the socket', async () => {
    // spec R1, E1, E2: the browser's way
    const reply = await handshake({ headers: bearer(token()) });
    expect(reply.status).toBe(101);
    expect(reply.headers.upgrade?.toLowerCase()).toBe('websocket');
    expect(reply.headers['sec-websocket-accept']).toBe(acceptOf(reply.key));
  });

  test('a token in the Authorization header opens the socket', async () => {
    // spec E2: for clients that can set headers; they offer the protocol too
    const reply = await handshake({ headers: { Authorization: `Bearer ${token()}`, 'Sec-WebSocket-Protocol': PROTOCOL } });
    expect(reply.status).toBe(101);
  });

  test('the socket negotiates kn.realtime.v1 and no extension', async () => {
    // spec E9, C20: the edge removes the extension and the bearer entry; core selects the protocol
    const reply = await handshake({
      headers: { 'Sec-WebSocket-Extensions': 'permessage-deflate', 'Sec-WebSocket-Protocol': `chat, ${PROTOCOL}, kn.bearer.${token()}` },
    });
    expect(reply.status).toBe(101);
    expect(reply.headers['sec-websocket-extensions']).toBeUndefined();
    expect(reply.headers['sec-websocket-protocol']).toBe(PROTOCOL);
  });

  test('a handshake without kn.realtime.v1 answers 400', async () => {
    // spec C20: core refuses before the upgrade
    const reply = await handshake({ headers: { 'Sec-WebSocket-Protocol': `chat, kn.bearer.${token()}` } });
    expect(reply.status).toBe(400);
    expect(firstError(reply).code).toBe('BAD_REQUEST');
  });

  test('a handshake without a token answers 401', async () => {
    // spec C4: refused before the upgrade, with the edge envelope
    const reply = await handshake({ headers: { 'Sec-WebSocket-Protocol': PROTOCOL } });
    expect(reply.status).toBe(401);
    expect(firstError(reply).code).toBe('UNAUTHORIZED');
  });

  test('an invalid token answers 401', async () => {
    // spec C4
    const reply = await handshake({ headers: bearer('not-a-jwt') });
    expect(reply.status).toBe(401);
    expect(firstError(reply)).toMatchObject({ code: 'UNAUTHORIZED', detail: 'Invalid or expired JWT token' });
  });

  test('an expired token answers 401', async () => {
    // spec C4, R11
    const expired = need(optional('EXPIRED_TOKEN'), WAITS.expired);
    const reply = await handshake({ headers: bearer(expired) });
    expect(reply.status).toBe(401);
    expect(firstError(reply).detail).toBe('Invalid or expired JWT token');
  });

  test('a token in both the header and the subprotocol answers 401', async () => {
    // spec E2: one credential per request
    const reply = await handshake({ headers: { ...bearer(token()), Authorization: `Bearer ${token()}` } });
    expect(reply.status).toBe(401);
    expect(firstError(reply).code).toBe('UNAUTHORIZED');
  });

  test('two bearer entries answer 401', async () => {
    // spec E2
    const reply = await handshake({ headers: { 'Sec-WebSocket-Protocol': `${PROTOCOL}, kn.bearer.${token()}, kn.bearer.${token()}` } });
    expect(reply.status).toBe(401);
  });

  test('a token in the query is not read', async () => {
    // spec C14: the URL never carries a credential
    const reply = await handshake({ target: `${socketTarget(admin.base)}?token=${encodeURIComponent(token())}`, headers: { 'Sec-WebSocket-Protocol': PROTOCOL } });
    expect(reply.status).toBe(401);
    expect(firstError(reply).detail).toBe('Missing Authorization header');
  });

  test('a personal access token answers 401', async ({request}) => {
    // A real self-PAT, never a JWT-shaped stand-in. Delete the exact newly minted resource.
    let pat = PAT_TOKEN;
    let id: string | undefined;
    try {
      if (pat === null) {
        const minted = await send(request, admin, 'POST', '/api/me/tokens', {body: {data: {
          type: 'personal-access-tokens', attributes: {name: `acc-p202-${randomUUID()}`,
            expiresAt: new Date(Date.now() + 86_400_000).toISOString()},
        }}});
        expect(minted.status).toBe(201);
        const row = minted.body.data;
        if (!isRecord(row) || typeof row.id !== 'string') throw new Error('PAT fixture resource missing');
        id = row.id;
        if (!isRecord(row.attributes) || typeof row.attributes.token !== 'string') throw new Error('PAT fixture token missing');
        pat = row.attributes.token;
        registerRunSecret(pat); registerRunSecret(encodeURIComponent(pat));
      }
      expect((await handshake({ headers: bearer(pat) })).status).toBe(401);
      expect((await handshake({ headers: { Authorization: `Bearer ${pat}`, 'Sec-WebSocket-Protocol': PROTOCOL } })).status).toBe(401);
    } finally {
      if (id !== undefined) expect((await send(request, admin, 'DELETE', `/api/me/tokens/${encodeURIComponent(id)}`)).status).toBe(204);
    }
  });

  test('a bearer subprotocol on an http route is not read', async ({ request }) => {
    // spec E4: only `ws` routes read the subprotocol entry
    const reply = await send(request, { label: 'no header', base: admin.base, token: null }, 'GET', '/api/collections', {
      headers: { 'Sec-WebSocket-Protocol': `kn.bearer.${token()}` },
    });
    expect(reply.status).toBe(401);
  });

  test('a user without API_ACCESS is refused 403', async () => {
    // spec E5: the route's permission
    const user = need(noApiAccess, WAITS.noApiAccess);
    const reply = await handshake({ headers: bearer(user.token ?? '') });
    expect(reply.status).toBe(403);
    expect(firstError(reply).code).toBe('FORBIDDEN');
  });

  test("tenant B's token opens tenant B's socket", async () => {
    // spec E6: the slug selects the tenant
    const other = need(tenantB, WAITS.tenantB);
    expect((await handshake({ base: other.base, headers: bearer(other.token ?? '') })).status).toBe(101);
  });

  test('a token of another tenant answers 401', async () => {
    // spec E6, R6: the token must be the URL tenant's
    const other = need(tenantB, WAITS.tenantB);
    const reply = await handshake({ headers: bearer(other.token ?? '') });
    expect(reply.status).toBe(401);
    expect(firstError(reply).detail).toBe('Invalid or expired JWT token');
  });

  test('the root socket path is not a route', async () => {
    // spec C19: the socket is under the slug only
    const reply = await handshake({ target: '/ws/realtime', headers: bearer(token()) });
    expect(reply.status).not.toBe(101);
    expect(reply.status).toBeGreaterThanOrEqual(400);
  });

  test('a request without an upgrade answers 400', async () => {
    // spec E7
    const reply = await handshake({
      headers: { ...bearer(token()), Connection: null, Upgrade: null, 'Sec-WebSocket-Key': null, 'Sec-WebSocket-Version': null },
    });
    expect(reply.status).toBe(400);
    expect(firstError(reply).code).toBe('BAD_REQUEST');
  });

  test('an unsupported WebSocket version answers 400', async () => {
    // spec E7: RFC 6455 version 13 only
    const reply = await handshake({ headers: { ...bearer(token()), 'Sec-WebSocket-Version': '8' } });
    expect(reply.status).toBe(400);
    expect(reply.headers['sec-websocket-version']).toBe('13');
  });

  test('a method other than GET answers 405', async () => {
    // spec E7: the route's methods
    const reply = await handshake({ headers: bearer(token()), method: 'POST' });
    expect(reply.status).toBe(405);
  });

  test('an upgrade on an http route is not tunnelled', async () => {
    // spec p1/10 Upgrades, kept: only `ws` routes tunnel
    const slug = new URL(admin.base).pathname;
    const reply = await handshake({ target: `${slug}/api/collections`, headers: { Authorization: `Bearer ${token()}` } });
    expect(reply.status).not.toBe(101);
  });
});
