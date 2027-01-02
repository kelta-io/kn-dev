import { expect, it } from 'vitest';
import { fakeStorage, START } from '../testing/reportBuilder.ts';
import { keptNew, reportKey } from './draft.ts';

const written = { title: 'Orders', description: null, definition: START };
const key = reportKey(null, 'u1');

it('a report never saved comes back as it was, to the person who wrote it', () => {
  const storage = fakeStorage();
  storage.setItem(key, JSON.stringify({ changes: written, etag: null }));
  expect(keptNew(storage, 'u1')).toEqual(written);
  expect(keptNew(storage, 'u2')).toBeNull();
  expect(keptNew(null, 'u1')).toBeNull();
});

it.each(['', '{', '[]', '{"changes":{"title":1}}', '{"changes":{"title":"a","description":null,"definition":{}}}'])(
  'is none when it is something else: %s',
  (text) => {
    const storage = fakeStorage();
    storage.setItem(key, text);
    expect(keptNew(storage, 'u1')).toBeNull();
  },
);
