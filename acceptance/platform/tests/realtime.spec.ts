import { credentialRequest } from '../../support/credential-results';
/**
 * P2.02 — Realtime: kn-core's part of the socket (spec: kn-dev/specs/p2/02-realtime.md §6).
 *
 * Kelta Next only. The record-change cases ported from kn-acceptance's former `@contract` cases of
 * `platform/tests/presence.spec.ts` (kn-dev spec ops/acceptance-in-kn-dev §4) are here too:
 * subscribed collections only, unsubscribe, and tenant isolation. The edge's part of the
 * handshake is `../../edge/tests/realtime.spec.ts`.
 *
 * Status (2026-11-02): written with the spec; not yet run. Every case skips until slice p2/02
 * is built (`forSlice('p2/02')`, support/slices.ts, which also tags it `@p2-02`).
 *
 * Environment: support/events.ts (API_BASE_URL, API_TOKEN; TENANT_B_BASE_URL and TENANT_B_TOKEN
 * for tenant isolation), support/settings.ts (MEMBER_TOKEN,
 * PLATFORM_BASE_URL and PLATFORM_TOKEN, ALLOW_MUTATION) and support/realtime.ts
 * (SOCKET_REVOCABLE_TOKEN, SHORT_LIVED_TOKEN).
 */
import { expect, test, type APIRequestContext } from '@playwright/test';

import {
  createFixture,
  createRecord,
  deleteFixture,
  deleteRecord,
  resourceOf,
  sleep,
  tenantA,
  tenantB,
  uniqueName,
  updateRecord,
  type Fixture,
} from '../support/events';
import {
  call,
  member,
  needMutation,
  needPlatform,
  putValue,
  restoreValue,
  saveValue,
  type Client,
} from '../support/settings';
import {
  REVOCATION_BOUND_MS,
  freshRealtimeToken,
  Socket,
  changeOf,
  claimsOf,
  type Message,
} from '../support/realtime';
import { forSlice } from '../support/slices';

/** How long a socket is watched for an event that must not come, after a later one did. */
const QUIET_MS = 1_500;

/** The record-change event's fields: nothing else, so no record data (spec C2). */
const EVENT_KEYS = ['changeType', 'collection', 'recordId', 'timestamp', 'type'];

// Credentials minted by these jobs are inventoried, never retained in browser traces.
test.use({trace: 'off'});

test.describe('Realtime (kn-core)', forSlice('p2/02'), () => {
  let fixture: Fixture;
  let other: Fixture;
  const sockets: Socket[] = [];

  async function open(token: string = tenantA.token, ...collections: string[]): Promise<Socket> {
    const socket = await Socket.subscribed(tenantA.base, token, ...collections);
    sockets.push(socket);
    return socket;
  }

  async function revokeToken(request: APIRequestContext, token: string): Promise<void> {
    const claims = claimsOf(token);
    const discovery = await credentialRequest(`${String(claims.iss)}/.well-known/openid-configuration`, () => request.get(`${String(claims.iss)}/.well-known/openid-configuration`), "GET");
    expect(discovery.status()).toBe(200);
    const endpoint = String(((await discovery.json()) as Record<string, unknown>).revocation_endpoint);
    expect((await credentialRequest(endpoint, () => request.post(endpoint, {form: {token, client_id: String(claims.client_id)}}), "POST")).status()).toBe(200);
  }

  async function newRecord(request: APIRequestContext, into: Fixture, name: string): Promise<string> {
    const created = await createRecord(request, tenantA, into, { name, code: name });
    expect(created.status, JSON.stringify(created.body)).toBe(201);
    return resourceOf(created).id;
  }

  test.beforeAll(async ({ playwright }) => {
    const request = await playwright.request.newContext();
    fixture = await createFixture(request, tenantA, undefined, {canRead: true, canCreate: true, canEdit: true, canDelete: true});
    other = await createFixture(request, tenantA, undefined, {canRead: true, canCreate: true});
    await request.dispose();
  });

  test.afterEach(() => {
    for (const socket of sockets.splice(0)) {
      socket.close();
    }
  });

  test.afterAll(async ({ playwright }) => {
    const request = await playwright.request.newContext();
    await deleteFixture(request, tenantA, fixture);
    await deleteFixture(request, tenantA, other);
    await request.dispose();
  });

  test('an event carries the change and no record data', async ({ request }) => {
    // spec C2, R4: invalidation only
    const socket = await open(tenantA.token, fixture.name);
    const id = await newRecord(request, fixture, 'created');
    const created = await socket.next('CREATED', changeOf(id, 'CREATED'));
    expect(Object.keys(created).sort()).toEqual(EVENT_KEYS);
    expect(created.collection).toBe(fixture.name);
    expect(Number.isNaN(Date.parse(String(created.timestamp)))).toBe(false);

    expect((await updateRecord(request, tenantA, fixture, id, { note: 'changed' })).status).toBe(200);
    const updated = await socket.next('UPDATED', changeOf(id, 'UPDATED'));
    expect(Object.keys(updated).sort()).toEqual(EVENT_KEYS);

    expect((await deleteRecord(request, tenantA, fixture, id)).status).toBeLessThan(300);
    const deleted = await socket.next('DELETED', changeOf(id, 'DELETED'));
    expect(Object.keys(deleted).sort()).toEqual(EVENT_KEYS);
  });

  test('a subscribe is answered as a list read of the collection is', async ({ request }) => {
    // spec C5, R2: the subscribe decision is the list path's read decision, with its codes
    test.skip(!member.token, 'needs MEMBER_TOKEN (a Standard User of tenant A)');
    const memberClient: Client = member;
    const users = await call(request, memberClient, 'GET', '/api/users?page[size]=1');
    expect(users.status, `precondition: the member cannot list users: ${JSON.stringify(users.body)}`).toBe(403);

    const socket = await open(memberClient.token ?? '');
    const unknown = `acc_none_${Date.now().toString(36)}`;
    for (const collection of [fixture.name, 'users', 'setting-values', unknown]) {
      const listed = await call(request, memberClient, 'GET', `/api/${collection}?page[size]=1`);
      const reply = await socket.subscribeReply(collection);
      if (listed.status === 200) {
        expect(reply, collection).toEqual({ type: 'subscribed', collection });
        continue;
      }
      const code = { 403: 'FORBIDDEN', 404: 'NOT_FOUND' }[listed.status];
      expect(code, `${collection}: the list read answered ${listed.status}`).toBeDefined();
      expect(reply, collection).toMatchObject({ type: 'error', code, collection });
      const detail = (listed.body.errors as { detail?: string }[] | undefined)?.[0]?.detail;
      expect(reply.detail, `${collection}: the list path's detail`).toBe(detail);
    }
  });

  test('a subscribe is idempotent', async ({ request }) => {
    // spec R14: a second subscribe is answered again and the change arrives once
    const socket = await open(tenantA.token, fixture.name, fixture.name);
    const id = await newRecord(request, fixture, 'once');
    await socket.next('the change', changeOf(id));
    await sleep(QUIET_MS);
    expect(socket.received(changeOf(id))).toEqual([]);
  });

  test('every socket receives the change, whichever replica serves it', async ({ request }) => {
    // spec C11: each core replica consumes every record event; sockets spread over replicas
    const many = await Promise.all(Array.from({ length: 8 }, () => open(tenantA.token, fixture.name)));
    const id = await newRecord(request, fixture, 'fan-out');
    await Promise.all(many.map((socket, index) => socket.next(`socket ${index}`, changeOf(id))));
  });

  test('a subscriber receives changes of the collections it subscribed to only', async ({ request }) => {
    // spec R2, R9: a change reaches the sockets subscribed to its collection, and no other
    const socket = await open(tenantA.token, fixture.name);
    const elsewhere = await newRecord(request, other, 'not subscribed');
    const here = await newRecord(request, fixture, 'subscribed');
    await socket.next("the subscribed collection's change", changeOf(here));
    await sleep(QUIET_MS);
    expect(socket.received((m) => m.type === 'record.changed' && (m.recordId === elsewhere || m.collection === other.name))).toEqual([]);
  });

  test("an unsubscribed collection's changes no longer reach the socket", async ({ request }) => {
    // spec R3: after its `unsubscribed` reply the socket gets none of the collection's changes
    const left = await open(tenantA.token, fixture.name);
    await left.unsubscribe(fixture.name);
    // The positive control: a socket still subscribed receives the same change
    const stayed = await open(tenantA.token, fixture.name);
    const id = await newRecord(request, fixture, 'after unsubscribe');
    await stayed.next('the change', changeOf(id));
    await sleep(QUIET_MS);
    expect(left.received((m) => m.type === 'record.changed')).toEqual([]);
  });

  test('a malformed message is answered with an error and the socket stays open', async () => {
    // spec R8, C6: a code to branch on and a detail saying what is wrong
    const socket = await open();
    const cases: [string, string][] = [
      ['not json', 'Message must be a JSON object'],
      ['[]', 'Message must be a JSON object'],
      ['{}', 'Member type must be a string'],
      ['{"type":7}', 'Member type must be a string'],
      ['{"type":"subscribe"}', 'Member collection must be a non-empty string'],
      ['{"type":"unsubscribe","collection":7}', 'Member collection must be a non-empty string'],
      ['{"type":"subscribe","collection":""}', 'Member collection must be a non-empty string'],
    ];
    for (const [frame, detail] of cases) {
      socket.sendRaw(frame);
      const error = await socket.next(`reply to ${frame}`, (m) => m.type === 'error');
      expect(error, frame).toMatchObject({ code: 'INVALID_MESSAGE', detail });
    }
    await socket.subscribe(fixture.name);
  });

  test('presence and chat messages are unknown', async () => {
    // spec C16: presence is later, chat belongs to a Phase 4 module
    const socket = await open();
    for (const type of ['presence.join', 'presence.leave', 'chat.join', 'no-such-type']) {
      socket.send({ type, resource: 'record:x/1', conversationId: 'x' });
      const error = await socket.next(`reply to ${type}`, (m) => m.type === 'error');
      expect(error, type).toMatchObject({ code: 'UNKNOWN_TYPE', detail: `Unknown message type: ${type}` });
    }
  });

  test('an unsubscribe of a collection not subscribed is answered', async ({ request }) => {
    // spec R3: unsubscribe is always answered, and other subscriptions stay
    const socket = await open(tenantA.token, fixture.name);
    socket.send({ type: 'unsubscribe', collection: other.name });
    await socket.next('unsubscribed', (m) => m.type === 'unsubscribed' && m.collection === other.name);
    const id = await newRecord(request, fixture, 'still subscribed');
    await socket.next('the change', changeOf(id));
  });

  test('a binary frame closes the socket with 1003', async () => {
    // spec C9
    const socket = await open();
    socket.sendRaw(new Uint8Array([1, 2, 3]));
    expect(await socket.closeCode('binary frame')).toBe(1003);
  });

  test('a message over the size limit closes the socket with 1009', async () => {
    // spec C9; realtime.socket.max-message-bytes, default 4096
    const socket = await open();
    socket.sendRaw(JSON.stringify({ type: 'subscribe', collection: 'x'.repeat(8192) }));
    expect(await socket.closeCode('oversized message')).toBe(1009);
  });

  test('the subscription limit is a setting', async ({ request }) => {
    // spec R9, C10: realtime.socket.max-subscriptions (platform value on a throwaway stack)
    needMutation();
    const platform = needPlatform();
    const key = 'realtime.socket.max-subscriptions';
    const saved = await saveValue(request, platform, key, 'platform');
    await putValue(request, platform, key, 'platform', 1);
    try {
      let refused: Message | null = null;
      const deadline = Date.now() + 15_000;
      while (refused === null && Date.now() < deadline) {
        const socket = await open(tenantA.token, fixture.name);
        const reply = await socket.subscribeReply(other.name);
        socket.close();
        if (reply.type === 'error') {
          refused = reply;
        } else {
          await sleep(500);
        }
      }
      expect(refused, 'a second subscription is refused once the value applies').toMatchObject({
        type: 'error',
        code: 'SUBSCRIPTION_LIMIT',
        detail: 'Subscription limit reached',
        collection: other.name,
      });
    } finally {
      await restoreValue(request, platform, saved);
    }
  });

  test('the connection limit per tenant is a setting', async ({ request }) => {
    // spec R10, C10: realtime.socket.max-per-tenant counts per core process, so with one socket
    // allowed, three sockets on at most two replicas leave at least one refused with 1013
    needMutation();
    const platform = needPlatform();
    const key = 'realtime.socket.max-per-tenant';
    const saved = await saveValue(request, platform, key, 'platform');
    await putValue(request, platform, key, 'platform', 1);
    try {
      const deadline = Date.now() + 15_000;
      let codes: number[] = [];
      while (Date.now() < deadline) {
        const opened = await Promise.allSettled([0, 1, 2].map(() => Socket.open(tenantA.base, tenantA.token)));
        const live = opened.flatMap((result) => (result.status === 'fulfilled' ? [result.value] : []));
        sockets.push(...live);
        codes = await Promise.all(live.map((socket) => socket.closeCode('limit', 3_000).catch(() => 0)));
        live.forEach((socket) => socket.close());
        if (codes.includes(1013)) {
          break;
        }
        await sleep(500);
      }
      expect(codes, 'a socket over the limit is closed with 1013').toContain(1013);
    } finally {
      await restoreValue(request, platform, saved);
    }
  });

  test("a revoked token's socket is closed with 4001", async ({ request }) => {
    // spec C9: core follows the revocation view for the socket's credential (cjti)
    const token = await freshRealtimeToken(false);
    try {
      const socket = await open(token, fixture.name);
      await revokeToken(request, token);
      expect(await socket.closeCode('revoked', REVOCATION_BOUND_MS + 5_000)).toBe(4001);
    } finally { await revokeToken(request, token); }
  });

  test('a socket is closed with 4001 when its token expires', async ({request}) => {
    // spec R11: at the credential's exp (cexp), as today's "Token expired"
    const token = await freshRealtimeToken(true);
    try {
      const expiresAt = Number(claimsOf(token).exp) * 1000;
      const left = expiresAt - Date.now();
      expect(left, 'SHORT_LIVED_TOKEN expires 30 s to 240 s from now').toBeGreaterThan(30_000);
      expect(left).toBeLessThan(240_000);
      const socket = await open(token, fixture.name);
      const code = await socket.closeCode('expiry', left + 10_000);
      expect(code).toBe(4001);
      expect(Date.now()).toBeGreaterThanOrEqual(expiresAt - 1_000);
    } finally { await revokeToken(request, token); }
  });
});

// Two tenants with a collection of the same name: each tenant's subscriber receives its own
// tenant's change and never the other's (spec R9; agent guide rule 4).
test.describe('Realtime tenant isolation', forSlice('p2/02'), () => {
  const name = uniqueName('acc_p202_iso');
  let home: Fixture;
  let away: Fixture;
  const sockets: Socket[] = [];

  function awayClient(): NonNullable<typeof tenantB> {
    test.skip(tenantB === null, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN');
    return tenantB as NonNullable<typeof tenantB>;
  }

  test.beforeAll(async ({ playwright }) => {
    if (tenantB === null) {
      return;
    }
    const request = await playwright.request.newContext();
    home = await createFixture(request, tenantA, name, {canRead: true, canCreate: true});
    away = await createFixture(request, tenantB, name, {canRead: true, canCreate: true});
    await request.dispose();
  });

  test.afterAll(async ({ playwright }) => {
    for (const socket of sockets.splice(0)) {
      socket.close();
    }
    const request = await playwright.request.newContext();
    if (home !== undefined) {
      await deleteFixture(request, tenantA, home);
    }
    if (away !== undefined && tenantB !== null) {
      await deleteFixture(request, tenantB, away);
    }
    await request.dispose();
  });

  test("a subscriber receives its own tenant's changes only", async ({ request }) => {
    const b = awayClient();
    const homeSocket = await Socket.subscribed(tenantA.base, tenantA.token, name);
    sockets.push(homeSocket);
    const awaySocket = await Socket.subscribed(b.base, b.token, name);
    sockets.push(awaySocket);

    const homeRecord = await createRecord(request, tenantA, home, { name: 'home', code: 'home' });
    expect(homeRecord.status, JSON.stringify(homeRecord.body)).toBe(201);
    const awayRecord = await createRecord(request, b, away, { name: 'away', code: 'away' });
    expect(awayRecord.status, JSON.stringify(awayRecord.body)).toBe(201);
    const homeId = resourceOf(homeRecord).id;
    const awayId = resourceOf(awayRecord).id;
    await homeSocket.next('home change', changeOf(homeId));
    await awaySocket.next('away change', changeOf(awayId));
    await sleep(QUIET_MS);
    expect(homeSocket.received((m) => m.recordId === awayId)).toEqual([]);
    expect(awaySocket.received((m) => m.recordId === homeId)).toEqual([]);
  });
});
