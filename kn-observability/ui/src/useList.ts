import { useEffect, useState } from 'react';
import type { Answer, Page } from './api.ts';

export type ListState<T> = { readonly kind: 'loading' } | Answer<Page<T>>;

/**
 * One list page for `query`, refetched when `key` changes (a filter, Refresh, Next page). No
 * timer (C26: a Refresh button costs nothing when idle). A newer fetch aborts the older one.
 */
export function useList<T>(
  fetch: (query: ReadonlyArray<readonly [string, string]>, signal: AbortSignal) => Promise<Answer<Page<T>>>,
  query: () => ReadonlyArray<readonly [string, string]>,
  key: string,
): ListState<T> {
  const [state, setState] = useState<ListState<T>>({ kind: 'loading' });
  // `key` names every input of `query` and `fetch`; they are read once per key.
  // biome-ignore lint/correctness/useExhaustiveDependencies: refetch exactly when the key changes
  useEffect(() => {
    const controller = new AbortController();
    setState({ kind: 'loading' });
    fetch(query(), controller.signal).then(
      (answer) => {
        if (!controller.signal.aborted) {
          setState(answer);
        }
      },
      () => {
        if (!controller.signal.aborted) {
          setState({ kind: 'unavailable' });
        }
      },
    );
    return () => controller.abort();
  }, [key]);
  return state;
}

export type AnswerState<T> = { readonly kind: 'loading' } | Answer<T>;

/** One answer for `query`, refetched when `key` changes, as `useList` (spec p5/18 C15). */
export function useAnswer<T>(
  fetch: (query: ReadonlyArray<readonly [string, string]>, signal: AbortSignal) => Promise<Answer<T>>,
  query: () => ReadonlyArray<readonly [string, string]>,
  key: string,
): AnswerState<T> {
  const [state, setState] = useState<AnswerState<T>>({ kind: 'loading' });
  // biome-ignore lint/correctness/useExhaustiveDependencies: refetch exactly when the key changes
  useEffect(() => {
    const controller = new AbortController();
    setState({ kind: 'loading' });
    fetch(query(), controller.signal).then(
      (answer) => {
        if (!controller.signal.aborted) {
          setState(answer);
        }
      },
      () => {
        if (!controller.signal.aborted) {
          setState({ kind: 'unavailable' });
        }
      },
    );
    return () => controller.abort();
  }, [key]);
  return state;
}
