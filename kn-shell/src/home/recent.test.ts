import { ApiError } from '@kn/sdk';
import { describe, expect, it } from 'vitest';
import { recentRecordsKey } from '../auth/keys.ts';
import { MemoryStorage, SLUG } from '../testing/fakes.ts';
import { dropRecentRecord, isGoneRecord, listRecentRecords, MAX_RECENT_RECORDS, recordVisit } from './recent.ts';

const httpError = (status: number, code: string): ApiError =>
  new ApiError({ kind: 'http', status, errors: [{ status: String(status), code }] });

describe('home/recent', () => {
  it('stores collection and id only', () => {
    const storage = new MemoryStorage();
    recordVisit(storage, SLUG, {
      collection: 'orders',
      id: 'r1',
      title: 'Order 1',
      email: 'someone@example.com',
    } as unknown as { collection: string; id: string });
    expect(JSON.parse(storage.getItem(recentRecordsKey(SLUG)) ?? 'null')).toEqual([{ collection: 'orders', id: 'r1' }]);
    // A stored entry with more is read back with collection and id only.
    storage.setItem(recentRecordsKey(SLUG), JSON.stringify([{ collection: 'a', id: '1', title: 'x' }, { id: '2' }, 7]));
    expect(listRecentRecords(storage, SLUG)).toEqual([{ collection: 'a', id: '1' }]);
  });

  it('keeps the last 10, newest first, without duplicates', () => {
    const storage = new MemoryStorage();
    for (let i = 0; i < 12; i += 1) {
      recordVisit(storage, SLUG, { collection: 'orders', id: `r${i}` });
    }
    recordVisit(storage, SLUG, { collection: 'orders', id: 'r5' });
    const entries = listRecentRecords(storage, SLUG);
    expect(entries).toHaveLength(MAX_RECENT_RECORDS);
    expect(entries[0]).toEqual({ collection: 'orders', id: 'r5' });
    expect(entries.filter((entry) => entry.id === 'r5')).toHaveLength(1);
    expect(entries.some((entry) => entry.id === 'r0')).toBe(false);
  });

  it('is kept per workspace', () => {
    const storage = new MemoryStorage();
    recordVisit(storage, SLUG, { collection: 'orders', id: 'r1' });
    expect(listRecentRecords(storage, 'other-co')).toEqual([]);
  });

  it('drops an entry that answers 404 or 403', () => {
    expect(isGoneRecord(httpError(404, 'NOT_FOUND'))).toBe(true);
    expect(isGoneRecord(httpError(403, 'FORBIDDEN'))).toBe(true);
    // Anything else keeps the entry: the record may come back.
    expect(isGoneRecord(httpError(503, 'SERVICE_UNAVAILABLE'))).toBe(false);
    expect(isGoneRecord(httpError(404, 'TENANT_NOT_FOUND'))).toBe(false);
    expect(isGoneRecord(new ApiError({ kind: 'network' }))).toBe(false);
    expect(isGoneRecord(null)).toBe(false);

    const storage = new MemoryStorage();
    recordVisit(storage, SLUG, { collection: 'orders', id: 'r1' });
    recordVisit(storage, SLUG, { collection: 'orders', id: 'r2' });
    dropRecentRecord(storage, SLUG, { collection: 'orders', id: 'r1' });
    expect(listRecentRecords(storage, SLUG)).toEqual([{ collection: 'orders', id: 'r2' }]);
    dropRecentRecord(storage, SLUG, { collection: 'orders', id: 'r2' });
    expect(storage.getItem(recentRecordsKey(SLUG))).toBeNull();
  });
});
