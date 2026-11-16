import { recordKeys } from '@kn/sdk/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, render } from '@testing-library/react';
import { createElement, type ReactNode } from 'react';
import { describe, expect, it, vi } from 'vitest';
import { fakeSockets, ManualClock } from '../testing/realtime.ts';
import type { TokenSource } from './client.ts';
import { COALESCE_MS, Invalidator, RealtimeProvider, Registry, useRealtimeCollection } from './provider.tsx';

const SLUG = 'acme-co';
const URL_ = 'wss://app.example.com/acme-co/ws/realtime';

function invalidator() {
  const clock = new ManualClock();
  const queryClient = new QueryClient();
  const invalidate = vi.spyOn(queryClient, 'invalidateQueries').mockResolvedValue();
  const sink = new Invalidator({
    queryClient,
    slug: SLUG,
    setTimeout: clock.setTimeout,
    clearTimeout: clock.clearTimeout,
  });
  const keys = (): unknown[] => invalidate.mock.calls.map(([filters]) => [filters?.queryKey, filters?.refetchType]);
  return { clock, sink, keys };
}

const changed = (collection: string, recordId: string) =>
  ({
    type: 'record.changed',
    collection,
    changeType: 'UPDATED',
    recordId,
    timestamp: '2026-11-02T10:15:30.123Z',
  }) as const;

describe('Invalidator', () => {
  it("invalidates the collection's list and record keys", () => {
    const { clock, sink, keys } = invalidator();
    sink.recordChanged(changed('orders', 'r1'));
    expect(keys()).toEqual([]);
    clock.advance(COALESCE_MS);
    expect(keys()).toEqual([
      [[...recordKeys.collection(SLUG, 'orders'), 'list'], 'active'],
      [recordKeys.one(SLUG, 'orders', 'r1'), 'active'],
    ]);
  });

  it('coalesces events per collection', () => {
    const { clock, sink, keys } = invalidator();
    sink.recordChanged(changed('orders', 'r1'));
    clock.advance(50);
    sink.recordChanged(changed('orders', 'r1'));
    sink.recordChanged(changed('orders', 'r2'));
    sink.recordChanged(changed('customers', 'c1'));
    clock.advance(50);
    // `orders` flushed once at 100 ms with both records; `customers` waits for its own window.
    expect(keys()).toEqual([
      [[...recordKeys.collection(SLUG, 'orders'), 'list'], 'active'],
      [recordKeys.one(SLUG, 'orders', 'r1'), 'active'],
      [recordKeys.one(SLUG, 'orders', 'r2'), 'active'],
    ]);
    clock.advance(50);
    expect(keys()).toHaveLength(5);
  });

  it('a stale collection invalidates everything under it once', () => {
    const { clock, sink, keys } = invalidator();
    sink.recordChanged(changed('orders', 'r1'));
    sink.collectionStale('orders');
    sink.collectionDropped('orders');
    clock.advance(COALESCE_MS);
    expect(keys()).toEqual([[recordKeys.collection(SLUG, 'orders'), 'active']]);
  });

  it('cancel drops what is queued', () => {
    const { clock, sink, keys } = invalidator();
    sink.recordChanged(changed('orders', 'r1'));
    sink.cancel();
    clock.advance(COALESCE_MS);
    expect(keys()).toEqual([]);
  });
});

describe('Registry', () => {
  it('subscriptions are reference-counted', () => {
    const target = { add: vi.fn(), remove: vi.fn(), watchView: vi.fn() };
    const registry = new Registry();
    const early = registry.hold('ui-routes');
    registry.attach(target);
    expect(target.add).toHaveBeenCalledWith('ui-routes');
    const first = registry.hold('orders');
    const second = registry.hold('orders');
    expect(target.add).toHaveBeenCalledTimes(2);
    first();
    first();
    expect(target.remove).not.toHaveBeenCalled();
    second();
    expect(target.remove).toHaveBeenCalledWith('orders');
    registry.attach(null);
    early();
    expect(target.remove).toHaveBeenCalledTimes(1);
  });
});

function Holder({ name }: { readonly name: string | null }): ReactNode {
  useRealtimeCollection(name);
  return null;
}

function mount(options: { enabled: boolean; names: (string | null)[] }) {
  const { sockets, create } = fakeSockets();
  const clock = new ManualClock();
  const token: TokenSource = { accessToken: () => 'token', refresh: async () => true };
  const listeners = new Set<() => void>();
  const tokenChanges = (listener: () => void) => {
    listeners.add(listener);
    return () => listeners.delete(listener);
  };
  const timers = { setTimeout: clock.setTimeout, clearTimeout: clock.clearTimeout };
  const random = (): number => 0;
  const queryClient = new QueryClient();
  const invalidate = vi.spyOn(queryClient, 'invalidateQueries').mockResolvedValue();
  const tree = (names: (string | null)[], enabled: boolean) =>
    createElement(
      QueryClientProvider,
      { client: queryClient },
      createElement(
        RealtimeProvider,
        {
          slug: SLUG,
          url: URL_,
          enabled,
          token,
          tokenChanges,
          createSocket: create,
          timers,
          random,
        },
        ...names.map((name, i) => createElement(Holder, { key: i, name })),
      ),
    );
  const view = render(tree(options.names, options.enabled));
  return {
    sockets,
    clock,
    invalidated: (): unknown[] => invalidate.mock.calls.map(([filters]) => filters?.queryKey),
    listeners,
    rerender: (names: (string | null)[], enabled = options.enabled) => view.rerender(tree(names, enabled)),
    unmount: () => view.unmount(),
  };
}

describe('RealtimeProvider', () => {
  it('no socket without API_ACCESS or a held collection', () => {
    expect(mount({ enabled: false, names: ['orders'] }).sockets).toHaveLength(0);
    const idle = mount({ enabled: true, names: [null] });
    expect(idle.sockets).toHaveLength(0);
    idle.rerender(['orders']);
    expect(idle.sockets).toHaveLength(1);
  });

  it('one socket for every holder; the last unmount closes it; unmount stops it', () => {
    const view = mount({ enabled: true, names: ['ui-routes', 'orders', 'orders'] });
    expect(view.sockets).toHaveLength(1);
    const socket = view.sockets[0];
    act(() => socket?.serverOpen());
    expect(socket?.sent).toEqual([
      { type: 'subscribe', collection: 'ui-routes' },
      { type: 'subscribe', collection: 'orders' },
    ]);
    view.rerender(['ui-routes']);
    expect(socket?.sent.at(-1)).toEqual({ type: 'unsubscribe', collection: 'orders' });
    expect(view.listeners.size).toBe(1);
    view.unmount();
    expect(socket?.closedWith).toBe(1000);
    expect(view.listeners.size).toBe(0);
  });

  it("the auth module's token change swaps the socket", () => {
    const view = mount({ enabled: true, names: ['orders'] });
    const old = view.sockets[0];
    act(() => {
      old?.serverOpen();
      old?.ackSubscribes();
    });
    for (const listener of view.listeners) {
      listener();
    }
    expect(view.sockets).toHaveLength(2);
  });

  it('resubscribes and invalidates on subscribed after a reconnect', () => {
    const view = mount({ enabled: true, names: ['orders'] });
    const first = view.sockets[0];
    act(() => {
      first?.serverOpen();
      first?.ackSubscribes();
      first?.serverClose(1006);
    });
    act(() => view.clock.advance(1000));
    const second = view.sockets[1];
    act(() => second?.serverOpen());
    expect(second?.sent).toEqual([{ type: 'subscribe', collection: 'orders' }]);
    expect(view.invalidated()).toEqual([]);
    act(() => {
      second?.ackSubscribes();
      view.clock.advance(COALESCE_MS);
    });
    expect(view.invalidated()).toEqual([recordKeys.collection(SLUG, 'orders')]);
  });

  it('resync invalidates every held collection', () => {
    const view = mount({ enabled: true, names: ['orders', 'customers'] });
    const socket = view.sockets[0];
    act(() => {
      socket?.serverOpen();
      socket?.ackSubscribes();
      socket?.serverSend({ type: 'resync' });
      view.clock.advance(COALESCE_MS);
    });
    expect(view.invalidated()).toEqual([
      recordKeys.collection(SLUG, 'orders'),
      recordKeys.collection(SLUG, 'customers'),
    ]);
  });

  it('forbidden drops the collection without retry', () => {
    const view = mount({ enabled: true, names: ['orders', 'secret'] });
    const socket = view.sockets[0];
    act(() => {
      socket?.serverOpen();
      socket?.serverSend({ type: 'subscribed', collection: 'orders' });
      socket?.serverSend({
        type: 'error',
        code: 'FORBIDDEN',
        detail: 'Insufficient permissions for read on secret',
        collection: 'secret',
      });
      view.clock.advance(60_000);
    });
    expect(socket?.sent).toEqual([
      { type: 'subscribe', collection: 'orders' },
      { type: 'subscribe', collection: 'secret' },
    ]);
    expect(view.sockets).toHaveLength(1);
    expect(view.invalidated()).toEqual([]);
  });

  it('losing API_ACCESS closes the socket', () => {
    const view = mount({ enabled: true, names: ['orders'] });
    view.rerender(['orders'], false);
    expect(view.sockets[0]?.closedWith).toBe(1000);
  });
});
