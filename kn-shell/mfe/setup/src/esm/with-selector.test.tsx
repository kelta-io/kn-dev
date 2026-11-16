import { act, renderHook } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { useSyncExternalStoreWithSelector } from './with-selector.ts';

function store<T>(initial: T) {
  let state = initial;
  const listeners = new Set<() => void>();
  return {
    get: () => state,
    set: (next: T) => {
      state = next;
      for (const listener of listeners) {
        listener();
      }
    },
    subscribe: (listener: () => void) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
  };
}

describe('useSyncExternalStoreWithSelector', () => {
  it('selects from the store and follows its changes', () => {
    const s = store({ count: 1, other: 'a' });
    const { result } = renderHook(() =>
      useSyncExternalStoreWithSelector(s.subscribe, s.get, undefined, (state) => state.count),
    );
    expect(result.current).toBe(1);
    act(() => s.set({ count: 2, other: 'a' }));
    expect(result.current).toBe(2);
  });

  it('keeps the previous selection while the equality check holds', () => {
    const s = store({ ids: [1, 2], other: 'a' });
    const sameIds = (a: readonly number[], b: readonly number[]) =>
      a.length === b.length && a.every((id, index) => id === b[index]);
    const select = (state: { ids: number[] }) => [...state.ids];
    const { result } = renderHook(() =>
      useSyncExternalStoreWithSelector(s.subscribe, s.get, undefined, select, sameIds),
    );
    const first = result.current;
    act(() => s.set({ ids: [1, 2], other: 'b' }));
    expect(result.current).toBe(first);
    act(() => s.set({ ids: [1, 3], other: 'b' }));
    expect(result.current).toEqual([1, 3]);
  });
});
