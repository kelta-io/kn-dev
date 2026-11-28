import type { TreeLevel, TreeSelectPayload } from '@kn/blocks';
import { createContext, useContext } from 'react';

/** The app tree's selection (kn-dev spec p2/42 R4, R9): what a scoped list and the home page read. */
export interface HierarchySelection {
  readonly tree: string;
  readonly levels: readonly TreeLevel[];
  readonly selected: TreeSelectPayload | null;
}

export const Selection = createContext<HierarchySelection | null>(null);

export function useHierarchySelection(): HierarchySelection | null {
  return useContext(Selection);
}
