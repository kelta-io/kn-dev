// Refresh (spec p1/11 → Sign-in, Refresh; spec p1/09b; R11). The SPA client is a
// `refreshTokenCookie` client: the refresh token is an HttpOnly cookie on the issuer's
// `/oauth2/` path, so the grant sends no `refresh_token` and includes credentials. Every refresh
// runs under the Web Lock `kelta-auth-token-refresh:<slug>` and re-reads the session inside it.
import * as oauth from 'oauth4webapi';
import type { ShellConfig } from '../boot/config.ts';
import { sessionFromTokens } from './callback.ts';
import { tenantIssuer } from './issuer.ts';
import type { LockManagerLike } from './locks.ts';
import {
  classifyIssuerError,
  credentialEndpoints,
  discover,
  failureOf,
  type IssuerCallError,
  type OidcDeps,
  requestOptions,
  spaClient,
  watchCspViolations,
} from './oidc.ts';
import { canRefresh, readSession, removeSession, writeSession } from './storage.ts';

/** Refresh this long before the access token expires. */
export const REFRESH_LEEWAY_MS = 30_000;

export const refreshLockName = (slug: string): string => `kelta-auth-token-refresh:${slug}`;

export interface RefreshDeps extends OidcDeps {
  readonly localStorage: Storage;
  readonly locks: LockManagerLike;
  readonly now: () => number;
}

export type RefreshOutcome =
  /** A new access token is stored. */
  | { kind: 'refreshed' }
  /** Another tab stored a later session while this one waited for the lock: nothing was sent. */
  | { kind: 'adopted' }
  /** 401 or 400 `invalid_grant`: the session is removed. */
  | { kind: 'ended' }
  /** No session, or one without a live refresh: nothing was sent. */
  | { kind: 'unavailable' }
  /** Anything else: the session is kept; the caller may retry with backoff. */
  | { kind: 'failed'; error: IssuerCallError };

/**
 * Refreshes the workspace's session. `seenExpiresAt` is the `expiresAt` the caller saw: when the
 * stored session is already later, another tab refreshed and this call adopts it.
 */
export function refreshSession(
  config: ShellConfig,
  slug: string,
  seenExpiresAt: number,
  deps: RefreshDeps,
): Promise<RefreshOutcome> {
  return deps.locks.request(refreshLockName(slug), async (): Promise<RefreshOutcome> => {
    const issuer = tenantIssuer(config.issuerBase, slug);
    const session = readSession(deps.localStorage, slug, issuer);
    if (session === null) {
      return { kind: 'unavailable' };
    }
    if (session.expiresAt > seenExpiresAt) {
      return { kind: 'adopted' };
    }
    if (!canRefresh(session, deps.now())) {
      return { kind: 'unavailable' };
    }
    const answer = await refreshGrant(config, slug, new URLSearchParams(), deps);
    if (answer.kind === 'ended') {
      return { kind: 'ended' };
    }
    if (answer.kind !== 'tokens') {
      return { kind: 'failed', error: answer.error };
    }
    storeTokens(deps, slug, issuer, answer.tokens, session.idToken);
    return { kind: 'refreshed' };
  });
}

/** What the refresh grant answered (spec p1/09b). */
export type GrantAnswer =
  | { kind: 'tokens'; tokens: oauth.TokenEndpointResponse }
  /** 401 or 400 `invalid_grant`: the session is already removed. */
  | { kind: 'ended' }
  /** Another OAuth error (`error` is its code); the session is kept. */
  | { kind: 'refused'; code: string; error: IssuerCallError }
  /** The issuer could not be reached or answered 5xx; the session is kept. */
  | { kind: 'failed'; error: IssuerCallError };

/**
 * Sends the refresh grant with `parameters` beside `grant_type` (the switch adds
 * `org_assignment`, kn-dev spec p9/02 R19). The caller holds the refresh lock. No
 * `refresh_token` parameter: kn-identity reads the cookie (spec p1/09b).
 */
export async function refreshGrant(
  config: ShellConfig,
  slug: string,
  parameters: URLSearchParams,
  deps: RefreshDeps,
): Promise<GrantAnswer> {
  const issuer = tenantIssuer(config.issuerBase, slug);
  let as: oauth.AuthorizationServer;
  try {
    as = await discover(config, slug, deps);
  } catch (error) {
    return { kind: 'failed', error: error as IssuerCallError };
  }
  const client = spaClient(config);
  const violations = watchCspViolations();
  try {
    const response = await oauth.genericTokenEndpointRequest(
      as,
      client,
      oauth.None(),
      'refresh_token',
      parameters,
      requestOptions(issuer, deps, credentialEndpoints(as)),
    );
    if (response.status === 401) {
      removeSession(deps.localStorage, slug);
      return { kind: 'ended' };
    }
    if (response.status >= 500) {
      return { kind: 'failed', error: await failureOf(response) };
    }
    return { kind: 'tokens', tokens: await oauth.processGenericTokenEndpointResponse(as, client, response) };
  } catch (error) {
    if (error instanceof oauth.ResponseBodyError && (error.status === 401 || error.error === 'invalid_grant')) {
      removeSession(deps.localStorage, slug);
      return { kind: 'ended' };
    }
    const failure = await classifyIssuerError(error, violations, new URL(issuer).origin);
    return error instanceof oauth.ResponseBodyError
      ? { kind: 'refused', code: error.error, error: failure }
      : { kind: 'failed', error: failure };
  } finally {
    violations.stop();
  }
}

/** Stores a token answer as the workspace's session; an answer without an ID token keeps `idToken`. */
export function storeTokens(
  deps: Pick<RefreshDeps, 'localStorage' | 'now'>,
  slug: string,
  issuer: string,
  tokens: oauth.TokenEndpointResponse,
  idToken: string,
): void {
  const next = typeof tokens.id_token === 'string' ? tokens.id_token : idToken;
  writeSession(deps.localStorage, slug, sessionFromTokens(tokens, next, issuer, deps.now()));
}

/** When the next refresh is due: 30 s before `expiresAt`, never in the past. */
export function refreshDelay(expiresAt: number, now: number): number {
  return Math.max(0, expiresAt - REFRESH_LEEWAY_MS - now);
}

export interface RefreshTimerDeps extends RefreshDeps {
  readonly setTimeout: (callback: () => void, ms: number) => unknown;
  readonly clearTimeout: (handle: unknown) => void;
  /** 401 or `invalid_grant`: the shell ends the session (a loop-guarded trip). */
  readonly onEnded: () => void;
  /** A new access token is stored (the realtime socket's make-before-break, spec p2/02 S4). */
  readonly onRefreshed?: () => void;
}

const MAX_TIMER_BACKOFF_MS = 60_000;

/**
 * Keeps the workspace's session fresh while the page is open: refreshes 30 s before expiry,
 * retries other failures with backoff (spec p1/09b R4), and reschedules after another tab's
 * refresh. Returns a stop function.
 */
export function startRefreshTimer(config: ShellConfig, slug: string, deps: RefreshTimerDeps): () => void {
  const issuer = tenantIssuer(config.issuerBase, slug);
  let handle: unknown = null;
  let stopped = false;
  let failures = 0;

  const schedule = (): void => {
    if (stopped) {
      return;
    }
    if (handle !== null) {
      deps.clearTimeout(handle);
    }
    const session = readSession(deps.localStorage, slug, issuer);
    if (session === null || !canRefresh(session, deps.now())) {
      handle = null;
      return;
    }
    const wait =
      failures === 0
        ? refreshDelay(session.expiresAt, deps.now())
        : Math.min(MAX_TIMER_BACKOFF_MS, 1000 * 2 ** (failures - 1));
    handle = deps.setTimeout(() => {
      handle = null;
      void tick(session.expiresAt);
    }, wait);
  };

  const tick = async (seenExpiresAt: number): Promise<void> => {
    const outcome = await refreshSession(config, slug, seenExpiresAt, deps);
    if (stopped) {
      return;
    }
    if (outcome.kind === 'ended') {
      stopped = true;
      deps.onEnded();
      return;
    }
    failures = outcome.kind === 'failed' ? failures + 1 : 0;
    if (outcome.kind === 'refreshed') {
      deps.onRefreshed?.();
    }
    schedule();
  };

  schedule();
  return () => {
    stopped = true;
    if (handle !== null) {
      deps.clearTimeout(handle);
    }
  };
}
