import { describe, expect, it, vi } from 'vitest';
import {
  CONFIG,
  discoveryRoute,
  fakeFetch,
  type Handler,
  ISSUER,
  idToken,
  json,
  MemoryStorage,
  ORIGIN,
  recordingNavigation,
  SLUG,
} from '../testing/fakes.ts';
import { sessionKey } from './keys.ts';
import { type LockManagerLike, localLocks } from './locks.ts';
import { type RefreshDeps, refreshDelay, refreshLockName, refreshSession, startRefreshTimer } from './refresh.ts';
import { createApiSession } from './session.ts';
import { readSession, type StoredSession, writeSession } from './storage.ts';

// oauth4webapi checks the ID token's `exp` and `iat` against the real clock.
const NOW = Date.now();

function make(tokenHandler: Handler, session: Partial<StoredSession> = {}) {
  const { fetch, calls } = fakeFetch({ ...discoveryRoute(), [`${ISSUER}/oauth2/token`]: tokenHandler });
  const localStorage = new MemoryStorage();
  const inner = localLocks();
  const locked: string[] = [];
  const locks: LockManagerLike = {
    request: (name, callback) => {
      locked.push(name);
      return inner.request(name, callback);
    },
  };
  writeSession(localStorage, SLUG, {
    accessToken: 'old-access',
    idToken: idToken({}, NOW),
    expiresAt: NOW + 10_000,
    refreshExpiresAt: NOW + 86_400_000,
    issuer: ISSUER,
    ...session,
  });
  const deps: RefreshDeps = { fetch, timeoutMs: () => 30_000, localStorage, locks, now: () => NOW };
  return { deps, calls, localStorage, locked };
}

const refreshed = (overrides: Record<string, unknown> = {}) =>
  json(200, {
    access_token: 'new-access',
    token_type: 'Bearer',
    expires_in: 3600,
    refresh_expires_in: 7200,
    id_token: idToken({ name: 'Renewed' }, NOW),
    ...overrides,
  });

describe('refresh', () => {
  it('refreshes 30 s before expiry under the lock', async () => {
    expect(refreshDelay(NOW + 100_000, NOW)).toBe(70_000);
    expect(refreshDelay(NOW + 10_000, NOW)).toBe(0);
    const { deps, locked } = make(() => refreshed());
    const timers: Array<{ ms: number; run: () => void }> = [];
    const onRefreshed = vi.fn();
    const stop = startRefreshTimer(CONFIG, SLUG, {
      ...deps,
      setTimeout: (run, ms) => timers.push({ ms, run }),
      clearTimeout: () => undefined,
      onEnded: () => undefined,
      onRefreshed,
    });
    // expiresAt is 10 s away: due now (30 s leeway).
    expect(timers[0]?.ms).toBe(0);
    timers[0]?.run();
    await vi.waitFor(() => expect(readSession(deps.localStorage, SLUG, ISSUER)?.accessToken).toBe('new-access'));
    expect(locked).toEqual([refreshLockName(SLUG)]);
    expect(refreshLockName(SLUG)).toBe('kelta-auth-token-refresh:acme-co');
    // The next refresh is scheduled 30 s before the new expiry.
    await vi.waitFor(() => expect(timers[1]?.ms).toBe(3_600_000 - 30_000));
    // The realtime socket learns of the new token (spec p2/02 S4).
    expect(onRefreshed).toHaveBeenCalledTimes(1);
    stop();
  });

  it('re-reads the access token after taking the lock', async () => {
    const { deps, calls, localStorage } = make(() => refreshed());
    // Another tab refreshed while this one waited: the stored expiry is later than the one seen.
    writeSession(localStorage, SLUG, {
      ...(readSession(localStorage, SLUG, ISSUER) as StoredSession),
      accessToken: 'other-tab',
      expiresAt: NOW + 3_600_000,
    });
    await expect(refreshSession(CONFIG, SLUG, NOW + 10_000, deps)).resolves.toEqual({ kind: 'adopted' });
    expect(calls).toEqual([]);
    expect(readSession(localStorage, SLUG, ISSUER)?.accessToken).toBe('other-tab');
  });

  it('sends no refresh token and includes credentials', async () => {
    const { deps, calls } = make(() => refreshed());
    await refreshSession(CONFIG, SLUG, NOW + 10_000, deps);
    const token = calls.find((c) => c.url === `${ISSUER}/oauth2/token`);
    const body = new URLSearchParams(token?.body);
    expect(body.get('grant_type')).toBe('refresh_token');
    expect(body.has('refresh_token')).toBe(false);
    expect(body.get('client_id')).toBe('kelta-platform');
    expect(token?.credentials).toBe('include');
    expect(token?.headers.has('Authorization')).toBe(false);
    expect(calls[0]?.credentials).toBe('omit');
  });

  it('stores refreshExpiresAt from refresh_expires_in', async () => {
    const { deps, localStorage } = make(() => refreshed());
    await expect(refreshSession(CONFIG, SLUG, NOW + 10_000, deps)).resolves.toEqual({ kind: 'refreshed' });
    const stored = JSON.parse(localStorage.getItem(sessionKey(SLUG)) ?? '{}');
    expect(stored.expiresAt).toBe(NOW + 3_600_000);
    expect(stored.refreshExpiresAt).toBe(NOW + 7_200_000);
    // Every refresh stores the new ID token, so sign-out sends a current id_token_hint.
    expect(stored.idToken).not.toBe(idToken({}, NOW));
    expect(Object.keys(stored)).not.toContain('refreshToken');
  });

  it('only 401 and invalid_grant end the session', async () => {
    for (const [answer, kind] of [
      [() => json(400, { error: 'invalid_grant' }), 'ended'],
      [() => json(401, { error: 'invalid_client' }), 'ended'],
      [() => json(400, { error: 'invalid_request' }), 'failed'],
      [() => json(503, {}, { 'Retry-After': '2' }), 'failed'],
      [
        () => {
          throw new TypeError('Failed to fetch');
        },
        'failed',
      ],
    ] as Array<[Handler, string]>) {
      const { deps, localStorage } = make(answer);
      const outcome = await refreshSession(CONFIG, SLUG, NOW + 10_000, deps);
      expect(outcome.kind).toBe(kind);
      expect(localStorage.getItem(sessionKey(SLUG)) === null).toBe(kind === 'ended');
    }
  });

  it('nothing is sent without a live refresh', async () => {
    const { deps, calls } = make(() => refreshed(), { refreshExpiresAt: NOW - 1 });
    await expect(refreshSession(CONFIG, SLUG, NOW + 10_000, deps)).resolves.toEqual({ kind: 'unavailable' });
    expect(calls).toEqual([]);
  });

  it('a 401 request is retried once after a refresh', async () => {
    const { deps, calls } = make(() => refreshed());
    const navigation = recordingNavigation();
    const session = createApiSession(CONFIG, SLUG, {
      ...deps,
      sessionStorage: new MemoryStorage(),
      navigation,
      origin: ORIGIN,
      currentPath: () => `/${SLUG}/app/home`,
    });
    // The client's contract: on a 401 it asks for one refresh, then sends once more.
    expect(session.accessToken()).toBe('old-access');
    await expect(session.refresh()).resolves.toBe(true);
    expect(session.accessToken()).toBe('new-access');
    expect(calls.filter((c) => c.url.endsWith('/oauth2/token'))).toHaveLength(1);
    // A second 401 ends the session once, through the login page (a loop-guarded trip).
    session.unauthorized();
    session.unauthorized();
    expect(navigation.moves).toEqual([['assign', `/${SLUG}/login`]]);
    expect(session.accessToken()).toBeUndefined();
  });

  it('the timer reports an ended session once and stops', async () => {
    const { deps } = make(() => json(400, { error: 'invalid_grant' }));
    const timers: Array<() => void> = [];
    const onEnded = vi.fn();
    startRefreshTimer(CONFIG, SLUG, {
      ...deps,
      setTimeout: (run) => timers.push(run),
      clearTimeout: () => undefined,
      onEnded,
    });
    timers[0]?.();
    await vi.waitFor(() => expect(onEnded).toHaveBeenCalledOnce());
    expect(timers).toHaveLength(1);
  });

  it('the timer retries other failures with backoff', async () => {
    const { deps } = make(() => json(503, {}));
    const waits: number[] = [];
    const runs: Array<() => void> = [];
    const stop = startRefreshTimer(CONFIG, SLUG, {
      ...deps,
      setTimeout: (run, ms) => {
        waits.push(ms);
        runs.push(run);
      },
      clearTimeout: () => undefined,
      onEnded: () => undefined,
    });
    runs[0]?.();
    await vi.waitFor(() => expect(waits).toHaveLength(2));
    runs[1]?.();
    await vi.waitFor(() => expect(waits).toHaveLength(3));
    expect(waits.slice(1)).toEqual([1_000, 2_000]);
    stop();
  });
});
