import { act, renderHook, waitFor } from '@testing-library/react';
import { createElement, type ReactNode, StrictMode } from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { useBoot } from '../boot/useBoot.ts';
import {
  CONFIG,
  discoveryRoute,
  fakeFetch,
  ISSUER,
  idToken,
  json,
  MemoryStorage,
  ORIGIN,
  recordingNavigation,
  SLUG,
} from '../testing/fakes.ts';
import { assignmentSwitchKey, justLoggedOutKey, loginAttemptsKey, sessionKey } from './keys.ts';
import { localLocks } from './locks.ts';
import { writeSession } from './storage.ts';
import { useLoginPage } from './useLoginPage.ts';
import { useSignedInSession } from './useSignedInSession.ts';

const strict = ({ children }: { children: ReactNode }) => createElement(StrictMode, null, children);

function signInDeps(routes = discoveryRoute()) {
  const { fetch, calls } = fakeFetch(routes);
  const navigation = recordingNavigation();
  const sessionStorage = new MemoryStorage();
  const deps = {
    fetch,
    timeoutMs: () => 30_000,
    navigation,
    localStorage: new MemoryStorage(),
    sessionStorage,
    origin: ORIGIN,
    now: () => Date.now(),
  };
  return { deps, calls, navigation, sessionStorage };
}

afterEach(() => {
  vi.useRealTimers();
});

describe('useLoginPage', () => {
  it('starts one automatic sign-in, even under StrictMode', async () => {
    const t = signInDeps();
    const { result } = renderHook(() => useLoginPage(CONFIG, SLUG, '', t.deps), { wrapper: strict });
    expect(result.current.state).toEqual({ kind: 'starting' });
    await waitFor(() => expect(t.navigation.moves).toHaveLength(1));
    expect(t.navigation.moves[0]?.[1]).toMatch(/^https:\/\/auth\.example\.com\/.*\/authorize\?/);
    expect(JSON.parse(t.sessionStorage.getItem(loginAttemptsKey(SLUG)) ?? '[]')).toHaveLength(1);
  });

  it('an error code shows its message and waits for Sign in', async () => {
    const t = signInDeps();
    const { result } = renderHook(() => useLoginPage(CONFIG, SLUG, '?error=access_denied&error_description=x', t.deps));
    expect(result.current.state).toEqual({ kind: 'error', messageKey: 'auth.error.access_denied' });
    expect(t.calls).toEqual([]);
    act(() => result.current.signIn());
    await waitFor(() => expect(t.navigation.moves).toHaveLength(1));
    // A manual trip is never counted.
    expect(t.sessionStorage.getItem(loginAttemptsKey(SLUG))).toBeNull();
  });

  it('a refused automatic trip shows "Your session could not be started"', async () => {
    const t = signInDeps();
    t.sessionStorage.setItem(loginAttemptsKey(SLUG), JSON.stringify([Date.now(), Date.now()]));
    const { result } = renderHook(() => useLoginPage(CONFIG, SLUG, '', t.deps));
    await waitFor(() => expect(result.current.state).toEqual({ kind: 'refused' }));
    expect(t.navigation.moves).toEqual([]);
  });

  it('after sign-out it shows Sign in only', () => {
    const t = signInDeps();
    t.sessionStorage.setItem(justLoggedOutKey(SLUG), 'true');
    const { result } = renderHook(() => useLoginPage(CONFIG, SLUG, '?logged_out=true', t.deps));
    expect(result.current.state).toEqual({ kind: 'signed-out' });
    expect(t.calls).toEqual([]);
  });
});

describe('useSignedInSession', () => {
  function signedIn(tokenStatus: number, tokenBody: unknown) {
    const { fetch } = fakeFetch({
      ...discoveryRoute(),
      [`${ISSUER}/oauth2/token`]: () => json(tokenStatus, tokenBody),
    });
    const localStorage = new MemoryStorage();
    const sessionStorage = new MemoryStorage();
    const navigation = recordingNavigation();
    writeSession(localStorage, SLUG, {
      accessToken: 'a',
      idToken: idToken({}, Date.now()),
      expiresAt: Date.now() + 40_000,
      refreshExpiresAt: Date.now() + 3_600_000,
      issuer: ISSUER,
    });
    const deps = {
      fetch,
      timeoutMs: () => 30_000,
      localStorage,
      sessionStorage,
      navigation,
      origin: ORIGIN,
      now: () => Date.now(),
      locks: localLocks(),
      currentPath: () => `/${SLUG}/app/home`,
      window,
    };
    return { deps, localStorage, sessionStorage, navigation };
  }

  it('a refresh that ends the session goes to the login page once', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'Date'] });
    const t = signedIn(400, { error: 'invalid_grant' });
    renderHook(() => useSignedInSession(CONFIG, SLUG, t.deps));
    await act(() => vi.advanceTimersByTimeAsync(9_000));
    expect(t.navigation.moves).toEqual([]);
    await act(() => vi.advanceTimersByTimeAsync(2_000));
    await vi.waitFor(() => expect(t.navigation.moves).toEqual([['assign', `/${SLUG}/login`]]));
    expect(t.localStorage.getItem(sessionKey(SLUG))).toBeNull();
    expect(t.sessionStorage.getItem(`kelta_auth_return_to:${SLUG}`)).toBe(`/${SLUG}/app/home`);
  });

  it('a sign-out in another tab shows the signed-out login page, and unmount stops watching', () => {
    const t = signedIn(200, {});
    const { unmount } = renderHook(() => useSignedInSession(CONFIG, SLUG, t.deps));
    window.dispatchEvent(new StorageEvent('storage', { key: sessionKey(SLUG), newValue: null }));
    expect(t.navigation.moves).toEqual([['assign', `/${SLUG}/login`]]);
    expect(t.sessionStorage.getItem(justLoggedOutKey(SLUG))).toBe('true');
    unmount();
    window.dispatchEvent(new StorageEvent('storage', { key: sessionKey(SLUG), newValue: null }));
    expect(t.navigation.moves).toHaveLength(1);
  });

  it('a switch in another tab reloads this page on the new binding (kn-dev spec p9/02 C16)', () => {
    const t = signedIn(200, {});
    const { unmount } = renderHook(() => useSignedInSession(CONFIG, SLUG, t.deps));
    window.dispatchEvent(new StorageEvent('storage', { key: assignmentSwitchKey('other-co'), newValue: '1' }));
    expect(t.navigation.moves).toEqual([]);
    window.dispatchEvent(new StorageEvent('storage', { key: assignmentSwitchKey(SLUG), newValue: '1' }));
    expect(t.navigation.moves).toEqual([['replace', `/${SLUG}/app/home`]]);
    unmount();
    window.dispatchEvent(new StorageEvent('storage', { key: assignmentSwitchKey(SLUG), newValue: '2' }));
    expect(t.navigation.moves).toHaveLength(1);
  });
});

describe('useBoot', () => {
  it('shows the outcome and runs again on Retry', async () => {
    const loadConfig = vi.fn(async () => CONFIG);
    const deps = {
      location: { pathname: '/', search: '', hash: '' },
      fetch: fakeFetch({}).fetch,
      timeoutMs: () => 30_000,
      localStorage: new MemoryStorage(),
      sessionStorage: new MemoryStorage(),
      navigation: recordingNavigation(),
      locks: localLocks(),
      now: () => Date.now(),
      origin: ORIGIN,
      sleep: async () => undefined,
      isSecureContext: () => true,
      apiFor: () => {
        throw new Error('no API call at the chooser');
      },
      setTimeoutMs: () => undefined,
      loadConfig,
    };
    const { result } = renderHook(() => useBoot(deps));
    expect(result.current.state).toEqual({ kind: 'loading' });
    await waitFor(() => expect(result.current.state).toEqual({ kind: 'chooser', config: CONFIG }));
    act(() => result.current.retry());
    await waitFor(() => expect(loadConfig).toHaveBeenCalledTimes(2));
    await waitFor(() => expect(result.current.state.kind).toBe('chooser'));
  });
});
