// The impersonation this tab opened (kn-dev spec p10/14 R50): the token lives in the memory of the
// tab only. It is never written to `localStorage`, `sessionStorage`, a cookie or the URL, so a
// reload, a new tab or a closed tab ends the shell's use of it (the server ends it at `exp`).

/** What the opening tab holds of one impersonation. */
export interface OpenImpersonation {
  /** The `impersonations` resource id, for the end action (`DELETE I/impersonations/{id}`). */
  readonly id: string;
  /** The access token of the impersonation. */
  readonly token: string;
  /** When the token expires, from the `201`'s `meta.expiresAt`. */
  readonly expiresAt: Date;
  /** Who is being acted as, for the banner. */
  readonly targetName: string;
}

let held: OpenImpersonation | null = null;
const listeners = new Set<() => void>();

/** The impersonation this tab holds, or null. */
export function currentImpersonation(): OpenImpersonation | null {
  return held;
}

/** Holds `next` in memory, or forgets the held one (`null`). */
export function holdImpersonation(next: OpenImpersonation | null): void {
  held = next;
  for (const listener of listeners) {
    listener();
  }
}

/** Calls `listener` on every change; returns the unsubscribe. */
export function subscribeImpersonation(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

/** Whole minutes left of `open` at `now`, never below zero. */
export function minutesLeft(open: OpenImpersonation, now: Date): number {
  return Math.max(0, Math.ceil((open.expiresAt.getTime() - now.getTime()) / 60_000));
}
