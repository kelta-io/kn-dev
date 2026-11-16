// The setup bundle's blocks a view's tree names (kn-dev spec p2/41): each through the bundle loader,
// by hash, when the view first mounts it. A key no bundle exposes as a block stays out of the
// registry, so the node shows the runtime's placeholder and requests nothing. The record actions
// its props name (`kn.record-detail`'s `actions`) load the same way, for the blocks provider.
// A security path (kn-dev spec p4/08 C10): `nodeTypes` and `propStrings` also feed module key
// resolution (`views/moduleBlocks.tsx`), and a first-party block here always wins over a module's.
import type { RecordAction } from '@kn/blocks';
import {
  type AdmittedView,
  createViewRegistry,
  type ViewRegistry,
  type ViewRegistryEntry,
} from '@kn/blocks/view-runtime';
import { useCallback, useEffect, useMemo, useState } from 'react';
import type { ViewBlockLoader } from '../router/targets.ts';
import { useShell } from '../shell/context.tsx';

/** Every node type of a definition's tree, at any depth of any slot. */
export function nodeTypes(nodes: unknown, found: Set<string> = new Set()): Set<string> {
  if (!Array.isArray(nodes)) {
    return found;
  }
  for (const node of nodes as readonly { readonly type?: unknown; readonly slots?: unknown }[]) {
    if (typeof node.type === 'string') {
      found.add(node.type);
    }
    for (const slot of Object.values((node.slots ?? {}) as Readonly<Record<string, unknown>>)) {
      nodeTypes(slot, found);
    }
  }
  return found;
}

/** Every string a definition's props hold, at any depth, in any node of any slot. */
export function propStrings(nodes: unknown, found: Set<string> = new Set()): Set<string> {
  const visit = (value: unknown): void => {
    if (typeof value === 'string') {
      found.add(value);
    } else if (Array.isArray(value)) {
      value.forEach(visit);
    } else if (typeof value === 'object' && value !== null) {
      Object.values(value).forEach(visit);
    }
  };
  if (!Array.isArray(nodes)) {
    return found;
  }
  for (const node of nodes as readonly { readonly props?: unknown; readonly slots?: unknown }[]) {
    visit(node.props);
    for (const slot of Object.values((node.slots ?? {}) as Readonly<Record<string, unknown>>)) {
      propStrings(slot, found);
    }
  }
  return found;
}

/** A record action as its bundle exposes it, with the messages it brings. */
type LoadedAction = RecordAction & { readonly messages?: Readonly<Record<string, string>> };

/** A block as its bundle exposes it: its registry entry, and the messages it brings. */
type LoadedBlock = ViewRegistryEntry & { readonly messages?: Readonly<Record<string, string>> };

export type BlockLoad =
  | { readonly state: 'loading' }
  | { readonly state: 'failed'; readonly retry: () => void }
  | {
      readonly state: 'ready';
      readonly registry: ViewRegistry;
      readonly actions: Readonly<Record<string, RecordAction>>;
    };

const keyList = (keys: Iterable<string>, kind: string, blocks: ViewBlockLoader): string =>
  [...keys]
    .filter((key) => blocks.kindOf(key) === kind)
    .sort()
    .join(' ');

const split = (keys: string): readonly string[] => (keys === '' ? [] : keys.split(' '));

/**
 * Loads the blocks `view` names and the record actions its props name; a bundle's messages join
 * the catalog as defaults (add-only).
 */
export function useViewBlocks(view: AdmittedView, blocks: ViewBlockLoader): BlockLoad {
  const { addMessages } = useShell();
  const keys = useMemo(() => keyList(nodeTypes(view.definition.nodes), 'block', blocks), [view, blocks]);
  const actionKeys = useMemo(() => keyList(propStrings(view.definition.nodes), 'action', blocks), [view, blocks]);
  const [load, setLoad] = useState<BlockLoad>({ state: 'loading' });
  const [attempt, setAttempt] = useState(0);
  const retry = useCallback(() => {
    setLoad({ state: 'loading' });
    setAttempt((value) => value + 1);
  }, []);
  // biome-ignore lint/correctness/useExhaustiveDependencies: `attempt` is what Retry changes.
  useEffect(() => {
    let live = true;
    const actionNames = split(actionKeys);
    Promise.all([
      Promise.all(split(keys).map((key) => blocks.load(key) as Promise<LoadedBlock>)),
      Promise.all(actionNames.map((key) => blocks.load(key) as Promise<LoadedAction>)),
    ]).then(
      ([entries, actions]) => {
        if (live) {
          for (const entry of [...entries, ...actions]) {
            if (entry.messages !== undefined) {
              addMessages(entry.messages);
            }
          }
          setLoad({
            state: 'ready',
            registry: createViewRegistry(entries),
            actions: Object.fromEntries(actions.map((action, index) => [actionNames[index], action])),
          });
        }
      },
      () => {
        if (live) {
          setLoad({ state: 'failed', retry });
        }
      },
    );
    return () => {
      live = false;
    };
  }, [keys, actionKeys, blocks, addMessages, attempt, retry]);
  return load;
}
