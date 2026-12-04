// The shell's own view blocks (kn-dev spec p6/09 C18, p6/12 C30, p2/22 → Favorites, p1/11 → Home): first-party components any view, app or
// setup, may place, with no bundle to load. Each joins its code to its contract in the generated
// `compiled.json` (`pnpm run catalog`), since runtime code never reads a descriptor; `SHELL_BLOCKS`
// is a literal table `scripts/catalog.mjs` reads for S1. `withShellBlocks` adds them to a view's
// registry before module keys resolve, so a module never takes one of these keys.
import {
  createViewRegistry,
  type ViewComponentProps,
  type ViewRegistry,
  type ViewRegistryEntry,
} from '@kn/blocks/view-runtime';
import type { ComponentType } from 'react';
import compiled from './compiled.json' with { type: 'json' };
import { DocumentsBlock } from './documents.tsx';
import { FavoritesBlock } from './favorites.tsx';
import { FileInputBlock } from './fileInput.tsx';
import { RecentItemsBlock } from './recentItems.tsx';

type Contract = Omit<ViewRegistryEntry, 'Component' | 'bundle' | 'role' | 'children'>;

const SHELL_BLOCKS: Readonly<Record<string, ComponentType<ViewComponentProps>>> = {
  'kn.documents': DocumentsBlock,
  'kn.favorites': FavoritesBlock,
  'kn.file-input': FileInputBlock,
  'kn.recent-items': RecentItemsBlock,
};

function entryOf(key: string, Component: ComponentType<ViewComponentProps>): ViewRegistryEntry {
  const contract = (compiled as unknown as readonly Contract[]).find((entry) => entry.key === key);
  if (contract === undefined) {
    throw new Error(`${key} has no compiled contract: run pnpm run catalog`);
  }
  return { ...contract, bundle: null, Component };
}

/** The shell's view blocks as registry entries. */
export const SHELL_VIEW_BLOCKS: readonly ViewRegistryEntry[] = Object.entries(SHELL_BLOCKS).map(([key, Component]) =>
  entryOf(key, Component),
);

let compiledWithShell: ViewRegistry | null = null;
const extended = new WeakMap<ViewRegistry, ViewRegistry>();

/** `base` (default the compiled table) with the shell's blocks; one registry per base. */
export function withShellBlocks(base?: ViewRegistry): ViewRegistry {
  if (base === undefined) {
    compiledWithShell ??= createViewRegistry(SHELL_VIEW_BLOCKS);
    return compiledWithShell;
  }
  let registry = extended.get(base);
  if (registry === undefined) {
    registry = new Map([...base, ...SHELL_VIEW_BLOCKS.map((entry) => [entry.key, entry] as const)]);
    extended.set(base, registry);
  }
  return registry;
}
