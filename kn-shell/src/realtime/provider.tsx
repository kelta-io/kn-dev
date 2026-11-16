// The realtime provider (spec p2/02 → Shell, S1, S2, S5, S6; R12, C13): one `RealtimeClient` per
// tab, reference-counted subscriptions through `useRealtimeCollection(name)`, and invalidation
// of React Query keys on each event. Events are invalidations only: nothing they carry is
// written into the cache (C2); the pages refetch through the record API.
import { recordKeys } from '@kn/sdk/react';
import { type QueryClient, useQueryClient } from '@tanstack/react-query';
import { createContext, type ReactNode, useContext, useEffect, useLayoutEffect, useMemo, useRef } from 'react';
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

/**
 * What a frame listener hears about one collection, after the provider's coalescing (S2): the
 * changes of the window, or `stale` after a gap or a `resync` (S3, C13). Frames name rows, never
 * their data (C2).
 */
export type CollectionFrames =
  | { readonly kind: 'changed'; readonly changes: readonly RecordChanged[] }
  | { readonly kind: 'stale' };

export type FrameListener = (frames: CollectionFrames) => void;

/** Hears a held collection's frames (kn-dev spec p3/12 C4, C10); the returned function stops it. */
export interface RealtimeFrames {
  listen(collection: string, listener: FrameListener): () => void;
}

/** Starts a view watch (spec p2/29 annex §5); the returned function retires it. */
export interface ViewWatchPort {
  watchView(view: string, listener: ViewWatchListener): () => void;
}

const RealtimeContext = createContext<Registry | null>(null);
const ViewWatchContext = createContext<ViewWatchPort | null>(null);

export interface InvalidatorDeps {
  readonly queryClient: QueryClient;
  readonly slug: string;
  readonly setTimeout: (callback: () => void, ms: number) => unknown;
  readonly clearTimeout: (handle: unknown) => void;
  /** Told each flushed window after its invalidations: the registry's frame listeners. */
  readonly frames?: (collection: string, frames: CollectionFrames) => void;
}

interface Pending {
  /** The whole collection: a gap or a `resync`. */
  all: boolean;
  readonly records: Set<string>;
  readonly changes: RecordChanged[];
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
    const entry = this.entry(event.collection);
    entry.records.add(event.recordId);
    entry.changes.push(event);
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
      changes: [],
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
      this.deps.frames?.(collection, { kind: 'stale' });
      return;
    }
    void queryClient.invalidateQueries({
      queryKey: [...recordKeys.collection(slug, collection), 'list'],
      refetchType: 'active',
    });
    for (const id of entry.records) {
      void queryClient.invalidateQueries({ queryKey: recordKeys.one(slug, collection, id), refetchType: 'active' });
    }
    this.deps.frames?.(collection, { kind: 'changed', changes: entry.changes });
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
 * collection to a new one (children's effects run before the provider's). Frame listeners hear
 * what the invalidator flushed; listening holds nothing by itself.
 */
export class Registry implements RealtimeRegistry, RealtimeFrames, ViewWatchPort {
  private readonly counts = new Map<string, number>();
  private readonly watches = new Set<HeldWatch>();
  private readonly listeners = new Map<string, Set<FrameListener>>();
  private target: RegistryTarget | null = null;

  listen(collection: string, listener: FrameListener): () => void {
    const set = this.listeners.get(collection) ?? new Set<FrameListener>();
    set.add(listener);
    this.listeners.set(collection, set);
    return () => {
      set.delete(listener);
      if (set.size === 0 && this.listeners.get(collection) === set) {
        this.listeners.delete(collection);
      }
    };
  }

  /** Hands a flushed window to the collection's listeners. */
  dispatch(collection: string, frames: CollectionFrames): void {
    for (const listener of [...(this.listeners.get(collection) ?? [])]) {
      listener(frames);
    }
  }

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
    const sink = new Invalidator({
      queryClient,
      slug,
      ...timers,
      frames: (collection, frames) => registry.dispatch(collection, frames),
    });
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
    <RealtimeRegistryProvider registry={registry} watch={enabled}>
      {children}
    </RealtimeRegistryProvider>
  );
}

/**
 * The registry's contexts: `RealtimeProvider` renders it over its own registry; a test renders it
 * over one it drives with `dispatch`. `watch` false: no view can be watched (S6).
 */
export function RealtimeRegistryProvider({
  registry,
  watch,
  children,
}: {
  readonly registry: Registry;
  readonly watch: boolean;
  readonly children?: ReactNode;
}): ReactNode {
  return (
    <RealtimeContext.Provider value={registry}>
      <ViewWatchContext.Provider value={watch ? registry : null}>{children}</ViewWatchContext.Provider>
    </RealtimeContext.Provider>
  );
}

/** The tab's registry, for the blocks' `realtime` (kn-dev spec p3/12); null outside a provider. */
export function useRealtimeRegistry(): (RealtimeRegistry & RealtimeFrames) | null {
  return useContext(RealtimeContext);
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

/**
 * Holds `collection` and hears its frames while the caller is mounted (kn-dev spec p3/12 C4, C10).
 * `listener` may change on every render: the latest one hears. `null` holds and hears nothing.
 */
export function useCollectionFrames(collection: string | null, listener: FrameListener): void {
  const registry = useContext(RealtimeContext);
  const latest = useRef(listener);
  useLayoutEffect(() => {
    latest.current = listener;
  });
  useEffect(() => {
    if (registry === null || collection === null || collection === '') {
      return undefined;
    }
    const release = registry.hold(collection);
    const stop = registry.listen(collection, (frames) => latest.current(frames));
    return () => {
      stop();
      release();
    };
  }, [registry, collection]);
}
