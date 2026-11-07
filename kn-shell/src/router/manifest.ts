// The manifest's watcher (spec p2/33 R27, R30): an open shell re-reads `GET /api/ui/manifest` on a
// `manifest.changed` frame, on resync, when the tab becomes visible, on a timer while the socket
// is down or the setup host is mounted, and once before showing not-found. Reads are single-flight;
// an unchanged `version` does nothing. A failed read keeps the table and retries by the realtime
// backoff: the table is presentation, and each API still authorizes every call.
import { createContext, useContext } from 'react';
import type { ManifestChange } from '../boot/loads.ts';
import { backoffDelay, type ManifestSink } from '../realtime/client.ts';

/** `ui.manifest.recheck-seconds`'s default and bounds (core's setting definition). */
const RECHECK_DEFAULT_SECONDS = 60;
const RECHECK_MIN_SECONDS = 5;
const RECHECK_MAX_SECONDS = 3600;
/** The ceiling while the setup host is mounted (kn-dev spec p2/41 R11). */
const SETUP_RECHECK_CEILING_MS = 300_000;

/** The recheck interval of the client setting; a value outside its bounds is the default. */
export function recheckMs(settings: Readonly<Record<string, unknown>>): number {
  const value = settings['ui.manifest.recheck-seconds'];
  const valid =
    typeof value === 'number' &&
    Number.isInteger(value) &&
    value >= RECHECK_MIN_SECONDS &&
    value <= RECHECK_MAX_SECONDS;
  return (valid ? value : RECHECK_DEFAULT_SECONDS) * 1000;
}

export interface ManifestWatcherDeps {
  /** The stamp of the document the shell shows. */
  readonly version: string;
  /** The changed document, or null when its `version` is `known`. */
  read(known: string): Promise<ManifestChange | null>;
  apply(change: ManifestChange): void;
  recheckMs(): number;
  readonly setTimeout: (callback: () => void, ms: number) => unknown;
  readonly clearTimeout: (handle: unknown) => void;
  readonly random: () => number;
}

const isUnauthorized = (error: unknown): boolean =>
  typeof error === 'object' && error !== null && (error as { status?: unknown }).status === 401;

export class ManifestWatcher implements ManifestSink {
  private version: string;
  private flight: Promise<void> | null = null;
  /** A trigger arrived during a read, which may have missed its change. */
  private again = false;
  private attempt = 0;
  private retryTimer: unknown = null;
  private recheckTimer: unknown = null;
  private socketUp = false;
  private setupMounted = false;
  private stopped = true;

  constructor(private readonly deps: ManifestWatcherDeps) {
    this.version = deps.version;
  }

  start(): void {
    this.stopped = false;
    this.arm();
  }

  stop(): void {
    this.stopped = true;
    this.clearRetry();
    this.clearRecheck();
  }

  stale(): void {
    void this.check();
  }

  connection(open: boolean): void {
    this.socketUp = open;
    this.arm();
  }

  /** The setup host mounted or left. */
  setupHost(mounted: boolean): void {
    if (mounted !== this.setupMounted) {
      // The interval changes with the host: start it again.
      this.clearRecheck();
    }
    this.setupMounted = mounted;
    this.arm();
  }

  /** `check`, bound: a stable function for a hook's dependencies. */
  readonly recheck = (): Promise<void> => this.check();

  /** Reads now, or once more after the read in flight. Settles when reads stop; never rejects. */
  check(): Promise<void> {
    if (this.stopped) {
      return Promise.resolve();
    }
    if (this.flight !== null) {
      this.again = true;
      return this.flight;
    }
    this.clearRetry();
    this.flight = this.run().finally(() => {
      this.flight = null;
    });
    return this.flight;
  }

  private async run(): Promise<void> {
    do {
      this.again = false;
      try {
        const change = await this.deps.read(this.version);
        this.attempt = 0;
        if (change !== null && !this.stopped) {
          this.version = change.version;
          this.deps.apply(change);
        }
      } catch (error) {
        // The API client already ended the session on a 401: nothing to retry (no login loop).
        if (!isUnauthorized(error)) {
          this.retry();
        }
        return;
      }
    } while (this.again && !this.stopped);
  }

  private retry(): void {
    if (this.stopped) {
      return;
    }
    this.retryTimer = this.deps.setTimeout(
      () => {
        this.retryTimer = null;
        void this.check();
      },
      backoffDelay(this.attempt, this.deps.random),
    );
    this.attempt += 1;
  }

  /**
   * The timer runs only while the socket is down or the setup host is mounted. While the setup
   * host is mounted the interval is at most 300 seconds (kn-dev spec p2/41 R11).
   */
  private arm(): void {
    if (this.stopped || (this.socketUp && !this.setupMounted)) {
      this.clearRecheck();
      return;
    }
    if (this.recheckTimer === null) {
      const interval = this.deps.recheckMs();
      this.recheckTimer = this.deps.setTimeout(
        () => {
          this.recheckTimer = null;
          void this.check();
          this.arm();
        },
        this.setupMounted ? Math.min(interval, SETUP_RECHECK_CEILING_MS) : interval,
      );
    }
  }

  private clearRetry(): void {
    if (this.retryTimer !== null) {
      this.deps.clearTimeout(this.retryTimer);
      this.retryTimer = null;
    }
  }

  private clearRecheck(): void {
    if (this.recheckTimer !== null) {
      this.deps.clearTimeout(this.recheckTimer);
      this.recheckTimer = null;
    }
  }
}

export const ManifestContext = createContext<ManifestWatcher | null>(null);

/** The tab's watcher; `null` outside a workspace (tests, the anonymous pages). */
export function useManifestWatcher(): ManifestWatcher | null {
  return useContext(ManifestContext);
}

/** One re-read before a not-found, or `null` when nothing watches. */
export function useManifestRecheck(): (() => Promise<void>) | null {
  const watcher = useContext(ManifestContext);
  return watcher === null ? null : watcher.recheck;
}
