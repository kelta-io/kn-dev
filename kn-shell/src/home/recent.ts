// Recent records (spec p1/11 → End-user shell, Home; R28, finding 6): `localStorage`
// `kelta:recent-records:<slug>`, the last 10 records this browser opened, newest first. An entry
// is `{collection, id}` only: titles are read through the API after sign-in, and an entry that
// answers 404 or 403 is dropped. Sign-out removes the key (`auth/logout.ts`).
import { classifyError } from '@kn/sdk';
import { readKey, recentRecordsKey, removeKey, writeKey } from '../auth/keys.ts';

export const MAX_RECENT_RECORDS = 10;

export interface RecentRecord {
  readonly collection: string;
  readonly id: string;
}

const same = (a: RecentRecord, b: RecentRecord): boolean => a.collection === b.collection && a.id === b.id;

/** The entries, newest first. Anything malformed is dropped; nothing but `{collection, id}` survives. */
export function listRecentRecords(storage: Storage, slug: string): RecentRecord[] {
  const raw = readKey(storage, recentRecordsKey(slug));
  if (raw === null) {
    return [];
  }
  let value: unknown;
  try {
    value = JSON.parse(raw);
  } catch {
    return [];
  }
  if (!Array.isArray(value)) {
    return [];
  }
  const entries: RecentRecord[] = [];
  for (const item of value) {
    const { collection, id } = (typeof item === 'object' && item !== null ? item : {}) as Record<string, unknown>;
    if (typeof collection === 'string' && collection !== '' && typeof id === 'string' && id !== '') {
      const entry = { collection, id };
      if (!entries.some((other) => same(other, entry))) {
        entries.push(entry);
      }
    }
  }
  return entries.slice(0, MAX_RECENT_RECORDS);
}

function save(storage: Storage, slug: string, entries: readonly RecentRecord[]): void {
  if (entries.length === 0) {
    removeKey(storage, recentRecordsKey(slug));
  } else {
    writeKey(storage, recentRecordsKey(slug), JSON.stringify(entries.slice(0, MAX_RECENT_RECORDS)));
  }
}

/** Moves the record to the front. */
export function recordVisit(storage: Storage, slug: string, record: RecentRecord): void {
  const entry = { collection: record.collection, id: record.id };
  save(storage, slug, [entry, ...listRecentRecords(storage, slug).filter((other) => !same(other, entry))]);
}

/** A lookup failure that drops the entry: the record answered 404 or 403. Anything else keeps it. */
export function isGoneRecord(error: unknown): boolean {
  const kind = classifyError(error);
  return kind === 'not-found' || kind === 'forbidden';
}

/** Drops an entry whose record answered 404 or 403. */
export function dropRecentRecord(storage: Storage, slug: string, record: RecentRecord): void {
  save(
    storage,
    slug,
    listRecentRecords(storage, slug).filter((other) => !same(other, record)),
  );
}
