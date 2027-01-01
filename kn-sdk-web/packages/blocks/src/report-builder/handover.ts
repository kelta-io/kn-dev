// A report another page began (kn-dev spec p11/07 R12): the host keeps it among the tab's drafts, which
// sign-out clears, until the builder has read it, once.
import type { DraftStorage } from '../context.tsx';
import type { Report } from './types.ts';

/** The builder's address asks for it (`?from=list`), so one that was never opened is not taken up later. */
export const HANDED_QUERY: Readonly<Record<string, string>> = { from: 'list' };

const handedKey = (user: string): string => `report-handed:${user}`;

/** Keeps `definition` for the builder; false where the tab keeps nothing. */
export function handReport(storage: DraftStorage | null, user: string, definition: unknown): boolean {
  if (storage === null) return false;
  try {
    storage.setItem(handedKey(user), JSON.stringify(definition));
    return true;
  } catch {
    return false;
  }
}

/** The report handed over, which is then no longer kept. */
export function takeHanded(storage: DraftStorage | null, user: string): Report | null {
  try {
    const kept = storage?.getItem(handedKey(user)) ?? null;
    storage?.removeItem(handedKey(user));
    const value = JSON.parse(kept ?? 'null') as Partial<Report> | null;
    return typeof value === 'object' && value !== null && Array.isArray(value.datasets) ? (value as Report) : null;
  } catch {
    return null;
  }
}
