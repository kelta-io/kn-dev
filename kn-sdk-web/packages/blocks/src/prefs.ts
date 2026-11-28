/**
 * The `UserPrefs` port (kn-dev spec ops/ui-portability R20): a user's layout preferences, backed on
 * every host by the user setting `ui.layout.collapsed` (an object from `<view>/<node>` to a
 * boolean, read from the boot `GET /api/me/settings`, written through `/api/me/setting-values`).
 * The state follows the user across browsers and devices; a failed write loses only the
 * preference. The setting's size is bounded by `settings.value-max-bytes`, and this module keeps
 * the newest 500 entries, as `ui.list.mode-choices` does (spec p2/28).
 */
import type { ApiClient } from '@kn/sdk';
import { useApi } from '@kn/sdk/react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { useCallback, useMemo } from 'react';
import { useBlocks } from './context.tsx';
import { updateOwnSetting } from './own-setting.ts';

export const LAYOUT_COLLAPSED = 'ui.layout.collapsed';
/** `ui.layout.collapsed` keeps at most this many nodes: past it the oldest go. */
export const MAX_COLLAPSED = 500;

export type CollapsedPrefs = Readonly<Record<string, boolean>>;

/** A user's layout preferences, keyed `<view>/<node>`. */
export interface UserPrefs {
  /** The user's own collapse state of the node; undefined when they never changed it. */
  collapsed(key: string): boolean | undefined;
  setCollapsed(key: string, collapsed: boolean): void;
}

/** The setting's value, its boolean entries only. */
export function collapsedOf(value: unknown): CollapsedPrefs {
  if (typeof value !== 'object' || value === null || Array.isArray(value)) {
    return {};
  }
  return Object.fromEntries(
    Object.entries(value).filter((entry): entry is [string, boolean] => typeof entry[1] === 'boolean'),
  );
}

/** `prefs` with `key` set and moved last (the newest); past `MAX_COLLAPSED` the oldest go. */
export function withCollapsed(prefs: CollapsedPrefs, key: string, collapsed: boolean): CollapsedPrefs {
  const { [key]: _previous, ...others } = prefs;
  const entries = [...Object.entries(others), [key, collapsed] as const];
  return Object.fromEntries(entries.slice(Math.max(0, entries.length - MAX_COLLAPSED)));
}

/** Stores the user's collapse state of `key`; answers the stored value. */
export function writeCollapsed(client: ApiClient, key: string, collapsed: boolean): Promise<CollapsedPrefs> {
  return updateOwnSetting(client, LAYOUT_COLLAPSED, collapsedOf, (prefs) => withCollapsed(prefs, key, collapsed));
}

/** The user's preferences: the boot settings' value, then this session's writes. */
export function useUserPrefs(): UserPrefs {
  const { settings } = useBlocks();
  const client = useApi();
  const queries = useQueryClient();
  const { slug } = client;
  const initial = collapsedOf(settings[LAYOUT_COLLAPSED]);
  const current = useQuery({
    queryKey: ['kn', slug, 'layout-collapsed'],
    queryFn: () => initial,
    initialData: initial,
    staleTime: Number.POSITIVE_INFINITY,
  });
  const prefs = current.data;
  const setCollapsed = useCallback(
    (key: string, collapsed: boolean) => {
      queries.setQueryData<CollapsedPrefs>(['kn', slug, 'layout-collapsed'], (previous) =>
        withCollapsed(previous ?? {}, key, collapsed),
      );
      writeCollapsed(client, key, collapsed).catch((error: unknown) => {
        console.warn('@kn/blocks: the layout preference was not saved', error);
      });
    },
    [client, queries, slug],
  );
  return useMemo(() => ({ collapsed: (key: string) => prefs[key], setCollapsed }), [prefs, setCollapsed]);
}
