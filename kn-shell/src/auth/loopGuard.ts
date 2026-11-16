// The loop guard (spec p1/11 → Boot, Loop guard; R13, C5): a tab makes at most two automatic
// trips to the provider per workspace in five minutes. Ready never clears the list; entries age
// out. A manual click on Sign in is never counted and never refused.
import { loginAttemptsKey, readKey, writeKey } from './keys.ts';

export const TRIP_WINDOW_MS = 5 * 60_000;
export const MAX_AUTOMATIC_TRIPS = 2;

function recentTrips(storage: Storage, slug: string, now: number): number[] {
  const raw = readKey(storage, loginAttemptsKey(slug));
  if (raw === null) {
    return [];
  }
  try {
    const value: unknown = JSON.parse(raw);
    return Array.isArray(value)
      ? value.filter((t): t is number => typeof t === 'number' && t > now - TRIP_WINDOW_MS && t <= now)
      : [];
  } catch {
    return [];
  }
}

/** `true` when this tab may make an automatic trip for the workspace now. */
export function mayTripAutomatically(storage: Storage, slug: string, now: number): boolean {
  return recentTrips(storage, slug, now).length < MAX_AUTOMATIC_TRIPS;
}

/**
 * Records an automatic trip if the budget allows it. Returns `false`, and records nothing, when
 * the tab already made two in the last five minutes.
 */
export function recordAutomaticTrip(storage: Storage, slug: string, now: number): boolean {
  const trips = recentTrips(storage, slug, now);
  if (trips.length >= MAX_AUTOMATIC_TRIPS) {
    return false;
  }
  writeKey(storage, loginAttemptsKey(slug), JSON.stringify([...trips, now]));
  return true;
}
