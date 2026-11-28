// A setup block as the runtime's registry takes it: its code here, its contract from `compiled.json`,
// which `scripts/catalog.mjs` generates from the descriptors. Runtime code never reads a descriptor.
import type { ViewComponentProps, ViewRegistryEntry } from '@kn/blocks/view-runtime';
import type { ComponentType } from 'react';
import { SETUP_MESSAGES } from '../i18n.ts';
import compiled from './compiled.json' with { type: 'json' };

type Contract = Omit<ViewRegistryEntry, 'Component' | 'bundle' | 'role' | 'children'>;

/** What the loader hands `ViewPage`: the entry, and the messages it brings. */
export type SetupBlock = ViewRegistryEntry & { readonly messages: typeof SETUP_MESSAGES };

export function defineBlock(key: string, Component: ComponentType<ViewComponentProps>): SetupBlock {
  const contract = (compiled as unknown as readonly Contract[]).find((entry) => entry.key === key);
  if (contract === undefined) {
    throw new Error(`${key} has no compiled contract: run pnpm run catalog`);
  }
  return { ...contract, bundle: 'setup', surface: 'authoring', Component, messages: SETUP_MESSAGES };
}
