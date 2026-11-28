/**
 * Where a user left a tree (kn-dev spec p2/42 R25, C9): the user's own `ui.tree.state` setting,
 * through `/api/me/setting-values` (spec p2/23), never browser storage. One member per tree key:
 * the expanded node keys, the selected node key and the scroll offset.
 */
import { type ApiClient, isApiError, type JsonApiResource } from '@kn/sdk';
import type { ClientSettings } from '../context.tsx';

export const TREE_STATE = 'ui.tree.state';
/** The setting's `maxProperties`: past it the oldest trees go. */
const MAX_TREES = 200;
/** Each tree's `expanded` `maxItems`. */
export const MAX_EXPANDED = 500;

export interface TreePreference {
  readonly expanded: readonly string[];
  readonly selected: string | null;
  readonly scroll: number;
}

export type TreePreferences = Readonly<Record<string, TreePreference>>;

const PATH = '/api/me/setting-values';

function preferenceOf(value: unknown): TreePreference | null {
  if (typeof value !== 'object' || value === null || Array.isArray(value)) {
    return null;
  }
  const record = value as Record<string, unknown>;
  const expanded = Array.isArray(record.expanded)
    ? record.expanded.filter((key): key is string => typeof key === 'string')
    : [];
  const selected = typeof record.selected === 'string' ? record.selected : null;
  const scroll =
    typeof record.scroll === 'number' && Number.isSafeInteger(record.scroll) && record.scroll >= 0 ? record.scroll : 0;
  return { expanded, selected, scroll };
}

export function preferencesOf(value: unknown): TreePreferences {
  if (typeof value !== 'object' || value === null || Array.isArray(value)) {
    return {};
  }
  return Object.fromEntries(
    Object.entries(value).flatMap(([key, each]) => {
      const preference = preferenceOf(each);
      return preference === null ? [] : [[key, preference]];
    }),
  );
}

/** The boot settings' value for `key` (`GET /api/me/settings`). */
export function initialPreference(settings: ClientSettings, key: string): TreePreference | null {
  return preferencesOf(settings[TREE_STATE])[key] ?? null;
}

function withPreference(all: TreePreferences, key: string, preference: TreePreference): TreePreferences {
  const { [key]: _previous, ...others } = all;
  const bounded: TreePreference = { ...preference, expanded: preference.expanded.slice(-MAX_EXPANDED) };
  const entries = [...Object.entries(others), [key, bounded] as const];
  return Object.fromEntries(entries.slice(Math.max(0, entries.length - MAX_TREES)));
}

async function readRow(client: ApiClient): Promise<{ readonly id: string; readonly value: TreePreferences } | null> {
  const list = await client.get<{ readonly data: readonly JsonApiResource[] }>(PATH, {
    query: [['filter[key]', TREE_STATE]],
  });
  const row = list.data.data.find((item) => item.attributes?.key === TREE_STATE);
  return row === undefined ? null : { id: row.id, value: preferencesOf(row.attributes?.value) };
}

async function patch(client: ApiClient, id: string, value: TreePreferences): Promise<void> {
  await client.patch(`${PATH}/${encodeURIComponent(id)}`, {
    data: { type: 'setting-values', id, attributes: { value } },
  });
}

/** Stores `preference` as the user's state of tree `key`; the other trees' state is kept. */
export async function writeTreePreference(client: ApiClient, key: string, preference: TreePreference): Promise<void> {
  const row = await readRow(client);
  if (row !== null) {
    await patch(client, row.id, withPreference(row.value, key, preference));
    return;
  }
  try {
    await client.post(PATH, {
      data: { type: 'setting-values', attributes: { key: TREE_STATE, value: withPreference({}, key, preference) } },
    });
  } catch (error) {
    // Another tab stored the first value meanwhile: merge into it.
    if (!isApiError(error) || error.status !== 409) {
      throw error;
    }
    const stored = await readRow(client);
    if (stored === null) {
      throw error;
    }
    await patch(client, stored.id, withPreference(stored.value, key, preference));
  }
}
