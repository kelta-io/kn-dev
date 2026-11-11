import type { AdmittedView, ViewRead } from '@kn/blocks/view-runtime';
import { ApiError } from '@kn/sdk';
import { describe, expect, it, vi } from 'vitest';
import { type FakeSocket, fakeSockets, ManualClock } from '../testing/realtime.ts';
import { RealtimeClient, type RealtimeSink } from './client.ts';
import {
  ACK_TIMEOUT_MS,
  READMIT_BACKOFF_MS,
  READMIT_BOUND_MS,
  recheckMs,
  ViewGate,
  type ViewGateDeps,
} from './viewGate.ts';

const LEASE = '00000000-0000-7000-8000-00000000000a';
const OTHER_LEASE = '00000000-0000-7000-8000-00000000000b';
const RECHECK = 60_000;

function admitted(area: 'app' | 'setup', contentHash = 'a'.repeat(64)): ViewRead {
  const view = { name: 'core.sample', area, contentHash } as AdmittedView;
  return { kind: 'view', view };
}

/** A read that failed in passing: a `503`, as while the replica's authorization converges. */
const BUSY: ViewRead = { kind: 'unavailable', error: new ApiError({ kind: 'http', status: 503 }) };
const TIMED_OUT: ViewRead = { kind: 'unavailable', error: new ApiError({ kind: 'timeout' }) };
const UNREACHED: ViewRead = { kind: 'unavailable', error: new ApiError({ kind: 'network' }) };
/** A read that failed for good: a `500`. */
const BROKEN: ViewRead = { kind: 'unavailable', error: new ApiError({ kind: 'http', status: 500 }) };

interface Read {
  readonly signal: AbortSignal;
  answer(read: ViewRead): Promise<void>;
  fail(): Promise<void>;
}

const flushed = () => Promise.resolve().then(() => Promise.resolve());

function stack(over: Partial<ViewGateDeps> = {}) {
  const clock = new ManualClock();
  const { sockets, create } = fakeSockets();
  const sink: RealtimeSink = { recordChanged: vi.fn(), collectionStale: vi.fn(), collectionDropped: vi.fn() };
  let next = 0;
  const client = new RealtimeClient({
    url: 'wss://example.test/example/ws/realtime',
    createSocket: create,
    token: { accessToken: () => 'token', refresh: () => Promise.resolve(true) },
    sink,
    setTimeout: clock.setTimeout,
    clearTimeout: clock.clearTimeout,
    random: () => 0,
    uuid: () => {
      next += 1;
      return `00000000-0000-4000-8000-${String(next).padStart(12, '0')}`;
    },
  });
  const reads: Read[] = [];
  const onDenied = vi.fn();
  const gate = new ViewGate({
    view: 'core.sample',
    read: (signal) =>
      new Promise<ViewRead>((resolve, reject) => {
        reads.push({
          signal,
          answer: (read) => {
            resolve(read);
            return flushed();
          },
          fail: () => {
            reject(new Error('thrown'));
            return flushed();
          },
        });
      }),
    watch: client,
    setupRoute: false,
    refuseSetup: false,
    recheckMs: RECHECK,
    setTimeout: clock.setTimeout,
    clearTimeout: clock.clearTimeout,
    // The top of the jitter: each backoff waits its whole delay, so the tests can count it.
    random: () => 1,
    flush: (update) => update(),
    onDenied,
    ...over,
  });
  return { gate, client, clock, sockets, reads, onDenied };
}

/** The ids `socket` subscribed, in order. */
function subscriptions(socket: FakeSocket): string[] {
  return socket.sent
    .map((frame) => frame as { type: string; subscriptionId: string })
    .filter((frame) => frame.type === 'view.subscribe')
    .map((frame) => frame.subscriptionId);
}

/** The ids the newest socket subscribed once open, if it is still open. */
function watching(sockets: readonly FakeSocket[]): string[] {
  const socket = sockets.at(-1) as FakeSocket;
  if (socket.readyState !== 1) {
    if (socket.readyState === 0) {
      socket.serverOpen();
    } else {
      return [];
    }
  }
  return subscriptions(socket);
}

const frame = (type: string, subscriptionId: string | undefined, sequence: string, extra: object = {}) => ({
  type,
  subscriptionId,
  watchGeneration: LEASE,
  sequence,
  ...extra,
});

/** Started, the socket open, and the last watch acknowledged and painted. */
async function painted(over: Partial<ViewGateDeps> = {}) {
  const parts = stack(over);
  parts.gate.start();
  const socket = parts.sockets[0] as FakeSocket;
  socket.serverOpen();
  const id = subscriptions(socket)[0];
  socket.serverSend(frame('view.subscribed', id, '1'));
  await parts.reads[0]?.answer(admitted('app'));
  expect(parts.gate.snapshot().kind).toBe('open');
  return { ...parts, socket, id };
}

describe('app views', () => {
  it('view_realtime_gap_revocation', async () => {
    // No definition is asked for before the ack.
    const fresh = stack();
    fresh.gate.start();
    (fresh.sockets[0] as FakeSocket).serverOpen();
    expect(fresh.reads).toHaveLength(0);
    expect(fresh.gate.snapshot().kind).toBe('loading');

    // Older frames and a duplicate ack change nothing.
    const { gate, socket, id, reads } = await painted();
    socket.serverSend(frame('view.invalidated', id, '1', { reason: 'access' }));
    socket.serverSend(frame('view.subscribed', id, '2'));
    expect(gate.snapshot().kind).toBe('open');
    expect(reads).toHaveLength(1);

    // A gap closes at once, and the fresh admission uses a new id.
    socket.serverSend(frame('view.invalidated', id, '3', { reason: 'refresh' }));
    expect(gate.snapshot().kind).toBe('loading');
    const ids = subscriptions(socket);
    expect(ids).toHaveLength(2);
    expect(ids[1]).not.toBe(id);
    expect(socket.sent).toContainEqual({ type: 'view.unsubscribe', subscriptionId: id });

    // A retired id cannot reopen, even with a larger sequence.
    socket.serverSend(frame('view.subscribed', id, '99'));
    expect(reads).toHaveLength(1);
    expect(gate.snapshot().kind).toBe('loading');

    // Only the new ack reads, and a response of the closed generation lands nowhere.
    socket.serverSend(frame('view.subscribed', ids[1], '1'));
    expect(reads).toHaveLength(2);
    socket.serverSend(frame('view.unavailable', ids[1], '2'));
    expect(reads[1]?.signal.aborted).toBe(true);
    await reads[1]?.answer(admitted('app'));
    expect(gate.snapshot().kind).toBe('loading');
  });

  it.each([
    ['refresh', (id?: string) => frame('view.invalidated', id, '2', { reason: 'refresh' })],
    ['access', (id?: string) => frame('view.invalidated', id, '2', { reason: 'access' })],
    ['resync', (id?: string) => frame('view.invalidated', id, '2', { reason: 'resync' })],
    ['unavailable', (id?: string) => frame('view.unavailable', id, '2')],
    ['a malformed frame', (id?: string) => frame('view.invalidated', id, '2', { reason: 'other' })],
    ['an unknown family member', (id?: string) => frame('view.renamed', id, '2')],
    ['a sequence that is not decimal', (id?: string) => frame('view.unavailable', id, '02')],
    ['a sequence past i64', (id?: string) => frame('view.unavailable', id, '9223372036854775808')],
    ['a changed lease', (id?: string) => ({ ...frame('view.unavailable', id, '2'), watchGeneration: OTHER_LEASE })],
    ['a socket resync', () => ({ type: 'resync' })],
  ])('%s closes the gate and subscribes a new id', async (_, closing) => {
    const { gate, socket, id } = await painted();
    socket.serverSend(closing(id));
    expect(gate.snapshot().kind).toBe('loading');
    expect(subscriptions(socket)).toHaveLength(2);
  });

  it('a denial is final: not-found, the drafts end, and nothing subscribes again', async () => {
    const { gate, socket, id, onDenied, reads } = await painted();
    socket.serverSend(frame('view.denied', id, '2', { code: 'VIEW_NOT_FOUND' }));
    expect(gate.snapshot().kind).toBe('not-found');
    expect(onDenied).toHaveBeenCalled();
    expect(subscriptions(socket)).toHaveLength(1);
    expect(reads).toHaveLength(1);
  });

  it('a disconnect closes; the reconnect admits under a new id, after the backoff', async () => {
    const { gate, socket, sockets, clock, reads } = await painted();
    socket.serverClose(1006);
    expect(gate.snapshot().kind).toBe('loading');
    expect(sockets).toHaveLength(1);
    clock.advance(1_000);
    expect(sockets).toHaveLength(2);
    const next = sockets[1] as FakeSocket;
    next.serverOpen();
    const [id] = subscriptions(next);
    next.serverSend(frame('view.subscribed', id, '1'));
    await reads[1]?.answer(admitted('app'));
    expect(gate.snapshot().kind).toBe('open');
  });

  it('a token change closes, and the old socket cannot ack the new watch', async () => {
    const { gate, client, socket, sockets, reads } = await painted();
    client.tokenChanged();
    expect(gate.snapshot().kind).toBe('loading');
    expect(subscriptions(socket)).toHaveLength(1);
    const next = sockets[1] as FakeSocket;
    next.serverOpen();
    const [id] = subscriptions(next);
    socket.serverSend(frame('view.subscribed', id, '1'));
    expect(reads).toHaveLength(1);
    next.serverSend(frame('view.subscribed', id, '1'));
    expect(reads).toHaveLength(2);
  });

  it('a server without the family stays unavailable: no poll, no read, no downgrade', () => {
    const { gate, sockets, clock, reads } = stack();
    gate.start();
    const socket = sockets[0] as FakeSocket;
    socket.serverOpen();
    socket.serverSend({ type: 'error', code: 'UNKNOWN_TYPE', detail: 'Unknown message type: view.subscribe' });
    expect(gate.snapshot().kind).toBe('error');
    clock.advance(10 * RECHECK);
    expect(subscriptions(socket)).toHaveLength(1);
    expect(reads).toHaveLength(0);
  });

  it('no ack shows view-error at the bound, and a late ack still admits', async () => {
    const { gate, sockets, clock, reads } = stack();
    gate.start();
    const socket = sockets[0] as FakeSocket;
    socket.serverOpen();
    clock.advance(ACK_TIMEOUT_MS);
    expect(gate.snapshot().kind).toBe('error');
    expect(reads).toHaveLength(0);
    socket.serverSend(frame('view.subscribed', subscriptions(socket)[0], '1'));
    await reads[0]?.answer(admitted('app'));
    expect(gate.snapshot().kind).toBe('open');
  });

  it('a tab without a socket shows view-error and reads nothing', () => {
    const { gate, reads } = stack({ watch: null });
    gate.start();
    expect(gate.snapshot().kind).toBe('error');
    expect(reads).toHaveLength(0);
  });

  it('the generic route refuses a setup view, the same as a missing one', async () => {
    const { gate, sockets, reads } = stack({ refuseSetup: true });
    gate.start();
    const socket = sockets[0] as FakeSocket;
    socket.serverOpen();
    socket.serverSend(frame('view.subscribed', subscriptions(socket)[0], '1'));
    await reads[0]?.answer(admitted('setup'));
    expect(gate.snapshot().kind).toBe('not-found');
  });

  it('stopping retires the watch, aborts the read and lets the socket go', async () => {
    const { gate, sockets, reads } = stack();
    gate.start();
    const socket = sockets[0] as FakeSocket;
    socket.serverOpen();
    socket.serverSend(frame('view.subscribed', subscriptions(socket)[0], '1'));
    gate.stop();
    expect(reads[0]?.signal.aborted).toBe(true);
    expect(socket.closedWith).toBe(1000);
    await reads[0]?.answer(admitted('app'));
    expect(gate.snapshot().kind).toBe('loading');
  });
});

describe('setup views', () => {
  const setup = async (over: Partial<ViewGateDeps> = {}) => {
    const parts = stack({ setupRoute: true, ...over });
    parts.gate.start();
    await parts.reads[0]?.answer(admitted('setup'));
    return parts;
  };

  it('setup_view_paints_without_a_watch', async () => {
    // No socket at all, and a socket that never acks: both paint on the fresh read.
    const unwatched = await setup({ watch: null });
    expect(unwatched.gate.snapshot().kind).toBe('open');

    const { gate, sockets, clock, reads } = await setup();
    expect(gate.snapshot().kind).toBe('open');
    (sockets[0] as FakeSocket).serverSend({ type: 'error', code: 'UNKNOWN_TYPE', detail: 'x' });
    clock.advance(ACK_TIMEOUT_MS);
    expect(gate.snapshot().kind).toBe('open');

    // Re-admission runs at each tick, socket up or down.
    clock.advance(RECHECK);
    expect(reads).toHaveLength(2);
    await reads[1]?.answer(admitted('setup'));
    clock.advance(RECHECK);
    expect(reads).toHaveLength(3);
  });

  it('failed_tick_closes_the_gate', async () => {
    const notFound = await setup();
    notFound.clock.advance(RECHECK);
    await notFound.reads[1]?.answer({ kind: 'not-found' });
    expect(notFound.gate.snapshot().kind).toBe('not-found');

    const unavailable = await setup();
    unavailable.clock.advance(RECHECK);
    await unavailable.reads[1]?.answer(BROKEN);
    expect(unavailable.gate.snapshot().kind).toBe('error');

    const thrown = await setup();
    thrown.clock.advance(RECHECK);
    await thrown.reads[1]?.fail();
    expect(thrown.gate.snapshot().kind).toBe('error');

    // No tick runs behind a closed gate; Retry is what admits again.
    thrown.clock.advance(10 * RECHECK);
    expect(thrown.reads).toHaveLength(2);
    thrown.gate.retry();
    expect(thrown.reads).toHaveLength(3);
    await thrown.reads[2]?.answer(admitted('setup'));
    expect(thrown.gate.snapshot().kind).toBe('open');
  });

  it('setup_watch_ignores_an_unrelated_event', async () => {
    const { gate, sockets, reads } = await setup();
    const before = gate.snapshot();
    const socket = sockets[0] as FakeSocket;
    socket.serverOpen();
    const [id] = subscriptions(socket);
    socket.serverSend(frame('view.subscribed', id, '1'));
    socket.serverSend({ type: 'record.changed', collection: 'tasks', recordId: 'r', op: 'updated' });
    socket.serverSend(frame('view.invalidated', '00000000-0000-4000-8000-0000000000ff', '2', { reason: 'access' }));
    expect(gate.snapshot()).toBe(before);
    expect(reads).toHaveLength(1);
    expect(subscriptions(socket)).toHaveLength(1);
  });

  it('refresh_keeps_the_tree', async () => {
    const { gate, sockets, reads } = await setup();
    const socket = sockets[0] as FakeSocket;
    socket.serverOpen();
    const before = gate.snapshot();
    const refresh = (id: string | undefined, sequence: string) =>
      socket.serverSend(frame('view.invalidated', id, sequence, { reason: 'refresh' }));
    const [first] = subscriptions(socket);
    socket.serverSend(frame('view.subscribed', first, '1'));
    refresh(first, '2');

    // The tree stays while the read runs, and an equal hash changes nothing.
    expect(gate.snapshot()).toBe(before);
    expect(subscriptions(socket)).toHaveLength(2);
    await reads[1]?.answer(admitted('setup'));
    expect(gate.snapshot()).toBe(before);

    // A new definition replaces it in place, with no loading state between.
    const second = subscriptions(socket)[1];
    socket.serverSend(frame('view.subscribed', second, '1'));
    refresh(second, '2');
    expect(gate.snapshot()).toBe(before);
    await reads[2]?.answer(admitted('setup', 'b'.repeat(64)));
    expect(gate.snapshot()).toMatchObject({ kind: 'open', view: { contentHash: 'b'.repeat(64) } });
  });

  it('resync_keeps_the_tree', async () => {
    const { gate, sockets, reads } = await setup();
    const socket = sockets[0] as FakeSocket;
    socket.serverOpen();
    const before = gate.snapshot();
    const [first] = subscriptions(socket);
    socket.serverSend(frame('view.subscribed', first, '1'));
    socket.serverSend(frame('view.invalidated', first, '2', { reason: 'resync' }));

    // The replica lost its proof of currency, not the viewer their access: the tree stays while a
    // fresh render re-admits under a new id, and an equal hash changes nothing.
    expect(gate.snapshot()).toBe(before);
    expect(subscriptions(socket)).toHaveLength(2);
    expect(reads).toHaveLength(2);
    await reads[1]?.answer(admitted('setup'));
    expect(gate.snapshot()).toBe(before);
  });

  it.each([
    ['a 404 unmounts', (read: Read) => read.answer({ kind: 'not-found' }), 'not-found'],
    ['a 500 closes', (read: Read) => read.answer(BROKEN), 'error'],
    ['a read that throws closes', (read: Read) => read.fail(), 'error'],
    ['a 503 keeps the tree', (read: Read) => read.answer(BUSY), 'open'],
    ['a network failure keeps the tree', (read: Read) => read.answer(UNREACHED), 'open'],
  ])('after a resync, %s as a tick does', async (_, answer, kind) => {
    const { gate, sockets, reads } = await setup();
    const socket = sockets[0] as FakeSocket;
    socket.serverOpen();
    socket.serverSend(frame('view.invalidated', subscriptions(socket)[0], '1', { reason: 'resync' }));
    expect(gate.snapshot().kind).toBe('open');
    await answer(reads[1] as Read);
    expect(gate.snapshot().kind).toBe(kind);
  });

  it('resync_read_is_bounded', async () => {
    // A fast tick must not restart the read: the bound holds from the resync, not from a tick.
    const { gate, sockets, clock, reads } = await setup({ recheckMs: 1_000 });
    const socket = sockets[0] as FakeSocket;
    socket.serverOpen();
    socket.serverSend(frame('view.invalidated', subscriptions(socket)[0], '1', { reason: 'resync' }));
    clock.advance(READMIT_BOUND_MS - 1);
    expect(gate.snapshot().kind).toBe('open');
    expect(reads).toHaveLength(2);
    expect(reads[1]?.signal.aborted).toBe(false);
    clock.advance(1);
    expect(gate.snapshot().kind).toBe('error');
    expect(reads[1]?.signal.aborted).toBe(true);
    // A late 200 cannot paint behind the closed gate.
    await reads[1]?.answer(admitted('setup'));
    expect(gate.snapshot().kind).toBe('error');
  });

  it('an answered resync ends the bound, and the tick runs again', async () => {
    const { gate, sockets, clock, reads } = await setup();
    const socket = sockets[0] as FakeSocket;
    socket.serverOpen();
    socket.serverSend(frame('view.invalidated', subscriptions(socket)[0], '1', { reason: 'resync' }));
    await reads[1]?.answer(admitted('setup'));
    clock.advance(READMIT_BOUND_MS);
    expect(gate.snapshot().kind).toBe('open');
    clock.advance(RECHECK - READMIT_BOUND_MS);
    expect(reads).toHaveLength(3);
  });

  it('after a resync, a new definition replaces the tree in place', async () => {
    const { gate, sockets, reads } = await setup();
    const socket = sockets[0] as FakeSocket;
    socket.serverOpen();
    socket.serverSend(frame('view.invalidated', subscriptions(socket)[0], '1', { reason: 'resync' }));
    expect(gate.snapshot().kind).toBe('open');
    await reads[1]?.answer(admitted('setup', 'b'.repeat(64)));
    expect(gate.snapshot()).toMatchObject({ kind: 'open', view: { contentHash: 'b'.repeat(64) } });
  });

  it('after a resync, a denial on the new watch unmounts at once', async () => {
    const { gate, sockets, onDenied } = await setup();
    const socket = sockets[0] as FakeSocket;
    socket.serverOpen();
    socket.serverSend(frame('view.invalidated', subscriptions(socket)[0], '1', { reason: 'resync' }));
    socket.serverSend(frame('view.denied', subscriptions(socket)[1], '2', { code: 'VIEW_NOT_FOUND' }));
    expect(gate.snapshot().kind).toBe('not-found');
    expect(onDenied).toHaveBeenCalled();
  });

  it('access unmounts at once, then a fresh read paints', async () => {
    const { gate, sockets, reads } = await setup();
    const socket = sockets[0] as FakeSocket;
    socket.serverOpen();
    socket.serverSend(frame('view.invalidated', subscriptions(socket)[0], '1', { reason: 'access' }));
    expect(gate.snapshot().kind).toBe('loading');
    await reads[1]?.answer(admitted('setup'));
    expect(gate.snapshot().kind).toBe('open');
  });

  it('transient_failure_keeps_the_tree', async () => {
    // A tick answers 503 while the replica's authorization converges: the tree stays, the read runs
    // again after a backoff that doubles, and the first 200 ends it. A tick runs again after it.
    const { gate, clock, reads } = await setup();
    const before = gate.snapshot();
    clock.advance(RECHECK);
    await reads[1]?.answer(BUSY);
    expect(gate.snapshot()).toBe(before);
    clock.advance(READMIT_BACKOFF_MS - 1);
    expect(reads).toHaveLength(2);
    clock.advance(1);
    expect(reads).toHaveLength(3);
    await reads[2]?.answer(TIMED_OUT);
    clock.advance(2 * READMIT_BACKOFF_MS - 1);
    expect(reads).toHaveLength(3);
    clock.advance(1);
    expect(reads).toHaveLength(4);
    await reads[3]?.answer(admitted('setup'));
    expect(gate.snapshot()).toBe(before);

    // The bound ended with the 200: nothing closes later, and the next failure backs off from the start.
    clock.advance(READMIT_BOUND_MS);
    expect(gate.snapshot()).toBe(before);
    clock.advance(RECHECK - READMIT_BOUND_MS);
    expect(reads).toHaveLength(5);
    await reads[4]?.answer(BUSY);
    clock.advance(READMIT_BACKOFF_MS);
    expect(reads).toHaveLength(6);
  });

  it('transient_failure_is_bounded', async () => {
    const { gate, clock, reads } = await setup();
    clock.advance(RECHECK);
    await reads[1]?.answer(BUSY);
    // Each re-read answers 503 again: the bound holds from the first failure, not from each read.
    for (let waited = 0; reads.length < 6; ) {
      const step = READMIT_BACKOFF_MS * 2 ** (reads.length - 2);
      clock.advance(step);
      waited += step;
      expect(waited).toBeLessThan(READMIT_BOUND_MS);
      await reads.at(-1)?.answer(BUSY);
    }
    // 500 + 1 000 + 2 000 + 4 000 ms of waits; the next would end past the bound.
    clock.advance(READMIT_BOUND_MS - 7_500 - 1);
    expect(gate.snapshot().kind).toBe('open');
    clock.advance(1);
    expect(gate.snapshot().kind).toBe('error');
    // Nothing runs behind the closed gate.
    clock.advance(10 * RECHECK);
    expect(reads).toHaveLength(6);
  });

  it('a fast tick does not restart a re-read: the backoff and the bound hold', async () => {
    const { gate, clock, reads } = await setup({ recheckMs: 100 });
    clock.advance(100);
    await reads[1]?.answer(BUSY);
    // Ticks are ten times faster than the first backoff: none runs while the re-read waits.
    clock.advance(READMIT_BACKOFF_MS - 1);
    expect(reads).toHaveLength(2);
    clock.advance(1);
    expect(reads).toHaveLength(3);
    clock.advance(READMIT_BOUND_MS - READMIT_BACKOFF_MS - 1);
    expect(reads).toHaveLength(3);
    expect(gate.snapshot().kind).toBe('open');
    clock.advance(1);
    expect(gate.snapshot().kind).toBe('error');
  });

  it('the backoff is jittered over its upper half', async () => {
    const { clock, reads } = await setup({ random: () => 0 });
    clock.advance(RECHECK);
    await reads[1]?.answer(BUSY);
    clock.advance(READMIT_BACKOFF_MS / 2 - 1);
    expect(reads).toHaveLength(2);
    clock.advance(1);
    expect(reads).toHaveLength(3);
  });

  it.each([
    ['a 404 unmounts', (read: Read) => read.answer({ kind: 'not-found' }), 'not-found'],
    ['a 500 closes', (read: Read) => read.answer(BROKEN), 'error'],
  ])('while a transient failure is re-read, %s at once', async (_, answer, kind) => {
    const { gate, clock, reads } = await setup();
    clock.advance(RECHECK);
    await reads[1]?.answer(BUSY);
    clock.advance(READMIT_BACKOFF_MS);
    await answer(reads[2] as Read);
    expect(gate.snapshot().kind).toBe(kind);
  });

  it('a first read that fails in passing is not a tree to keep: view-error', async () => {
    const { gate, reads } = stack({ setupRoute: true });
    gate.start();
    await reads[0]?.answer(BUSY);
    expect(gate.snapshot().kind).toBe('error');
  });

  it('unavailable_keeps_the_tree', async () => {
    // The watch answers `view.unavailable` while the replica converges: the tree stays, the render
    // re-admits it within the bound, and the view is watched again after a backoff.
    const { gate, sockets, clock, reads } = await setup();
    const socket = sockets[0] as FakeSocket;
    socket.serverOpen();
    const before = gate.snapshot();
    const [first] = subscriptions(socket);
    socket.serverSend(frame('view.unavailable', first, '1'));
    expect(gate.snapshot()).toBe(before);
    expect(reads).toHaveLength(2);
    await reads[1]?.answer(BUSY);
    expect(gate.snapshot()).toBe(before);
    clock.advance(READMIT_BACKOFF_MS - 1);
    expect(watching(sockets)).toEqual([]);
    clock.advance(1);
    // This tab watched nothing else, so its socket closed; the new watch opens one.
    expect(reads).toHaveLength(3);
    const [second] = watching(sockets);
    expect(second).not.toBe(first);
    (sockets.at(-1) as FakeSocket).serverSend(frame('view.subscribed', second, '1'));
    await reads[2]?.answer(admitted('setup'));
    expect(gate.snapshot()).toBe(before);
    clock.advance(READMIT_BOUND_MS);
    expect(gate.snapshot()).toBe(before);
  });

  it('unavailable again waits longer before the next watch', async () => {
    const { gate, sockets, clock, reads } = await setup();
    const socket = sockets[0] as FakeSocket;
    socket.serverOpen();
    socket.serverSend(frame('view.unavailable', subscriptions(socket)[0], '1'));
    await reads[1]?.answer(admitted('setup'));
    clock.advance(READMIT_BACKOFF_MS);
    const [second] = watching(sockets);
    (sockets.at(-1) as FakeSocket).serverSend(frame('view.unavailable', second, '1'));
    clock.advance(2 * READMIT_BACKOFF_MS - 1);
    expect(watching(sockets)).toEqual([]);
    clock.advance(1);
    expect(watching(sockets)).toHaveLength(1);
    expect(gate.snapshot().kind).toBe('open');
  });

  it('unavailable again, with no 200 between, does not restart the bound', async () => {
    const { gate, sockets, clock, reads } = await setup();
    const socket = sockets[0] as FakeSocket;
    socket.serverOpen();
    socket.serverSend(frame('view.unavailable', subscriptions(socket)[0], '1'));
    await reads[1]?.answer(BUSY);
    clock.advance(READMIT_BACKOFF_MS);
    // The re-watch and the re-read run; the new watch is unavailable too, while the read still runs.
    (sockets.at(-1) as FakeSocket).serverSend(frame('view.unavailable', watching(sockets)[0], '1'));
    expect(reads).toHaveLength(3);
    expect(reads[2]?.signal.aborted).toBe(false);
    clock.advance(READMIT_BOUND_MS - READMIT_BACKOFF_MS - 1);
    expect(gate.snapshot().kind).toBe('open');
    clock.advance(1);
    expect(gate.snapshot().kind).toBe('error');
  });

  it('unavailable while a re-read waits does not read early', async () => {
    const { sockets, clock, reads } = await setup();
    const socket = sockets[0] as FakeSocket;
    socket.serverOpen();
    clock.advance(RECHECK);
    await reads[1]?.answer(BUSY);
    socket.serverSend(frame('view.unavailable', subscriptions(socket)[0], '1'));
    expect(reads).toHaveLength(2);
    clock.advance(READMIT_BACKOFF_MS);
    expect(reads).toHaveLength(3);
  });

  it('unavailable with no answer by the bound closes', async () => {
    const { gate, sockets, clock, reads } = await setup();
    const socket = sockets[0] as FakeSocket;
    socket.serverOpen();
    socket.serverSend(frame('view.unavailable', subscriptions(socket)[0], '1'));
    clock.advance(READMIT_BOUND_MS - 1);
    expect(gate.snapshot().kind).toBe('open');
    clock.advance(1);
    expect(gate.snapshot().kind).toBe('error');
    expect(reads[1]?.signal.aborted).toBe(true);
  });

  it.each([
    ['access', { reason: 'access' }, 'view.invalidated', 'loading'],
    ['denied', { code: 'VIEW_NOT_FOUND' }, 'view.denied', 'not-found'],
  ])('while re-admitting, %s unmounts at once and ends the bound', async (_, extra, type, kind) => {
    const { gate, sockets, clock, reads } = await setup();
    const socket = sockets[0] as FakeSocket;
    socket.serverOpen();
    socket.serverSend(frame('view.invalidated', subscriptions(socket)[0], '1', { reason: 'resync' }));
    await reads[1]?.answer(BUSY);
    socket.serverSend(frame(type, subscriptions(socket)[1], '1', extra));
    expect(gate.snapshot().kind).toBe(kind);
    // A later re-admission is not closed by the old bound.
    await reads.at(-1)?.answer(admitted('setup'));
    clock.advance(READMIT_BOUND_MS);
    expect(gate.snapshot().kind).toBe(kind === 'loading' ? 'open' : 'not-found');
  });

  it('denied unmounts at once, and a lost socket costs nothing', async () => {
    const { gate, sockets, clock, onDenied } = await setup();
    const socket = sockets[0] as FakeSocket;
    socket.serverOpen();
    socket.serverClose(1006);
    expect(gate.snapshot().kind).toBe('open');
    clock.advance(1_000);
    const next = sockets[1] as FakeSocket;
    next.serverOpen();
    next.serverSend(frame('view.denied', subscriptions(next)[0], '1', { code: 'VIEW_NOT_FOUND' }));
    expect(gate.snapshot().kind).toBe('not-found');
    expect(onDenied).toHaveBeenCalled();
  });

  it('a setup hint never widens an app view: it waits for the ack and a read after it', async () => {
    const { gate, sockets, reads } = stack({ setupRoute: true });
    gate.start();
    await reads[0]?.answer(admitted('app'));
    expect(gate.snapshot().kind).toBe('loading');
    const socket = sockets[0] as FakeSocket;
    socket.serverOpen();
    socket.serverSend(frame('view.subscribed', subscriptions(socket)[0], '1'));
    expect(reads).toHaveLength(2);
    await reads[1]?.answer(admitted('app'));
    expect(gate.snapshot().kind).toBe('open');
  });
});

describe('recheckMs', () => {
  it('reads the setting, defaults to 60 seconds and stops at the ceiling', () => {
    expect(recheckMs(30)).toBe(30_000);
    expect(recheckMs(undefined)).toBe(60_000);
    expect(recheckMs('30')).toBe(60_000);
    expect(recheckMs(0)).toBe(60_000);
    expect(recheckMs(9_000)).toBe(300_000);
  });
});
