import { describe, expect, it, vi } from 'vitest';
import { type FakeSocket, fakeSockets, ManualClock } from '../testing/realtime.ts';
import {
  BACKOFF_MAX_MS,
  backoffDelay,
  RealtimeClient,
  type RealtimeSink,
  realtimeUrl,
  restartDelay,
  type TokenSource,
} from './client.ts';

const URL_ = 'wss://app.example.com/acme-co/ws/realtime';

function setup(options: { random?: () => number; tokens?: string[]; refresh?: () => Promise<boolean> } = {}) {
  const clock = new ManualClock();
  const { sockets, create } = fakeSockets();
  const tokens = options.tokens ?? ['t1'];
  let index = 0;
  const token: TokenSource = {
    accessToken: () => tokens[Math.min(index, tokens.length - 1)],
    refresh:
      options.refresh ??
      (async () => {
        index += 1;
        return true;
      }),
  };
  const sink: RealtimeSink & { calls: string[] } = {
    calls: [],
    recordChanged(event) {
      this.calls.push(`changed:${event.collection}:${event.recordId}`);
    },
    collectionStale(collection) {
      this.calls.push(`stale:${collection}`);
    },
    collectionDropped(collection) {
      this.calls.push(`dropped:${collection}`);
    },
  };
  const client = new RealtimeClient({
    url: URL_,
    createSocket: create,
    token,
    sink,
    random: options.random ?? (() => 0.5),
    setTimeout: clock.setTimeout,
    clearTimeout: clock.clearTimeout,
  });
  return { clock, sockets, client, sink, nextToken: () => (index += 1) };
}

const last = (sockets: FakeSocket[]): FakeSocket => {
  const socket = sockets.at(-1);
  if (socket === undefined) {
    throw new Error('no socket');
  }
  return socket;
};

const flush = (): Promise<void> => new Promise((resolve) => setTimeout(resolve, 0));

describe('realtimeUrl', () => {
  it('is the slug route on the ws scheme, with no query', () => {
    expect(realtimeUrl('https://app.example.com', 'acme-co')).toBe(URL_);
    expect(realtimeUrl('http://localhost:8080', 'acme-co')).toBe('ws://localhost:8080/acme-co/ws/realtime');
  });
});

describe('RealtimeClient', () => {
  it('offers the token only as the kn.bearer subprotocol entry', () => {
    const { client, sockets } = setup({ tokens: ['secret-token'] });
    client.add('orders');
    expect(sockets).toHaveLength(1);
    expect(sockets[0]?.url).toBe(URL_);
    expect(sockets[0]?.url).not.toContain('secret-token');
    expect(sockets[0]?.protocols).toEqual(['kn.realtime.v1', 'kn.bearer.secret-token']);
  });

  it('opens no socket without a held collection or a token', () => {
    const empty = setup();
    expect(empty.sockets).toHaveLength(0);
    const noToken = setup({ tokens: [] });
    noToken.client.add('orders');
    expect(noToken.sockets).toHaveLength(0);
  });

  it('subscribes every held collection on open, and closes with 1000 when the last one goes', () => {
    const { client, sockets } = setup();
    client.add('orders');
    client.add('customers');
    const socket = last(sockets);
    socket.serverOpen();
    expect(socket.sent).toEqual([
      { type: 'subscribe', collection: 'orders' },
      { type: 'subscribe', collection: 'customers' },
    ]);
    client.add('invoices');
    client.remove('orders');
    expect(socket.sent.slice(2)).toEqual([
      { type: 'subscribe', collection: 'invoices' },
      { type: 'unsubscribe', collection: 'orders' },
    ]);
    client.remove('customers');
    client.remove('invoices');
    expect(socket.closedWith).toBe(1000);
    expect(sockets).toHaveLength(1);
  });

  it('reports record.changed for held collections only, and resync for every held one', () => {
    const { client, sockets, sink } = setup();
    client.add('orders');
    const socket = last(sockets);
    socket.serverOpen();
    socket.ackSubscribes();
    socket.serverSend({
      type: 'record.changed',
      collection: 'orders',
      changeType: 'UPDATED',
      recordId: 'r1',
      timestamp: '2026-11-02T10:15:30.123Z',
    });
    socket.serverSend({ type: 'record.changed', collection: 'other', changeType: 'CREATED', recordId: 'r2' });
    socket.serverSend({ type: 'resync' });
    socket.serverSend({ type: 'presence.unknown' });
    socket.onmessage?.(new MessageEvent('message', { data: 'not json' }));
    expect(sink.calls).toEqual(['changed:orders:r1', 'stale:orders']);
  });

  it('backoff doubles from 1 s to 30 s with full jitter', () => {
    const top = () => 0.999_999;
    expect([0, 1, 2, 3, 4, 5, 6, 10].map((n) => backoffDelay(n, top))).toEqual([
      999, 1999, 3999, 7999, 15_999, 29_999, 29_999, 29_999,
    ]);
    expect(backoffDelay(3, () => 0)).toBe(0);
    expect(backoffDelay(3, () => 0.5)).toBe(4000);

    const { client, sockets, clock } = setup({ random: top });
    client.add('orders');
    const delays: number[] = [];
    for (let i = 0; i < 7; i += 1) {
      last(sockets).serverClose(1006);
      delays.push(...clock.pending());
      clock.advance(BACKOFF_MAX_MS);
    }
    expect(delays).toEqual([999, 1999, 3999, 7999, 15_999, 29_999, 29_999]);
    expect(sockets).toHaveLength(8);
  });

  it('a socket that subscribed resets the backoff', () => {
    const { client, sockets, clock } = setup({ random: () => 0.999_999 });
    client.add('orders');
    last(sockets).serverClose(1006);
    clock.advance(BACKOFF_MAX_MS);
    last(sockets).serverClose(1006);
    clock.advance(BACKOFF_MAX_MS);
    const socket = last(sockets);
    socket.serverOpen();
    socket.ackSubscribes();
    socket.serverClose(1011);
    expect(clock.pending()).toEqual([999]);
  });

  it('1012 reconnects at once with jitter', () => {
    expect(restartDelay(() => 0)).toBe(0);
    expect(restartDelay(() => 0.999_999)).toBe(4999);
    const { client, sockets, clock } = setup({ random: () => 0.4 });
    client.add('orders');
    last(sockets).serverClose(1012);
    expect(clock.pending()).toEqual([2000]);
    clock.advance(2000);
    expect(sockets).toHaveLength(2);
  });

  it('a 1000 close or stop() never reconnects', () => {
    const a = setup();
    a.client.add('orders');
    last(a.sockets).serverClose(1000);
    expect(a.clock.pending()).toEqual([]);

    const b = setup();
    b.client.add('orders');
    b.client.stop();
    expect(last(b.sockets).closedWith).toBe(1000);
    b.client.add('orders');
    expect(b.sockets).toHaveLength(1);
  });

  it('resubscribes after a reconnect and reports each collection stale on its subscribed', () => {
    const { client, sockets, clock, sink } = setup();
    client.add('orders');
    client.add('customers');
    const first = last(sockets);
    first.serverOpen();
    first.ackSubscribes();
    expect(sink.calls).toEqual([]);
    first.serverClose(1006);
    clock.advance(BACKOFF_MAX_MS);
    const second = last(sockets);
    second.serverOpen();
    expect(second.sent).toEqual([
      { type: 'subscribe', collection: 'orders' },
      { type: 'subscribe', collection: 'customers' },
    ]);
    second.serverSend({ type: 'subscribed', collection: 'orders' });
    expect(sink.calls).toEqual(['stale:orders']);
    second.serverSend({ type: 'subscribed', collection: 'customers' });
    second.serverSend({ type: 'subscribed', collection: 'customers' });
    expect(sink.calls).toEqual(['stale:orders', 'stale:customers']);
  });

  it('FORBIDDEN and NOT_FOUND drop the collection without retry', () => {
    const { client, sockets, clock, sink } = setup();
    client.add('orders');
    client.add('secret');
    client.add('gone');
    const socket = last(sockets);
    socket.serverOpen();
    socket.serverSend({
      type: 'error',
      code: 'FORBIDDEN',
      detail: 'Insufficient permissions for read on secret',
      collection: 'secret',
    });
    socket.serverSend({ type: 'error', code: 'NOT_FOUND', detail: "Collection 'gone' not found", collection: 'gone' });
    socket.serverSend({ type: 'error', code: 'INVALID_MESSAGE', detail: 'x' });
    expect(sink.calls).toEqual(['dropped:secret', 'dropped:gone']);
    expect(client.collections()).toEqual(['orders']);
    // Never asked again: not on a reconnect, not when a page holds it again.
    client.add('secret');
    socket.serverClose(1006);
    clock.advance(BACKOFF_MAX_MS);
    const next = last(sockets);
    next.serverOpen();
    expect(next.sent).toEqual([{ type: 'subscribe', collection: 'orders' }]);
  });

  it('the last collection dropped closes the socket', () => {
    const { client, sockets } = setup();
    client.add('secret');
    const socket = last(sockets);
    socket.serverOpen();
    socket.serverSend({ type: 'error', code: 'FORBIDDEN', detail: 'x', collection: 'secret' });
    expect(socket.closedWith).toBe(1000);
  });

  it('4001 refreshes the token, then reconnects with the fresh one', async () => {
    const refresh = vi.fn(async () => true);
    const tokens = ['old', 'new'];
    let i = 0;
    const s = setup({ tokens, refresh });
    refresh.mockImplementation(async () => {
      i += 1;
      s.nextToken();
      return true;
    });
    s.client.add('orders');
    const first = last(s.sockets);
    first.serverOpen();
    first.ackSubscribes();
    first.serverClose(4001);
    expect(s.sockets).toHaveLength(1);
    await flush();
    expect(refresh).toHaveBeenCalledTimes(1);
    expect(i).toBe(1);
    s.clock.advance(0);
    expect(s.sockets).toHaveLength(2);
    expect(last(s.sockets).protocols).toEqual(['kn.realtime.v1', 'kn.bearer.new']);
  });

  it('a 4001 right after a 4001 backs off, and a failed refresh opens no socket', async () => {
    const s = setup({ tokens: ['a', 'b', 'c'], random: () => 0.999_999 });
    s.client.add('orders');
    last(s.sockets).serverClose(4001);
    await flush();
    s.clock.advance(0);
    expect(s.sockets).toHaveLength(2);
    last(s.sockets).serverClose(4001);
    await flush();
    expect(s.clock.pending()).toEqual([1999]);

    const failing = setup({ refresh: async () => false });
    failing.client.add('orders');
    last(failing.sockets).serverClose(4001);
    await flush();
    failing.clock.advance(BACKOFF_MAX_MS);
    expect(failing.sockets).toHaveLength(1);
  });

  it('token refresh opens the new socket before closing the old', () => {
    const s = setup({ tokens: ['old', 'new'] });
    s.client.add('orders');
    s.client.add('customers');
    const old = last(s.sockets);
    old.serverOpen();
    old.ackSubscribes();

    s.nextToken();
    s.client.tokenChanged();
    expect(s.sockets).toHaveLength(2);
    const fresh = last(s.sockets);
    expect(fresh.protocols).toEqual(['kn.realtime.v1', 'kn.bearer.new']);
    expect(old.closedWith).toBeNull();

    fresh.serverOpen();
    fresh.serverSend({ type: 'subscribed', collection: 'orders' });
    expect(old.closedWith).toBeNull();
    // Both deliver during the swap: duplicates are harmless invalidations.
    old.serverSend({ type: 'record.changed', collection: 'orders', changeType: 'CREATED', recordId: 'r1' });
    fresh.serverSend({ type: 'subscribed', collection: 'customers' });
    expect(old.closedWith).toBe(1000);
    // No gap, so no resync.
    expect(s.sink.calls).toEqual(['changed:orders:r1']);
    // The old socket's handlers are detached: its late close does not reconnect.
    old.serverClose(1006);
    expect(s.clock.pending()).toEqual([]);
    fresh.serverSend({ type: 'record.changed', collection: 'customers', changeType: 'DELETED', recordId: 'r2' });
    expect(s.sink.calls.at(-1)).toBe('changed:customers:r2');
  });

  it('a failed swap keeps the old socket; an old socket closed mid-swap hands over with a resync', () => {
    const s = setup({ tokens: ['old', 'new'] });
    s.client.add('orders');
    const old = last(s.sockets);
    old.serverOpen();
    old.ackSubscribes();
    s.client.tokenChanged();
    last(s.sockets).serverClose(1006);
    expect(old.closedWith).toBeNull();
    expect(s.clock.pending()).toEqual([]);

    s.client.tokenChanged();
    const fresh = last(s.sockets);
    fresh.serverOpen();
    old.serverClose(4001);
    expect(s.clock.pending()).toEqual([]);
    fresh.serverSend({ type: 'subscribed', collection: 'orders' });
    expect(s.sink.calls).toEqual(['stale:orders']);
  });

  it('tokenChanged without an open socket does nothing', () => {
    const s = setup();
    s.client.tokenChanged();
    s.client.add('orders');
    s.client.tokenChanged();
    expect(s.sockets).toHaveLength(1);
  });

  it('a collection added during a swap is subscribed on both sockets', () => {
    const s = setup({ tokens: ['old', 'new'] });
    s.client.add('orders');
    const old = last(s.sockets);
    old.serverOpen();
    old.ackSubscribes();
    s.client.tokenChanged();
    const fresh = last(s.sockets);
    fresh.serverOpen();
    s.client.add('customers');
    expect(old.sent.at(-1)).toEqual({ type: 'subscribe', collection: 'customers' });
    fresh.serverSend({ type: 'subscribed', collection: 'orders' });
    expect(old.closedWith).toBeNull();
    fresh.serverSend({ type: 'subscribed', collection: 'customers' });
    expect(old.closedWith).toBe(1000);
  });

  describe('manifest sink (spec p2/33 R26, R27)', () => {
    function withManifest() {
      const clock = new ManualClock();
      const { sockets, create } = fakeSockets();
      const calls: string[] = [];
      const client = new RealtimeClient({
        url: URL_,
        createSocket: create,
        token: { accessToken: () => 't1', refresh: async () => true },
        sink: { recordChanged() {}, collectionStale() {}, collectionDropped() {} },
        manifest: { stale: () => calls.push('stale'), connection: (open) => calls.push(`open:${open}`) },
        random: () => 0.5,
        setTimeout: clock.setTimeout,
        clearTimeout: clock.clearTimeout,
      });
      return { clock, sockets, client, calls };
    }

    it('keeps the socket open with nothing subscribed', () => {
      const { sockets, client, calls } = withManifest();
      client.start();
      expect(sockets).toHaveLength(1);
      last(sockets).serverOpen();
      expect(calls).toEqual(['open:true']);
      client.add('accounts');
      client.remove('accounts');
      expect(last(sockets).readyState).toBe(1);
    });

    it('a manifest.changed frame tells the sink', () => {
      const { sockets, client, calls } = withManifest();
      client.start();
      last(sockets).serverOpen();
      last(sockets).serverSend({ type: 'manifest.changed' });
      expect(calls).toEqual(['open:true', 'stale']);
    });

    it('a server resync and a reconnect tell the sink', () => {
      const { clock, sockets, client, calls } = withManifest();
      client.start();
      last(sockets).serverOpen();
      last(sockets).serverSend({ type: 'resync' });
      expect(calls).toEqual(['open:true', 'stale']);

      last(sockets).serverClose(1006);
      expect(calls.at(-1)).toBe('open:false');
      clock.advance(1000);
      last(sockets).serverOpen();
      expect(calls.slice(-2)).toEqual(['open:true', 'stale']);
    });

    it('stop closes the kept socket and never reconnects', () => {
      const { clock, sockets, client } = withManifest();
      client.start();
      last(sockets).serverOpen();
      client.stop();
      clock.advance(60_000);
      expect(sockets).toHaveLength(1);
    });
  });
});
