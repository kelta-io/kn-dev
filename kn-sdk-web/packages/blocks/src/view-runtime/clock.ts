// The view runtime's clock (kn-dev spec p2/43 R10, R30, Q1): the zone and the week start every
// formula, time bucket and date range reads, so "today" means one thing on a page.

import type { FormulaEnvironment } from '@kn/formula';

/** Whether `zone` is an IANA zone this browser knows. */
export function isTimeZone(zone: string): boolean {
  if (zone.trim() === '' || zone.length > 64) {
    return false;
  }
  try {
    new Intl.DateTimeFormat('en', { timeZone: zone });
    return true;
  } catch {
    return false;
  }
}

/**
 * The zone a view computes in (Q1): the caller's profile zone (`/api/me` `timeZone`, which core
 * already fell back to `users.timezone.default`), else the device's, else `UTC`. A zone this
 * browser does not know is skipped.
 */
export function viewTimeZone(profileZone: string | null | undefined, deviceZone: string | null | undefined): string {
  for (const zone of [profileZone, deviceZone]) {
    if (typeof zone === 'string' && isTimeZone(zone)) {
      return zone;
    }
  }
  return 'UTC';
}

/** `calendar.week-start` (R8): an ISO weekday 1–7; anything else is Monday. */
export function weekStartOf(value: unknown): number {
  return typeof value === 'number' && Number.isInteger(value) && value >= 1 && value <= 7 ? value : 1;
}

/** The device's zone, as the browser resolves it. */
export function deviceTimeZone(): string | undefined {
  try {
    return Intl.DateTimeFormat().resolvedOptions().timeZone;
  } catch {
    return undefined;
  }
}

/** A formula environment at the current instant in `zone`. */
export function clockAt(zone: string): () => FormulaEnvironment {
  return () => ({ now: new Date().toISOString(), tz: zone });
}
