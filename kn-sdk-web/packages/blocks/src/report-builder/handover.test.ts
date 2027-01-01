import { describe, expect, it } from 'vitest';
import { START } from '../testing/reportBuilder.ts';
import { handReport, takeHanded } from './handover.ts';

function tab() {
  const kept = new Map<string, string>();
  return {
    kept,
    storage: {
      getItem: (key: string) => kept.get(key) ?? null,
      setItem: (key: string, value: string) => void kept.set(key, value),
      removeItem: (key: string) => void kept.delete(key),
    },
  };
}

describe('a report handed to the builder (kn-dev spec p11/07 R12)', () => {
  it('is read once, by the person it is for', () => {
    const { kept, storage } = tab();
    expect(handReport(storage, 'u1', START)).toBe(true);
    expect(takeHanded(storage, 'u2')).toBeNull();
    expect(takeHanded(storage, 'u1')).toEqual(START);
    expect(takeHanded(storage, 'u1')).toBeNull();
    expect(kept.size).toBe(0);
  });

  it('says when the tab keeps nothing', () => {
    const full = {
      ...tab().storage,
      setItem: () => {
        throw new Error('full');
      },
    };
    expect(handReport(full, 'u1', START)).toBe(false);
    expect(handReport(null, 'u1', START)).toBe(false);
    expect(takeHanded(null, 'u1')).toBeNull();
  });

  it('anything else under its key is none', () => {
    const { storage } = tab();
    for (const other of [{}, [], 'x', { datasets: 1 }]) {
      handReport(storage, 'u1', other);
      expect(takeHanded(storage, 'u1')).toBeNull();
    }
  });
});
