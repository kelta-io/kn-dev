// The realtime provider (spec p2/02 → Shell, S1, S2, S5, S6; R12, C13): one `RealtimeClient` per
// tab, reference-counted subscriptions through `useRealtimeCollection(name)`, and invalidation
// of React Query keys on each event. Events are invalidations only: nothing they carry is
// written into the cache (C2); the pages refetch through the record API.
import { recordKeys } from '@kn/sdk/react';
import { type QueryClient, useQueryClient } from '@tanstack/react-query';
import { createContext, type ReactNode, useContext, useEffect, useMemo } from 'react';
import {
  type ManifestSink,
  RealtimeClient,
  type RealtimeSink,
  type RecordChanged,
  type SocketFactory,
  type TokenSource,
} from './client.ts';
import type { ViewWatchListener } from './viewFrames.ts';

/** Events of one collection within this window refetch once (S2). */
export const COALESCE_MS = 100;

/** Subscribes the caller's collection; the returned function releases it. */
export interface RealtimeRegistry {
  hold(collection: string): () => void;
}

/** Starts a view watch (spec p2/29 annex §5); the returned function retires it. */
export interface ViewWatchPort {
  watchView(view: string, listener: ViewWatchListener): () => void;
}

const RealtimeContext = createContext<RealtimeRegistry | null>(null);
const ViewWatchContext = createContext<ViewWatchPort | null>(null);

export interface InvalidatorDeps {
  readonly queryClient: QueryClient;
  readonly slug: string;
  readonly setTimeout: (callback: () => void, ms: number) => unknown;
  readonly clearTimeout: (handle: unknown) => void;
}

interface Pending {
  /** The whole collection: a gap or a `resync`. */
  all: boolean;
  readonly records: Set<string>;
  readonly timer: unknown;
}

/**
 * Turns events into invalidations of the collection's list keys and the record's key
 * (`refetchType: 'active'`: what is on screen refetches, the rest is only marked stale),
 * coalesced per collection within `COALESCE_MS`.
 */
export class Invalidator implements RealtimeSink {
  private readonly pending = new Map<string, Pending>();

  constructor(private readonly deps: InvalidatorDeps) {}

  recordChanged(event: RecordChanged): void {
    this.entry(event.collection).records.add(event.recordId);
  }

  collectionStale(collection: string): void {
    this.entry(collection).all = true;
  }

  collectionDropped(collection: string): void {
    // S5: the page shows what its own reads answer; nothing to refetch here.
    void collection;
  }

  /** Drops what is queued (unmount): no refetch after the workspace is gone. */
  cancel(): void {
    for (const entry of this.pending.values()) {
      this.deps.clearTimeout(entry.timer);
    }
    this.pending.clear();
  }

  private entry(collection: string): Pending {
    const existing = this.pending.get(collection);
    if (existing !== undefined) {
      return existing;
    }
    const entry: Pending = {
      all: false,
      records: new Set(),
      timer: this.deps.setTimeout(() => this.flush(collection), COALESCE_MS),
    };
    this.pending.set(collection, entry);
    return entry;
  }

  private flush(collection: string): void {
    const entry = this.pending.get(collection);
    if (entry === undefined) {
      return;
    }
    this.pending.delete(collection);
    const { queryClient, slug } = this.deps;
    if (entry.all) {
      // Lists and records of the collection, and anything else keyed under it.
      void queryClient.invalidateQueries({ queryKey: recordKeys.collection(slug, collection), refetchType: 'active' });
      return;
    }
    void queryClient.invalidateQueries({
      queryKey: [...recordKeys.collection(slug, collection), 'list'],
      refetchType: 'active',
    });
    for (const id of entry.records) {
      void queryClient.invalidateQueries({ queryKey: recordKeys.one(slug, collection, id), refetchType: 'active' });
    }
  }
}

/** The part of `RealtimeClient` the registry drives. */
export type RegistryTarget = Pick<RealtimeClient, 'add' | 'remove' | 'watchView'>;

interface HeldWatch {
  readonly view: string;
  readonly listener: ViewWatchListener;
  retire: (() => void) | null;
}

/**
 * Reference counts over the tab's client: the first holder of a collection subscribes it, the
 * last one unsubscribes it (S1). The counts outlive a client: `attach` hands every held
 * collection to a new one (children's effects run before the provider's).
 */
export class Registry implements RealtimeRegistry, ViewWatchPort {
  private readonly counts = new Map<string, number>();
  private readonly watches = new Set<HeldWatch>();
  private target: RegistryTarget | null = null;

  attach(target: RegistryTarget | null): void {
    this.target = target;
    if (target === null) {
      for (const watch of this.watches) {
        watch.retire = null;
      }
      return;
    }
    for (const collection of this.counts.keys()) {
      target.add(collection);
    }
    for (const watch of this.watches) {
      this.startWatch(watch);
    }
  }

  /** A watch asked for before the client exists starts with it (children's effects run first). */
  watchView(view: string, listener: ViewWatchListener): () => void {
    const watch: HeldWatch = { view, listener, retire: null };
    this.watches.add(watch);
    this.startWatch(watch);
    return () => {
      this.watches.delete(watch);
      watch.retire?.();
    };
  }

  private startWatch(watch: HeldWatch): void {
    if (this.target === null || watch.retire !== null) {
      return;
    }
    watch.retire = this.target.watchView(watch.view, (event) => {
      if (event.kind !== 'acked') {
        this.watches.delete(watch);
      }
      watch.listener(event);
    });
  }

  hold(collection: string): () => void {
    const count = this.counts.get(collection) ?? 0;
    this.counts.set(collection, count + 1);
    if (count === 0) {
      this.target?.add(collection);
    }
    let released = false;
    return () => {
      if (released) {
        return;
      }
      released = true;
      const left = (this.counts.get(collection) ?? 1) - 1;
      if (left > 0) {
        this.counts.set(collection, left);
        return;
      }
      this.counts.delete(collection);
      this.target?.remove(collection);
    };
  }
}

/** The auth module's token-change feed: calls `listener` after each stored refresh (S4). */
export type TokenChanges = (listener: () => void) => () => void;

export interface RealtimeProviderProps {
  readonly slug: string;
  /** The socket URL (`realtimeUrl`). */
  readonly url: string;
  /** `false` without `API_ACCESS`: no socket at all (S6). */
  readonly enabled: boolean;
  readonly token: TokenSource;
  readonly tokenChanges: TokenChanges;
  /** The route manifest's watcher: it keeps the socket open for `manifest.changed` (spec p2/33). */
  readonly manifest?: ManifestSink;
  readonly createSocket?: SocketFactory;
  readonly timers?: Pick<InvalidatorDeps, 'setTimeout' | 'clearTimeout'>;
  readonly random?: () => number;
  readonly children?: ReactNode;
}

const browserSocket: SocketFactory = (url, protocols) => new WebSocket(url, protocols);
const browserTimers: Pick<InvalidatorDeps, 'setTimeout' | 'clearTimeout'> = {
  setTimeout: (callback, ms) => globalThis.setTimeout(callback, ms),
  clearTimeout: (handle) => globalThis.clearTimeout(handle as ReturnType<typeof setTimeout>),
};

/** Pass stable `token`, `tokenChanges` and `createSocket` (memoized): a new one restarts the socket. */
export function RealtimeProvider({
  slug,
  url,
  enabled,
  token,
  tokenChanges,
  manifest,
  createSocket = browserSocket,
  timers = browserTimers,
  random = Math.random,
  children,
}: RealtimeProviderProps): ReactNode {
  const queryClient = useQueryClient();
  const registry = useMemo(() => new Registry(), []);

  useEffect(() => {
    if (!enabled) {
      return undefined;
    }
    const sink = new Invalidator({ queryClient, slug, ...timers });
    const client = new RealtimeClient({
      url,
      createSocket,
      token,
      sink,
      random,
      ...timers,
      ...(manifest === undefined ? {} : { manifest }),
    });
    registry.attach(client);
    if (manifest !== undefined) {
      client.start();
    }
    const stopWatching = tokenChanges(() => client.tokenChanged());
    return () => {
      stopWatching();
      registry.attach(null);
      client.stop();
      sink.cancel();
    };
  }, [enabled, registry, queryClient, slug, url, createSocket, token, tokenChanges, manifest, timers, random]);

  return (
    <RealtimeContext.Provider value={registry}>
      <ViewWatchContext.Provider value={enabled ? registry : null}>{children}</ViewWatchContext.Provider>
    </RealtimeContext.Provider>
  );
}

/** The view watch of this tab; `null` when it opens no socket, so no view can be watched (S6). */
export function useViewWatch(): ViewWatchPort | null {
  return useContext(ViewWatchContext);
}

/**
 * Keeps `collection` subscribed while the calling component is mounted (S1). `null` holds
 * nothing. Outside a provider (tests, the anonymous pages) it does nothing.
 */
export function useRealtimeCollection(collection: string | null): void {
  const registry = useContext(RealtimeContext);
  useEffect(() => {
    if (registry === null || collection === null || collection === '') {
      return undefined;
    }
    return registry.hold(collection);
  }, [registry, collection]);
}
