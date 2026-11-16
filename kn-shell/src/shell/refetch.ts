// The bound on reads a realtime frame causes when the frame cannot say whether the row on screen
// changed (kn-dev spec p3/12 C4, C10, C14): a menu count, a record page with nothing pending. A frame
// names a row, never its data (spec p2/02 C2), so each such frame could mean a read; this keeps them
// to one per `ui.realtime.min-refetch-ms`, and none while the document is hidden.

const MIN_REFETCH_SETTING = 'ui.realtime.min-refetch-ms';
const MIN_REFETCH_DEFAULT = 10_000;

/** `ui.realtime.min-refetch-ms` when it is an integer from 1 000 to 600 000, else its default. */
export function minRefetchMs(settings: Readonly<Record<string, unknown>>): number {
  const value = settings[MIN_REFETCH_SETTING];
  return typeof value === 'number' && Number.isInteger(value) && value >= 1000 && value <= 600_000
    ? value
    : MIN_REFETCH_DEFAULT;
}

export interface RefetchDeps {
  readonly now: () => number;
  readonly setTimeout: (callback: () => void, ms: number) => unknown;
  readonly clearTimeout: (handle: unknown) => void;
  /** The document is visible. */
  readonly visible: () => boolean;
  readonly random: () => number;
}

export const browserRefetchDeps: RefetchDeps = {
  now: () => Date.now(),
  setTimeout: (callback, ms) => globalThis.setTimeout(callback, ms),
  clearTimeout: (handle) => globalThis.clearTimeout(handle as ReturnType<typeof setTimeout>),
  visible: () => document.visibilityState !== 'hidden',
  random: () => Math.random(),
};

/**
 * One read at a time, at most one per interval. `request` reads at once when the last read is
 * older than the interval, else folds every request into one read at the interval's end. While the
 * document is hidden it reads nothing and remembers that a request came; `visibilityChanged` then
 * reads once. `requestJittered` waits a random part of the interval first (after a `resync`, so the
 * tabs of a tenant do not read together). Never on a timer of its own.
 */
export class RefetchThrottle {
  private last = Number.NEGATIVE_INFINITY;
  private timer: unknown = null;
  private readonly jitters = new Set<unknown>();
  private missed = false;
  private stopped = false;

  constructor(
    private readonly read: () => void,
    private readonly intervalMs: () => number,
    private readonly deps: RefetchDeps = browserRefetchDeps,
  ) {}

  /** A read made for another reason (the first load) counts as the last one. */
  noteRead(): void {
    this.last = this.deps.now();
  }

  request(): void {
    if (this.stopped) {
      return;
    }
    if (!this.deps.visible()) {
      this.missed = true;
      return;
    }
    if (this.timer !== null) {
      return;
    }
    const wait = this.last + this.intervalMs() - this.deps.now();
    if (wait <= 0) {
      this.fire();
      return;
    }
    this.timer = this.deps.setTimeout(() => {
      this.timer = null;
      if (this.stopped) {
        return;
      }
      if (!this.deps.visible()) {
        this.missed = true;
        return;
      }
      this.fire();
    }, wait);
  }

  requestJittered(): void {
    if (this.stopped) {
      return;
    }
    const handle: unknown = this.deps.setTimeout(
      () => {
        this.jitters.delete(handle);
        this.request();
      },
      Math.floor(this.deps.random() * this.intervalMs()),
    );
    this.jitters.add(handle);
  }

  /** The document's visibility changed: a request missed while hidden reads once now. */
  visibilityChanged(): void {
    if (this.missed && this.deps.visible()) {
      this.missed = false;
      this.request();
    }
  }

  stop(): void {
    this.stopped = true;
    if (this.timer !== null) {
      this.deps.clearTimeout(this.timer);
      this.timer = null;
    }
    for (const handle of this.jitters) {
      this.deps.clearTimeout(handle);
    }
    this.jitters.clear();
  }

  private fire(): void {
    this.last = this.deps.now();
    this.read();
  }
}
