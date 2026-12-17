// The impersonation this tab opened (kn-dev spec p10/14 R50): the token lives in the memory of the
// tab only. It is never written to `localStorage`, `sessionStorage`, a cookie or the URL, so a
// reload, a new tab or a closed tab ends the shell's use of it (the server ends it at `exp`).
//
// While one is held, `createApiSession` answers it as the access token of every call (the token
// swap), so a reboot of the shell in place (`App`'s boot, not a page load, which would lose it) loads
// `/api/me` and the manifest as the target. The person's own session stays in storage, untouched:
// opening and ending go with it (`IssuerClientDeps.actorAccessToken`), and an impersonation token
// that ends (a `401`) is dropped here, never ending the person's own session.

import type { ImpersonationRequest, IssuerAnswer, IssuerClient } from './issuerClient.ts';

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

/** What a start asked and was answered. */
export type StartOutcome =
  /** The token is held; the shell reboots in place as the target. */
  | { readonly kind: 'started'; readonly open: OpenImpersonation }
  /** `REAUTHENTICATION_REQUIRED`: the sign-in is older than `max-auth-age`; sign in again (R39). */
  | { readonly kind: 'reauthenticate' }
  /** Refused: the server's code (`IMPERSONATION_DISABLED`, `IMPERSONATION_NOT_PERMITTED`, ...) and status. */
  | { readonly kind: 'refused'; readonly status: number; readonly code: string | null }
  /** The answer was not a well-formed `201`. */
  | { readonly kind: 'failed' };

function firstErrorCode(body: unknown): string | null {
  const errors = (body as { errors?: unknown } | null | undefined)?.errors;
  const first = Array.isArray(errors) ? (errors[0] as { code?: unknown } | undefined) : undefined;
  return typeof first?.code === 'string' ? first.code : null;
}

/** Reads the `201` of `POST I/impersonations`; null unless it carries an id, a token and an expiry. */
export function readOpened(answer: IssuerAnswer, targetName: string): OpenImpersonation | null {
  const document = answer.body as
    | { data?: { id?: unknown; attributes?: { expiresAt?: unknown } }; meta?: unknown }
    | null
    | undefined;
  const id = document?.data?.id;
  const expiresAt = document?.data?.attributes?.expiresAt;
  const token = (document?.data as { meta?: { token?: unknown } } | undefined)?.meta?.token;
  if (typeof id !== 'string' || typeof token !== 'string' || typeof expiresAt !== 'string') {
    return null;
  }
  const expires = new Date(expiresAt);
  return Number.isNaN(expires.getTime()) ? null : { id, token, expiresAt: expires, targetName };
}

/**
 * Opens an impersonation of `request.userId` with the person's own token and holds the token in
 * this tab's memory. The caller reboots the shell in place on `started`.
 */
export async function startImpersonation(
  issuer: Pick<IssuerClient, 'startImpersonation'>,
  request: ImpersonationRequest,
  targetName: string,
  signal?: AbortSignal,
): Promise<StartOutcome> {
  let answer: IssuerAnswer;
  try {
    answer = await issuer.startImpersonation(request, signal);
  } catch {
    return { kind: 'failed' };
  }
  if (answer.status === 201) {
    const open = readOpened(answer, targetName);
    if (open === null) {
      return { kind: 'failed' };
    }
    holdImpersonation(open);
    return { kind: 'started', open };
  }
  const code = firstErrorCode(answer.body);
  if (answer.status === 403 && code === 'REAUTHENTICATION_REQUIRED') {
    return { kind: 'reauthenticate' };
  }
  return { kind: 'refused', status: answer.status, code };
}

/**
 * Ends the held impersonation (`DELETE`, with the person's own token) and forgets its token. The
 * token is forgotten whatever the answer: a `404` means it had ended, and a failure leaves the
 * server to end it at `exp`, while this tab no longer uses it.
 */
export async function endImpersonation(
  issuer: Pick<IssuerClient, 'endImpersonation'>,
  signal?: AbortSignal,
): Promise<boolean> {
  const open = currentImpersonation();
  if (open === null) {
    return true;
  }
  let ended = false;
  try {
    const answer = await issuer.endImpersonation(open.id, signal);
    ended = answer.status === 204 || answer.status === 404;
  } catch {
    ended = false;
  }
  holdImpersonation(null);
  return ended;
}
