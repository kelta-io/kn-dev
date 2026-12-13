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
import { assignmentSwitchKey, sessionKey } from './keys.ts';
import { type LockManagerLike, localLocks } from './locks.ts';
import { refreshLockName } from './refresh.ts';
import { readSession, writeSession } from './storage.ts';
import { type SwitchDeps, switchAssignment } from './switch.ts';
import { readTransaction } from './transaction.ts';

// oauth4webapi checks the ID token's `exp` and `iat` against the real clock.
const NOW = Date.now();
const PAGE = `/${SLUG}/app/o/projects/p1`;

function make(tokenHandler: Handler) {
  const { fetch, calls } = fakeFetch({ ...discoveryRoute(), [`${ISSUER}/oauth2/token`]: tokenHandler });
  const localStorage = new MemoryStorage();
  const sessionStorage = new MemoryStorage();
  const navigation = recordingNavigation();
  const inner = localLocks();
  const locked: string[] = [];
  const locks: LockManagerLike = {
    request: (name, callback) => {
      locked.push(name);
      return inner.request(name, callback);
    },
  };
  const notify = vi.fn();
  writeSession(localStorage, SLUG, {
    accessToken: 'old-access',
    idToken: idToken({}, NOW),
    expiresAt: NOW + 600_000,
    refreshExpiresAt: NOW + 86_400_000,
    issuer: ISSUER,
  });
  const deps: SwitchDeps = {
    fetch,
    timeoutMs: () => 30_000,
    localStorage,
    sessionStorage,
    navigation,
    locks,
    now: () => NOW,
    origin: ORIGIN,
    currentPath: () => PAGE,
    tokenChanges: { notify },
  };
  return { deps, calls, localStorage, sessionStorage, navigation, locked, notify };
}

const tokenCalls = (calls: ReturnType<typeof make>['calls']) =>
  calls.filter((call) => call.url.endsWith('/oauth2/token'));

describe('the assignment switch (kn-dev spec p9/02 C16)', () => {
  it('switch refreshes under the refresh lock and reboots', async () => {
    const t = make(() =>
      json(200, {
        access_token: 'switched-access',
        token_type: 'Bearer',
        expires_in: 3600,
        refresh_expires_in: 7200,
      }),
    );
    await expect(switchAssignment(CONFIG, SLUG, 'a2', t.deps)).resolves.toEqual({ kind: 'switched' });
    expect(t.locked).toEqual([refreshLockName(SLUG)]);
    // The refresh grant with the one extension parameter; the refresh token is the cookie (R19).
    const [call] = tokenCalls(t.calls);
    const body = new URLSearchParams(call?.body);
    expect(body.get('grant_type')).toBe('refresh_token');
    expect(body.get('org_assignment')).toBe('a2');
    expect(body.has('refresh_token')).toBe(false);
    expect(call?.credentials).toBe('include');
    expect(call?.headers.has('Authorization')).toBe(false);
    // writeSession: the new access token, the old ID token kept when the answer has none.
    const stored = readSession(t.localStorage, SLUG, ISSUER);
    expect(stored?.accessToken).toBe('switched-access');
    expect(stored?.idToken).toBe(idToken({}, NOW));
    // The token change feed, the other tabs, then the reboot at the app's root.
    expect(t.notify).toHaveBeenCalledOnce();
    expect(t.localStorage.getItem(assignmentSwitchKey(SLUG))).toBe(String(NOW));
    expect(t.navigation.moves).toEqual([['assign', `/${SLUG}/app`]]);
  });

  it('step-up re-authorizes with select_account', async () => {
    const t = make(() => json(400, { error: 'insufficient_user_authentication', error_description: 'step up' }));
    const before = t.localStorage.getItem(sessionKey(SLUG));
    await expect(switchAssignment(CONFIG, SLUG, 'a2', t.deps)).resolves.toEqual({ kind: 'select' });
    expect(t.navigation.moves).toHaveLength(1);
    const [move, target] = t.navigation.moves[0] ?? [];
    expect(move).toBe('assign');
    const url = new URL(target ?? '');
    expect(`${url.origin}${url.pathname}`).toBe(`${ISSUER}/oauth2/authorize`);
    expect(url.searchParams.get('prompt')).toBe('select_account');
    expect(readTransaction(t.sessionStorage, SLUG)?.returnTo).toBe(PAGE);
    // Nothing was spent: the session stays until the callback replaces it.
    expect(t.localStorage.getItem(sessionKey(SLUG))).toBe(before);
    expect(t.notify).not.toHaveBeenCalled();
  });

  it('invalid_target changes nothing', async () => {
    const t = make(() => json(400, { error: 'invalid_target', error_description: 'not a live assignment' }));
    const before = t.localStorage.getItem(sessionKey(SLUG));
    await expect(switchAssignment(CONFIG, SLUG, 'someone-elses', t.deps)).resolves.toEqual({
      kind: 'invalid-target',
    });
    expect(t.localStorage.getItem(sessionKey(SLUG))).toBe(before);
    expect(t.localStorage.getItem(assignmentSwitchKey(SLUG))).toBeNull();
    expect(t.navigation.moves).toEqual([]);
    expect(t.notify).not.toHaveBeenCalled();
  });

  it('a session without a live refresh re-authorizes without sending anything', async () => {
    const t = make(() => json(500, {}));
    writeSession(t.localStorage, SLUG, {
      accessToken: 'old-access',
      idToken: idToken({}, NOW),
      expiresAt: NOW + 600_000,
      refreshExpiresAt: NOW - 1,
      issuer: ISSUER,
    });
    await expect(switchAssignment(CONFIG, SLUG, 'a2', t.deps)).resolves.toEqual({ kind: 'select' });
    expect(tokenCalls(t.calls)).toEqual([]);
    expect(new URL(t.navigation.moves[0]?.[1] ?? '').searchParams.get('prompt')).toBe('select_account');
  });

  it('invalid_grant ends the session and goes to sign-in', async () => {
    const t = make(() => json(400, { error: 'invalid_grant' }));
    await expect(switchAssignment(CONFIG, SLUG, 'a2', t.deps)).resolves.toEqual({ kind: 'ended' });
    expect(t.localStorage.getItem(sessionKey(SLUG))).toBeNull();
    expect(t.navigation.moves).toEqual([['assign', `/${SLUG}/login`]]);
  });

  it('a busy issuer changes nothing and reports a failure', async () => {
    const t = make(() => json(503, {}));
    const outcome = await switchAssignment(CONFIG, SLUG, 'a2', t.deps);
    expect(outcome.kind).toBe('failed');
    expect(readSession(t.localStorage, SLUG, ISSUER)?.accessToken).toBe('old-access');
    expect(t.navigation.moves).toEqual([]);
  });
});
