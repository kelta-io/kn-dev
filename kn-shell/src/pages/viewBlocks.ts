// The setup bundle's blocks and record actions a view reaches (kn-dev spec p2/41, p2/46 PR 3): each
// through the bundle loader, by hash, only when the core first draws it. A key no bundle exposes as
// a block stays out of the registry, so its node shows the runtime's placeholder and loads nothing.
// The record actions a drawn node's props name (`kn.record-detail`'s `actions`) load the same way,
// for the blocks provider. A security path: this is which code a view's keys reach.
import type { RecordAction } from '@kn/blocks';
import { createViewRegistry, type ViewRegistry, type ViewRegistryEntry } from '@kn/blocks/view-runtime';
import type { TreeStore } from '@kn/ui-core';
import { createElement, lazy, Suspense, useEffect, useState } from 'react';
import type { ViewBlockLoader } from '../router/targets.ts';
import { useShell } from '../shell/context.tsx';
import setupContracts from '../views/setup-compiled.json' with { type: 'json' };
import { withShellBlocks } from '../views/shellBlocks.tsx';

/** A setup block's compiled contract, with its table role from the bundle's `exposes.json`. */
type Contract = Omit<ViewRegistryEntry, 'Component' | 'children'>;
type Messages = Readonly<Record<string, string>>;

/** A block as its bundle exposes it: its registry entry, and the messages it brings. */
type LoadedBlock = ViewRegistryEntry & { readonly messages?: Messages };
/** A record action as its bundle exposes it, with the messages it brings. */
type LoadedAction = RecordAction & { readonly messages?: Messages };

const registries = new WeakMap<ViewBlockLoader, ViewRegistry>();

/**
 * The registry of a setup row: the compiled table, the shell's blocks and every block the setup
 * bundle exposes, each a lazy chunk that loads the first time a node of its key is drawn. Its
 * messages join the catalog as defaults (add-only).
 */
export function setupRegistry(blocks: ViewBlockLoader, addMessages: (messages: Messages) => void): ViewRegistry {
  const known = registries.get(blocks);
  if (known !== undefined) return known;
  const entries = (setupContracts as unknown as readonly Contract[])
    .filter((contract) => blocks.kindOf(contract.key) === 'block')
    .map((contract): ViewRegistryEntry => {
      // `lazy` keeps a rejected load for good: a failed one is built again, so the node's retry
      // loads the chunk anew.
      const make = () =>
        lazy(async () => {
          try {
            const loaded = (await blocks.load(contract.key)) as LoadedBlock;
            if (loaded.messages !== undefined) addMessages(loaded.messages);
            return { default: loaded.Component };
          } catch (error) {
            Loaded = make();
            throw error;
          }
        });
      let Loaded = make();
      return {
        ...contract,
        bundle: 'setup',
        // biome-ignore lint/correctness/noComponentHookFactories: built once per key and loader (cached above), never per render.
        Component: (props) => createElement(Suspense, { fallback: null }, createElement(Loaded, props)),
      };
    });
  const registry = withShellBlocks(createViewRegistry(entries));
  registries.set(blocks, registry);
  return registry;
}

/** Every string the drawn tree's props hold, in any node of any slot. */
export function treeStrings(store: TreeStore): Set<string> {
  const found = new Set<string>();
  const visit = (value: unknown): void => {
    if (typeof value === 'string') {
      found.add(value);
    } else if (Array.isArray(value)) {
      value.forEach(visit);
    } else if (typeof value === 'object' && value !== null) {
      Object.values(value).forEach(visit);
    }
  };
  const walk = (id: string): void => {
    const node = store.node(id);
    if (node === undefined) return;
    visit(node.props);
    for (const ids of Object.values(node.slots)) ids.forEach(walk);
  };
  walk('$root');
  return found;
}

/** The record actions a setup view's drawn props name, loaded through the bundle loader. */
export function useSetupActions(
  store: TreeStore | null,
  blocks: ViewBlockLoader | undefined,
): Readonly<Record<string, RecordAction>> {
  const { addMessages } = useShell();
  const [names, setNames] = useState('');
  const [actions, setActions] = useState<Readonly<Record<string, RecordAction>>>({});
  useEffect(() => {
    if (store === null || blocks === undefined) return;
    const read = (): void =>
      setNames(
        [...treeStrings(store)]
          .filter((key) => blocks.kindOf(key) === 'action')
          .sort()
          .join(' '),
      );
    read();
    return store.subscribeAll(read);
  }, [store, blocks]);
  useEffect(() => {
    if (blocks === undefined || names === '') return;
    let live = true;
    const keys = names.split(' ');
    Promise.all(keys.map((key) => blocks.load(key) as Promise<LoadedAction>)).then(
      (loaded) => {
        if (!live) return;
        for (const action of loaded) {
          if (action.messages !== undefined) addMessages(action.messages);
        }
        setActions(Object.fromEntries(loaded.map((action, index) => [keys[index], action])));
      },
      // A failed load leaves those actions out; the record page shows its other actions.
      () => undefined,
    );
    return () => {
      live = false;
    };
  }, [names, blocks, addMessages]);
  return actions;
}
