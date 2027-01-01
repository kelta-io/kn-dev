import { describe, expect, it } from 'vitest';
import { undo } from '../design/history.ts';
import { fakeStorage, START } from '../testing/reportBuilder.ts';
import {
  draftKey,
  dropDraft,
  keepDraft,
  readDraft,
  sameWritten,
  startWriting,
  UNDO_STEPS,
  type Written,
  write,
} from './draft.ts';

const written: Written = { title: 'Orders', description: null, definition: START };
const titled = (title: string): Written => ({ ...written, title });

describe('undo (R4)', () => {
  it('joins what is typed within 400 ms, and keeps a whole edit apart', () => {
    let history = startWriting(written);
    history = write(history, titled('O'), 1000, false);
    history = write(history, titled('Or'), 1300, false);
    history = write(history, titled('Ord'), 1600, false);
    expect(history.past).toHaveLength(1);
    history = write(history, titled('Orde'), 2100, false);
    history = write(history, titled('By region'), 2200, true);
    expect(history.past).toHaveLength(3);
    expect(undo(history).present.title).toBe('Orde');
  });

  it('goes back a hundred steps', () => {
    let history = startWriting(written);
    for (let n = 0; n < 130; n += 1) history = write(history, titled(String(n)), n * 1000, true);
    expect(history.past).toHaveLength(UNDO_STEPS);
  });
});

describe('the copy in the tab (R4)', () => {
  const key = draftKey('rpt_1', 'u1');

  it('is of one workspace, report and person, and comes back as it was', () => {
    const storage = fakeStorage();
    expect(draftKey(null, 'u1')).not.toBe(draftKey(null, 'u2'));
    keepDraft(storage, key, { written, base: written, etag: '"3"' });
    expect(readDraft(storage, key)).toEqual({ written, base: written, etag: '"3"' });
    dropDraft(storage, key);
    expect(readDraft(storage, key)).toBeNull();
  });

  it.each(['', '{', '[]', '{"written":{"title":1}}', '{"written":{"title":"a","description":null,"definition":{}}}'])(
    'is none when it is something else: %s',
    (text) => {
      const storage = fakeStorage();
      storage.setItem(key, text);
      expect(readDraft(storage, key)).toBeNull();
    },
  );

  it('is done without in a tab that keeps nothing', () => {
    const refusing = {
      getItem: () => null,
      setItem: () => {
        throw new Error('full');
      },
      removeItem: () => undefined,
    };
    expect(() => keepDraft(refusing, key, { written, base: null, etag: null })).not.toThrow();
    expect(() => keepDraft(null, key, { written, base: null, etag: null })).not.toThrow();
  });
});

it('two definitions written in another order are one', () => {
  const turned = Object.fromEntries(Object.entries(START).reverse()) as unknown as Written['definition'];
  expect(sameWritten(written, { ...written, definition: turned })).toBe(true);
  expect(sameWritten(written, titled('x'))).toBe(false);
});
