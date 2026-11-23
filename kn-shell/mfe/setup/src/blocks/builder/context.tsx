// The builder's blocks stand apart in the view tree (an admin may rearrange them, R2); the root
// block's provider is what ties them to one store.
import { createContext, useContext, useSyncExternalStore } from 'react';
import type { BuilderState, BuilderStore } from './store.ts';

export const BuilderContext = createContext<BuilderStore | null>(null);

export function useBuilderStore(): BuilderStore {
  const store = useContext(BuilderContext);
  if (store === null) {
    throw new Error('a builder block stands outside kn.view-builder');
  }
  return store;
}

/** One slice of the state; a component repaints only when its slice changes. */
export function useBuilder<T>(select: (state: BuilderState) => T): T {
  const store = useBuilderStore();
  return useSyncExternalStore(store.subscribe, () => select(store.get()));
}

/** Setup views and record detail layouts share a live design surface. */
export function useLiveDesign(): boolean {
  return useBuilder((state) => state.row?.area === 'setup' || state.recordKind?.slot === 'detail.page');
}
