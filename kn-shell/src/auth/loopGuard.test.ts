import { describe, expect, it } from 'vitest';
import {
  CONFIG,
  discoveryRoute,
  fakeFetch,
  MemoryStorage,
  ORIGIN,
  recordingNavigation,
  SLUG,
} from '../testing/fakes.ts';
import { loginAttemptsKey } from './keys.ts';
import { loginMode, startSignIn } from './login.ts';
import { mayTripAutomatically, recordAutomaticTrip, TRIP_WINDOW_MS } from './loopGuard.ts';
import { watchSessionRemoval } from './watch.ts';

describe('the loop guard', () => {
  it('a third trip in 5 minutes is refused', () => {
    const storage = new MemoryStorage();
    expect(recordAutomaticTrip(storage, SLUG, 1_000)).toBe(true);
    expect(recordAutomaticTrip(storage, SLUG, 2_000)).toBe(true);
    expect(recordAutomaticTrip(storage, SLUG, 3_000)).toBe(false);
    expect(mayTripAutomatically(storage, SLUG, 3_000)).toBe(false);
    // Another workspace has its own budget.
    expect(recordAutomaticTrip(storage, 'other-co', 3_000)).toBe(true);
  });

  it('trips older than 5 minutes age out', () => {
    const storage = new MemoryStorage();
    recordAutomaticTrip(storage, SLUG, 1_000);
    recordAutomaticTrip(storage, SLUG, 2_000);
    expect(mayTripAutomatically(storage, SLUG, 1_000 + TRIP_WINDOW_MS)).toBe(true);
    expect(recordAutomaticTrip(storage, SLUG, 1_000 + TRIP_WINDOW_MS)).toBe(true);
    expect(JSON.parse(storage.getItem(loginAttemptsKey(SLUG)) ?? '[]')).toEqual([2_000, 1_000 + TRIP_WINDOW_MS]);
  });

  it('Ready does not reset the budget', () => {
    // Nothing but sign-out or the window clears the list: a 401 after Ready still counts.
    const storage = new MemoryStorage();
    recordAutomaticTrip(storage, SLUG, 1_000);
    recordAutomaticTrip(storage, SLUG, 2_000);
    // ... boot reached Ready in between; a later page call answers 401 and asks for a trip:
    expect(recordAutomaticTrip(storage, SLUG, 60_000)).toBe(false);
  });

  it('a manual trip is always allowed', async () => {
    const { fetch } = fakeFetch(discoveryRoute());
    const sessionStorage = new MemoryStorage();
    recordAutomaticTrip(sessionStorage, SLUG, 1_000);
    recordAutomaticTrip(sessionStorage, SLUG, 1_001);
    const deps = {
      fetch,
      timeoutMs: () => 1_000,
      navigation: recordingNavigation(),
      localStorage: new MemoryStorage(),
      sessionStorage,
      origin: ORIGIN,
      now: () => 2_000,
    };
    expect(await startSignIn(CONFIG, SLUG, 'automatic', deps)).toEqual({ kind: 'refused' });
    expect(await startSignIn(CONFIG, SLUG, 'manual', deps)).toEqual({ kind: 'redirected' });
    expect(JSON.parse(sessionStorage.getItem(loginAttemptsKey(SLUG)) ?? '[]')).toHaveLength(2);
  });

  it('a session removed by another tab does not trip', () => {
    const sessionStorage = new MemoryStorage();
    const target = new EventTarget() as unknown as Window;
    let removed = 0;
    const stop = watchSessionRemoval(SLUG, target, sessionStorage, () => {
      removed += 1;
    });
    target.dispatchEvent(new StorageEvent('storage', { key: 'kelta_auth_tokens:other-co', newValue: null }));
    expect(removed).toBe(0);
    target.dispatchEvent(new StorageEvent('storage', { key: `kelta_auth_tokens:${SLUG}`, newValue: '{}' }));
    expect(removed).toBe(0);
    target.dispatchEvent(new StorageEvent('storage', { key: `kelta_auth_tokens:${SLUG}`, newValue: null }));
    expect(removed).toBe(1);
    // The login page then shows Sign in instead of starting sign-in.
    expect(loginMode('', sessionStorage, SLUG)).toEqual({ kind: 'signed-out' });
    stop();
  });
});
