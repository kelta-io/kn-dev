// The realtime socket of a tab (spec p2/02 → Shell, S1, S3–S6; D12). One socket to
// `/{slug}/ws/realtime` with the subprotocol `kn.realtime.v1`; the access token travels only as
// the `kn.bearer.<token>` subprotocol entry, read from the auth module's `TokenSource` when a
// socket opens and never kept, logged or put in the URL. The client holds the set of
// collections the tab subscribes to, reconnects with backoff, resubscribes and resyncs after a
// gap, re-authenticates after 4001 and swaps sockets make-before-break when the token is
// refreshed. It knows nothing of React Query: it reports what to refetch through `RealtimeSink`.
//
// View watches (spec p2/29 annex §5) ride the same socket and are single-use: every outcome but
// the ack retires the watch, so a later frame with its id reaches nobody. A watch belongs to the
// one socket it subscribed on; a token change retires every watch, and the old socket takes no
// new one, so an old-socket ack cannot open a gate.
import type { RealtimeClientMessage, RealtimeServerMessage } from '@kn/sdk';
import {
  readViewFrame,
  sequenceStep,
  type ViewFrame,
  type ViewWatchEvent,
  type ViewWatchListener,
} from './viewFrames.ts';

export const REALTIME_PROTOCOL = 'kn.realtime.v1';
export const BEARER_PROTOCOL_PREFIX = 'kn.bearer.';

/** Close codes the client acts on (spec p2/02 → Close codes). */
export const CLOSE_NORMAL = 1000;
export const CLOSE_SERVICE_RESTART = 1012;
export const CLOSE_REAUTHENTICATE = 4001;

export const BACKOFF_BASE_MS = 1_000;
export const BACKOFF_MAX_MS = 30_000;
export const RESTART_JITTER_MS = 5_000;

/** Error codes that drop the collection without a retry (S5); the page shows what its reads answer. */
const DROPPING_ERRORS: ReadonlySet<string> = new Set(['FORBIDDEN', 'NOT_FOUND', 'SUBSCRIPTION_LIMIT']);

/** An `error` with no collection answers a watch still waiting for its ack: the server cannot serve it. */
const WATCH_REFUSALS: ReadonlySet<string> = new Set(['UNKNOWN_TYPE', 'INVALID_MESSAGE', 'SUBSCRIPTION_LIMIT']);

/**
 * The wait before reconnect attempt `attempt` (0 for the first): full jitter over a ceiling that
 * doubles from 1 s to 30 s (R13, S3).
 */
export function backoffDelay(attempt: number, random: () => number): number {
  const ceiling = Math.min(BACKOFF_MAX_MS, BACKOFF_BASE_MS * 2 ** Math.max(0, attempt));
  return Math.floor(random() * ceiling);
}

/** After `1012` (a replica shutting down): at once, spread over 0–5 s so the tabs do not stampede. */
export function restartDelay(random: () => number): number {
  return Math.floor(random() * RESTART_JITTER_MS);
}

/** The socket URL: the API origin's scheme as `ws`/`wss`, then `/{slug}/ws/realtime`. No query. */
export function realtimeUrl(origin: string, slug: string): string {
  const url = new URL(origin);
  url.protocol = url.protocol === 'https:' ? 'wss:' : 'ws:';
  url.pathname = `/${encodeURIComponent(slug)}/ws/realtime`;
  url.search = '';
  url.hash = '';
  return url.toString();
}

/** The part of `WebSocket` the client uses. */
export interface SocketLike {
  readonly readyState: number;
  onopen: ((event: Event) => void) | null;
  onmessage: ((event: MessageEvent) => void) | null;
  onclose: ((event: CloseEvent) => void) | null;
  onerror: ((event: Event) => void) | null;
  send(data: string): void;
  close(code?: number, reason?: string): void;
}

export type SocketFactory = (url: string, protocols: string[]) => SocketLike;

const OPEN = 1;

/** The auth module's side: the current access token, and a refresh after 4001 (S4). */
export interface TokenSource {
  accessToken(): string | undefined;
  /** `true` once a fresh access token is stored. */
  refresh(): Promise<boolean>;
}

export type RecordChanged = Extract<RealtimeServerMessage, { type: 'record.changed' }>;

/** What the provider does with what arrives: invalidate React Query keys. */
export interface RealtimeSink {
  /** One record changed in a held collection (S2). */
  recordChanged(event: RecordChanged): void;
  /** Everything the tab shows of the collection may be stale: after a gap or a `resync` (S3, C13). */
  collectionStale(collection: string): void;
  /** The server refused the collection (S5); the client will not subscribe it again. */
  collectionDropped(collection: string): void;
}

/** What the route manifest's watcher hears from the socket (spec p2/33 R26, R27). */
export interface ManifestSink {
  /** A `manifest.changed` frame, a resync or a reconnect: the table may be behind. */
  stale(): void;
  /** The socket came up, or went down with no other to take over. */
  connection(open: boolean): void;
}

export interface RealtimeClientDeps {
  readonly url: string;
  readonly createSocket: SocketFactory;
  readonly token: TokenSource;
  readonly sink: RealtimeSink;
  readonly setTimeout: (callback: () => void, ms: number) => unknown;
  readonly clearTimeout: (handle: unknown) => void;
  readonly random: () => number;
  /** A fresh watch id (default `crypto.randomUUID`). */
  readonly uuid?: () => string;
  /** Given, the socket stays open with nothing subscribed: the frame reaches every socket (R26). */
  readonly manifest?: ManifestSink;
}

interface Connection {
  readonly socket: SocketLike;
  /** Collections this socket asked for and has not had answered. */
  readonly pending: Set<string>;
  /** Opened after an earlier socket of this client: its `subscribed` answers resync (C13). */
  resync: boolean;
  /** `open` arrived and every held collection was asked for. */
  opened: boolean;
  /** A token change passed this socket: it takes no new view watch (annex §5). */
  viewsClosed?: boolean;
}

interface ViewWatch {
  readonly id: string;
  readonly view: string;
  readonly listener: ViewWatchListener;
  /** The socket it subscribed on; `null` until one can take it. */
  connection: Connection | null;
  /** The ack's lease and the last frame's sequence. */
  generation: string | null;
  sequence: string | null;
}

export class RealtimeClient {
  private readonly held = new Set<string>();
  /** Refused by the server (S5): never subscribed again while this client lives. */
  private readonly dropped = new Set<string>();
  private readonly watches = new Map<string, ViewWatch>();
  private current: Connection | null = null;
  /** The make-before-break candidate opened with a refreshed token (S4). */
  private next: Connection | null = null;
  private timer: unknown = null;
  private attempt = 0;
  private hadSocket = false;
  private reauthenticating = false;
  private stopped = false;

  constructor(private readonly deps: RealtimeClientDeps) {}

  /** Opens the socket a `manifest` sink keeps; without one, a holder opens it. */
  start(): void {
    if (this.current === null && this.timer === null && !this.reauthenticating) {
      this.connect();
    }
  }

  /** The collections the client subscribes to now (held and not dropped). */
  collections(): string[] {
    return [...this.held];
  }

  /** Starts holding `collection`: subscribes it on the open socket, or opens one (S1, S6). */
  add(collection: string): void {
    if (this.stopped || this.dropped.has(collection) || this.held.has(collection)) {
      return;
    }
    this.held.add(collection);
    for (const connection of this.connections()) {
      this.subscribe(connection, collection);
    }
    if (this.current === null && this.timer === null && !this.reauthenticating) {
      this.connect();
    }
  }

  /** Stops holding `collection`; the last one closes the socket (S6). */
  remove(collection: string): void {
    if (!this.held.delete(collection)) {
      return;
    }
    for (const connection of this.connections()) {
      connection.pending.delete(collection);
      this.send(connection, { type: 'unsubscribe', collection });
    }
    if (this.idle()) {
      this.closeAll();
      return;
    }
    this.promoteIfReady();
  }

  /**
   * Starts one view watch under a fresh id. The listener hears the ack, then at most one closing
   * event; a new watch is a new call. The returned function retires it.
   */
  watchView(view: string, listener: ViewWatchListener): () => void {
    if (this.stopped) {
      listener({ kind: 'lost', cause: 'disconnect' });
      return () => {};
    }
    const id = (this.deps.uuid ?? (() => crypto.randomUUID()))();
    const watch: ViewWatch = { id, view, listener, connection: null, generation: null, sequence: null };
    this.watches.set(id, watch);
    const connection = this.viewConnection();
    if (connection?.opened === true) {
      this.sendWatch(connection, watch);
    }
    if (this.current === null && this.timer === null && !this.reauthenticating) {
      this.connect();
    }
    return () => {
      if (this.retire(watch) && this.idle()) {
        this.closeAll();
      }
    };
  }

  /**
   * The auth module stored a new access token (its own refresh, or another tab's): open a socket
   * with it, subscribe it, and close the old one once every `subscribed` arrived (S4). Without an
   * open socket there is nothing to swap: the next connect reads the new token anyway.
   */
  tokenChanged(): void {
    if (this.stopped) {
      return;
    }
    if (this.current !== null && this.current.socket.readyState === OPEN) {
      this.current.viewsClosed = true;
      if (this.next !== null) {
        this.discard(this.next);
        this.next = null;
      }
      const socket = this.open();
      if (socket !== null) {
        this.next = { socket, pending: new Set(), resync: false, opened: false };
      }
    } else if (this.deps.manifest !== undefined) {
      this.start();
    }
    this.closeWatches(() => true, { kind: 'lost', cause: 'token' });
  }

  /** Sign-out or unmount: closes every socket with 1000 and never reconnects. */
  stop(): void {
    this.stopped = true;
    this.held.clear();
    this.closeAll();
    this.closeWatches(() => true, { kind: 'lost', cause: 'disconnect' });
  }

  /** Nothing holds the socket open: no manifest sink, no collection and no view watch. */
  private idle(): boolean {
    return this.deps.manifest === undefined && this.held.size === 0 && this.watches.size === 0;
  }

  /** The socket a new watch may use: the swap candidate first, never one a token change passed. */
  private viewConnection(): Connection | null {
    if (this.next !== null) {
      return this.next;
    }
    return this.current?.viewsClosed === true ? null : this.current;
  }

  private sendWatch(connection: Connection, watch: ViewWatch): void {
    watch.connection = connection;
    this.send(connection, { type: 'view.subscribe', subscriptionId: watch.id, view: watch.view });
  }

  /** Subscribes the watches no socket took yet. */
  private bindWatches(connection: Connection): void {
    if (connection !== this.viewConnection()) {
      return;
    }
    for (const watch of this.watches.values()) {
      if (watch.connection === null) {
        this.sendWatch(connection, watch);
      }
    }
  }

  /** `true` when the watch was live. */
  private retire(watch: ViewWatch): boolean {
    if (!this.watches.delete(watch.id)) {
      return false;
    }
    if (watch.connection !== null) {
      this.send(watch.connection, { type: 'view.unsubscribe', subscriptionId: watch.id });
    }
    return true;
  }

  /** Retires the matching watches, then tells each. A listener may start a new watch at once. */
  private closeWatches(matches: (watch: ViewWatch) => boolean, event: ViewWatchEvent): void {
    const closing = [...this.watches.values()].filter(matches);
    for (const watch of closing) {
      this.retire(watch);
    }
    for (const watch of closing) {
      watch.listener(event);
    }
  }

  /** One watch's closing event; a host that starts no new watch lets the socket go. */
  private closeWatch(watch: ViewWatch, event: ViewWatchEvent): void {
    this.closeWatches((other) => other === watch, event);
    if (this.idle()) {
      this.closeAll();
    }
  }

  private connections(): Connection[] {
    return [this.current, this.next].filter((c): c is Connection => c !== null);
  }

  private open(): SocketLike | null {
    const token = this.deps.token.accessToken();
    if (token === undefined || token === '') {
      return null;
    }
    const socket = this.deps.createSocket(this.deps.url, [REALTIME_PROTOCOL, `${BEARER_PROTOCOL_PREFIX}${token}`]);
    socket.onopen = () => this.opened(socket);
    socket.onmessage = (event) => this.received(socket, event);
    socket.onclose = (event) => this.closed(socket, event);
    socket.onerror = () => {
      // A failed handshake or a broken socket is followed by `close`, which decides.
    };
    return socket;
  }

  private connect(): void {
    this.timer = null;
    if (this.stopped || this.idle() || this.current !== null) {
      return;
    }
    const socket = this.open();
    if (socket === null) {
      return;
    }
    this.current = { socket, pending: new Set(), resync: this.hadSocket, opened: false };
    this.hadSocket = true;
  }

  private find(socket: SocketLike): Connection | null {
    return this.connections().find((c) => c.socket === socket) ?? null;
  }

  private opened(socket: SocketLike): void {
    const connection = this.find(socket);
    if (connection === null) {
      return;
    }
    connection.opened = true;
    for (const collection of this.held) {
      this.subscribe(connection, collection);
    }
    this.bindWatches(connection);
    if (connection === this.current) {
      this.deps.manifest?.connection(true);
      if (connection.resync) {
        this.deps.manifest?.stale();
      }
    }
    this.promoteIfReady();
  }

  private subscribe(connection: Connection, collection: string): void {
    if (connection.socket.readyState !== OPEN) {
      return;
    }
    connection.pending.add(collection);
    this.send(connection, { type: 'subscribe', collection });
  }

  private send(connection: Connection, message: RealtimeClientMessage): void {
    if (connection.socket.readyState === OPEN) {
      connection.socket.send(JSON.stringify(message));
    }
  }

  private received(socket: SocketLike, event: MessageEvent): void {
    const connection = this.find(socket);
    if (connection === null || typeof event.data !== 'string') {
      return;
    }
    const value = parseObject(event.data);
    if (value !== null && typeof value.type === 'string' && value.type.startsWith('view.')) {
      this.receivedView(connection, value);
      return;
    }
    if (value !== null && value.type === 'manifest.changed') {
      // During a swap both sockets deliver: the watcher's reads are single-flight.
      this.deps.manifest?.stale();
      return;
    }
    const message = value === null ? null : typed(value);
    if (message === null) {
      return;
    }
    const isCurrent = connection === this.current;
    switch (message.type) {
      case 'subscribed': {
        if (!connection.pending.delete(message.collection)) {
          return;
        }
        this.attempt = 0;
        if (isCurrent && connection.resync && this.held.has(message.collection)) {
          this.deps.sink.collectionStale(message.collection);
        }
        this.promoteIfReady();
        return;
      }
      case 'error': {
        const collection = message.collection;
        if (collection !== undefined && DROPPING_ERRORS.has(message.code) && this.held.has(collection)) {
          this.drop(collection);
        }
        if (collection === undefined && WATCH_REFUSALS.has(message.code)) {
          this.closeWatches((watch) => watch.connection === connection && watch.generation === null, {
            kind: 'unsupported',
          });
        }
        return;
      }
      case 'record.changed': {
        // During a swap both sockets deliver: duplicates are harmless invalidations.
        if (this.held.has(message.collection)) {
          this.deps.sink.recordChanged(message);
        }
        return;
      }
      case 'resync': {
        for (const collection of this.held) {
          this.deps.sink.collectionStale(collection);
        }
        this.closeWatches((watch) => watch.connection === connection, { kind: 'lost', cause: 'gap' });
        this.deps.manifest?.stale();
        return;
      }
      default:
        return;
    }
  }

  /** A view-family frame: only the watch's own socket speaks for it, and a malformed one closes. */
  private receivedView(connection: Connection, value: Readonly<Record<string, unknown>>): void {
    const frame = readViewFrame(value);
    if (frame === null) {
      const id = value.subscriptionId;
      const known = typeof id === 'string' ? this.watches.get(id) : undefined;
      const onSocket = (watch: ViewWatch) =>
        watch.connection === connection && (known === undefined || watch === known);
      this.closeWatches(onSocket, { kind: 'lost', cause: 'malformed' });
      return;
    }
    const watch = this.watches.get(frame.subscriptionId);
    if (watch === undefined || watch.connection !== connection) {
      return;
    }
    this.watchFrame(watch, frame);
  }

  private watchFrame(watch: ViewWatch, frame: ViewFrame): void {
    if (frame.kind === 'acked' && watch.generation !== null) {
      return;
    }
    if (watch.generation !== null && watch.sequence !== null) {
      const step = sequenceStep(watch.sequence, frame.sequence);
      if (step === 'older') {
        return;
      }
      if (step === 'gap') {
        this.closeWatch(watch, { kind: 'lost', cause: 'gap' });
        return;
      }
      if (frame.watchGeneration !== watch.generation) {
        this.closeWatch(watch, { kind: 'lost', cause: 'malformed' });
        return;
      }
    }
    if (frame.kind === 'acked') {
      watch.generation = frame.watchGeneration;
      watch.sequence = frame.sequence;
      watch.listener({ kind: 'acked' });
      return;
    }
    this.closeWatch(watch, frame.event);
  }

  private drop(collection: string): void {
    this.held.delete(collection);
    this.dropped.add(collection);
    for (const connection of this.connections()) {
      connection.pending.delete(collection);
    }
    this.deps.sink.collectionDropped(collection);
    if (this.idle()) {
      this.closeAll();
      return;
    }
    this.promoteIfReady();
  }

  /** The candidate becomes the socket once it is open and every held collection is answered. */
  private promoteIfReady(): void {
    const next = this.next;
    if (next === null || !next.opened || next.pending.size > 0) {
      return;
    }
    const old = this.current;
    this.current = next;
    this.next = null;
    if (old !== null) {
      this.discard(old);
    }
  }

  private closed(socket: SocketLike, event: CloseEvent): void {
    const connection = this.find(socket);
    this.settleClose(socket, event);
    // After the reconnect is scheduled: a watch started from here waits for it, not ahead of the backoff.
    if (connection !== null) {
      this.closeWatches((watch) => watch.connection === connection, { kind: 'lost', cause: 'disconnect' });
    }
  }

  private settleClose(socket: SocketLike, event: CloseEvent): void {
    if (this.next !== null && this.next.socket === socket) {
      // The swap failed: keep the old socket; its own close (4001 at expiry) re-authenticates.
      this.next = null;
      return;
    }
    if (this.current === null || this.current.socket !== socket) {
      return;
    }
    this.current = null;
    if (this.next !== null) {
      // The old socket closed mid-swap: the candidate takes over, with a resync for the gap.
      const candidate = this.next;
      this.next = null;
      this.current = candidate;
      candidate.resync = true;
      if (candidate.opened) {
        for (const collection of this.held) {
          if (!candidate.pending.has(collection)) {
            this.deps.sink.collectionStale(collection);
          }
        }
        this.bindWatches(candidate);
        this.deps.manifest?.stale();
      }
      return;
    }
    this.deps.manifest?.connection(false);
    if (this.stopped || this.idle() || event.code === CLOSE_NORMAL) {
      return;
    }
    if (event.code === CLOSE_REAUTHENTICATE) {
      void this.reauthenticate();
      return;
    }
    if (event.code === CLOSE_SERVICE_RESTART) {
      this.schedule(restartDelay(this.deps.random));
      return;
    }
    this.schedule(backoffDelay(this.attempt, this.deps.random));
    this.attempt += 1;
  }

  /** 4001: a fresh access token first, then the reconnect (S4); a second 4001 in a row backs off. */
  private async reauthenticate(): Promise<void> {
    this.reauthenticating = true;
    let refreshed = false;
    try {
      refreshed = await this.deps.token.refresh();
    } catch {
      refreshed = false;
    } finally {
      this.reauthenticating = false;
    }
    if (this.stopped || this.idle() || this.current !== null) {
      return;
    }
    if (!refreshed) {
      // No session to renew: the HTTP client's own 401 handling ends it; no socket until then.
      return;
    }
    const delay = this.attempt === 0 ? 0 : backoffDelay(this.attempt, this.deps.random);
    this.attempt += 1;
    this.schedule(delay);
  }

  private schedule(ms: number): void {
    if (this.timer !== null) {
      this.deps.clearTimeout(this.timer);
    }
    this.timer = this.deps.setTimeout(() => this.connect(), ms);
  }

  private discard(connection: Connection): void {
    connection.socket.onopen = null;
    connection.socket.onmessage = null;
    connection.socket.onclose = null;
    connection.socket.onerror = null;
    connection.socket.close(CLOSE_NORMAL);
  }

  private closeAll(): void {
    this.attempt = 0;
    this.hadSocket = false;
    if (this.timer !== null) {
      this.deps.clearTimeout(this.timer);
      this.timer = null;
    }
    for (const connection of this.connections()) {
      this.discard(connection);
    }
    this.current = null;
    this.next = null;
  }
}

/** The JSON object of a frame, or `null`. */
function parseObject(data: string): Readonly<Record<string, unknown>> | null {
  let value: unknown;
  try {
    value = JSON.parse(data);
  } catch {
    return null;
  }
  return typeof value === 'object' && value !== null && !Array.isArray(value)
    ? (value as Readonly<Record<string, unknown>>)
    : null;
}

/** A server message, or `null` for anything that is not an object with a string `type`. */
function typed(record: Readonly<Record<string, unknown>>): RealtimeServerMessage | null {
  if (typeof record.type !== 'string') {
    return null;
  }
  if (
    (record.type === 'subscribed' || record.type === 'record.changed' || record.type === 'unsubscribed') &&
    typeof record.collection !== 'string'
  ) {
    return null;
  }
  if (record.type === 'error' && typeof record.code !== 'string') {
    return null;
  }
  return record as unknown as RealtimeServerMessage;
}
