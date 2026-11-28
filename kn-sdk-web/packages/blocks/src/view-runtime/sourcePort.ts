/**
 * The view sources a block reads by name (kn-dev spec p4/16 G2). A prop marked `x-kn-source`
 * names a declared source; inside a mounted view the block reads its normalized result, its
 * paging and its retry through this port. Outside a view (a story, setup code) there is none.
 */
import { createContext, useContext, useSyncExternalStore } from 'react';
import type { Resolved, SourcePaging } from './controller.ts';

export interface ViewSourcePort {
  subscribe(listener: () => void): () => void;
  version(): number;
  /** The source's normalized result, or why there is none. */
  status(name: string): Resolved;
  /** A failed module-route read's `error` member (spec p4/16 G1), else null. */
  error(name: string): unknown;
  paging(name: string): SourcePaging;
  loadMore(name: string): void;
  /** Repeats a failed read. */
  retry(name: string): void;
  /** Every source reads again: a call changed what they read. */
  reread(): void;
  /** A binding's current value or state, for a deferred prop (kn-dev spec p2/43 R26). */
  resolve(value: unknown): Resolved;
}

export const ViewSourceContext = createContext<ViewSourcePort | null>(null);

const noSubscribe = (): (() => void) => () => {};
const noVersion = (): number => 0;

/** The port of the view around this block, re-rendering on each change; null outside a view. */
export function useViewSource(): ViewSourcePort | null {
  const port = useContext(ViewSourceContext);
  useSyncExternalStore(port?.subscribe ?? noSubscribe, port?.version ?? noVersion, port?.version ?? noVersion);
  return port;
}
