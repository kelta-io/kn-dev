// The rendering gate of one view on one route (spec p2/29 annex §5, p2/41 → Setup views and the
// watch). Nothing paints unless the gate is open, and the gate alone decides that.
//
// An app view opens on an acknowledged watch plus a fresh render read taken after the ack, in one
// generation. Everything else closes it: the generation rises, the read aborts, the tree unmounts,
// and only then re-admission starts, under a new subscription id.
//
// A view on a setup route may open on the render read alone, and re-admits at each recheck tick.
// A tick that does not answer 200 closes it. Its watch runs beside it: `refresh` and `resync`
// re-read with the old tree in place, a lost socket costs nothing, and the other closing events
// (`access`, `unavailable`, `denied`) unmount as above. `resync` says only that the replica lost its
// proof of currency, though a reload may hide a missed access change, so the fresh render re-proves
// both within `RESYNC_READ_MS`: a 404 or a denial still unmounts at once, a 503, a failure or no
// answer by the bound closes as a tick does. A setup route whose render says `app` waits for the ack
// like any app view.
import type { AdmittedView, ViewRead } from '@kn/blocks/view-runtime';
import type { ViewWatchPort } from './provider.tsx';
import type { ViewWatchEvent } from './viewFrames.ts';

/** How long the loading state waits for an ack: the bound a healthy revocation must keep. */
export const ACK_TIMEOUT_MS = 5_000;

/**
 * How long a setup view stays painted after a `resync` with no fresh answer (kn-dev spec p2/41 D10):
 * the server's budget for the new watch's admission. Past it the gate closes as a failed tick does.
 */
export const RESYNC_READ_MS = 10_000;

export const RECHECK_DEFAULT_SECONDS = 60;
export const RECHECK_CEILING_SECONDS = 300;

/** The tick of `ui.manifest.recheck-seconds`, at most its ceiling. */
export function recheckMs(setting: unknown): number {
  const seconds =
    typeof setting === 'number' && Number.isFinite(setting) && setting > 0 ? setting : RECHECK_DEFAULT_SECONDS;
  return Math.min(seconds, RECHECK_CEILING_SECONDS) * 1000;
}

export type ViewGateState =
  | { readonly kind: 'loading' }
  | { readonly kind: 'open'; readonly view: AdmittedView }
  | { readonly kind: 'not-found' }
  | { readonly kind: 'error' };

export interface ViewGateDeps {
  /** A fresh render read. */
  read(signal: AbortSignal): Promise<ViewRead>;
  readonly view: string;
  /** `null`: this tab has no socket. */
  readonly watch: ViewWatchPort | null;
  /** The route's area is `setup`. */
  readonly setupRoute: boolean;
  /** This route must not show a view of area `setup` (the generic `/app/views/:view`). */
  readonly refuseSetup: boolean;
  readonly recheckMs: number;
  readonly setTimeout: (callback: () => void, ms: number) => unknown;
  readonly clearTimeout: (handle: unknown) => void;
  /** Applies a state change to the screen before returning. */
  readonly flush: (update: () => void) => void;
  /** A denial: what the host keeps for this view ends here. */
  readonly onDenied: () => void;
}

const LOADING: ViewGateState = { kind: 'loading' };

export class ViewGate {
  private state: ViewGateState = LOADING;
  private readonly listeners = new Set<() => void>();
  private generation = 0;
  private reader: AbortController | null = null;
  private retireWatch: (() => void) | null = null;
  private watchId = 0;
  private acked = false;
  /** The setup rules apply; a setup route loses them when its render says `app`. */
  private setup: boolean;
  private tick: unknown = null;
  private ackTimer: unknown = null;
  private resyncTimer: unknown = null;

  constructor(private readonly deps: ViewGateDeps) {
    this.setup = deps.setupRoute;
  }

  readonly snapshot = (): ViewGateState => this.state;

  readonly subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  start(): void {
    this.setup = this.deps.setupRoute;
    this.admit();
  }

  /** The host unmounted: nothing it started may land. */
  stop(): void {
    this.halt();
  }

  /** The user's Retry. */
  readonly retry = (): void => {
    this.close(LOADING);
    this.setup = this.deps.setupRoute;
    this.admit();
  };

  private publish(state: ViewGateState): void {
    if (this.state === state) {
      return;
    }
    this.deps.flush(() => {
      this.state = state;
      for (const listener of this.listeners) {
        listener();
      }
    });
  }

  /** Ends the current generation: its read, its watch and its timers. */
  private halt(): void {
    this.generation += 1;
    this.reader?.abort();
    this.reader = null;
    this.endWatch();
    this.clearTick();
    this.clearAckTimer();
    this.clearResyncTimer();
  }

  private close(state: ViewGateState): void {
    this.halt();
    this.publish(state);
  }

  private endWatch(): void {
    this.watchId += 1;
    const retire = this.retireWatch;
    this.retireWatch = null;
    retire?.();
  }

  private clearTick(): void {
    if (this.tick !== null) {
      this.deps.clearTimeout(this.tick);
      this.tick = null;
    }
  }

  private clearResyncTimer(): void {
    if (this.resyncTimer !== null) {
      this.deps.clearTimeout(this.resyncTimer);
      this.resyncTimer = null;
    }
  }

  private clearAckTimer(): void {
    if (this.ackTimer !== null) {
      this.deps.clearTimeout(this.ackTimer);
      this.ackTimer = null;
    }
  }

  private admit(): void {
    this.openWatch();
    if (this.setup) {
      this.read();
    } else if (!this.acked && this.state.kind === 'loading') {
      this.awaitAck();
    }
  }

  /** While no ack comes the view shows `view-error`; a late ack still admits. There is no polling. */
  private awaitAck(): void {
    this.clearAckTimer();
    this.ackTimer = this.deps.setTimeout(() => {
      this.ackTimer = null;
      this.publish({ kind: 'error' });
    }, ACK_TIMEOUT_MS);
  }

  private openWatch(): void {
    this.endWatch();
    this.acked = false;
    const { watch, view } = this.deps;
    if (watch === null) {
      this.unsupported();
      return;
    }
    this.watchId += 1;
    const id = this.watchId;
    let closedInline = false;
    const retire = watch.watchView(view, (event) => {
      if (id !== this.watchId) {
        return;
      }
      if (event.kind !== 'acked') {
        closedInline = true;
        this.retireWatch = null;
      }
      this.watched(event);
    });
    if (!closedInline && id === this.watchId) {
      this.retireWatch = retire;
    }
  }

  private unsupported(): void {
    if (!this.setup) {
      this.close({ kind: 'error' });
    }
  }

  private watched(event: ViewWatchEvent): void {
    switch (event.kind) {
      case 'acked':
        this.acked = true;
        this.clearAckTimer();
        if (!this.setup) {
          this.read();
        }
        return;
      case 'denied':
        this.deps.onDenied();
        this.close({ kind: 'not-found' });
        return;
      case 'unsupported':
        this.unsupported();
        return;
      case 'lost':
        if (this.setup && (event.cause === 'disconnect' || event.cause === 'token')) {
          this.openWatch();
          return;
        }
        this.reopen();
        return;
      case 'invalidated':
        // A setup view re-reads in place on these two (kn-dev spec p2/41 R28); `access` unmounts.
        if (this.setup && event.reason === 'refresh') {
          this.openWatch();
          this.read();
          return;
        }
        if (this.setup && event.reason === 'resync') {
          this.resynced();
          return;
        }
        this.reopen();
        return;
      case 'unavailable':
        this.reopen();
        return;
    }
  }

  /**
   * Re-admits a setup view in place after a `resync`, within `RESYNC_READ_MS`. The tick waits for
   * the answer: a tick would restart the read, and with it the read's retries.
   */
  private resynced(): void {
    this.clearTick();
    const generation = this.generation;
    this.openWatch();
    if (generation !== this.generation) {
      return;
    }
    this.read();
    if (this.resyncTimer === null) {
      this.resyncTimer = this.deps.setTimeout(() => {
        this.resyncTimer = null;
        this.close({ kind: 'error' });
      }, RESYNC_READ_MS);
    }
  }

  /** Close, unmount, then re-admit from nothing. */
  private reopen(): void {
    this.close(LOADING);
    this.admit();
  }

  private read(): void {
    this.reader?.abort();
    const reader = new AbortController();
    this.reader = reader;
    const generation = this.generation;
    const current = () => generation === this.generation && reader === this.reader;
    this.deps.read(reader.signal).then(
      (answer) => {
        if (current()) {
          this.reader = null;
          this.clearResyncTimer();
          this.answered(answer);
        }
      },
      () => {
        if (current()) {
          this.close({ kind: 'error' });
        }
      },
    );
  }

  private answered(answer: ViewRead): void {
    if (answer.kind === 'not-found') {
      this.close({ kind: 'not-found' });
      return;
    }
    if (answer.kind === 'unavailable') {
      this.close({ kind: 'error' });
      return;
    }
    const { view } = answer;
    if (view.area === 'setup' && this.deps.refuseSetup) {
      this.close({ kind: 'not-found' });
      return;
    }
    if (this.setup && view.area !== 'setup') {
      // A setup hint never widens an app view: it now needs an ack, then a read taken after it.
      this.setup = false;
      this.clearTick();
      if (this.acked) {
        this.read();
      } else {
        this.publish(LOADING);
        this.awaitAck();
      }
      return;
    }
    const painted = this.state.kind === 'open' ? this.state.view : null;
    if (painted?.contentHash !== view.contentHash) {
      this.publish({ kind: 'open', view });
    }
    if (this.setup) {
      this.scheduleTick();
    }
  }

  private scheduleTick(): void {
    this.clearTick();
    this.tick = this.deps.setTimeout(() => {
      this.tick = null;
      this.read();
    }, this.deps.recheckMs);
  }
}
