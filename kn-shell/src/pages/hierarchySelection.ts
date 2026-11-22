import { createContext, useContext } from 'react';
import type { DirectoryRow, ListScope } from './directoryRecords.ts';
export const Selection = createContext<{
  selected?: DirectoryRow | undefined;
  overview: boolean;
  roots: DirectoryRow[];
  path: DirectoryRow[];
  listScopes: Record<string, ListScope[]>;
  ready: boolean;
} | null>(null);

export function useHierarchySelection() {
  return useContext(Selection);
}
