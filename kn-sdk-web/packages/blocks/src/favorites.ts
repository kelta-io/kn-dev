/** The caller's personal menu (spec p2/22 → Favorites): one `ui-menus` row at `/api/me/ui-menus`. */
import { type ApiClient, isApiError, type JsonApiResource, type UiMenuItems } from '@kn/sdk';
import { useApi } from '@kn/sdk/react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { useCallback } from 'react';

const PATH = '/api/me/ui-menus';

/** A favorite stores route and params only, never a record's title. */
export interface FavoriteLink {
  readonly route: string;
  readonly params?: Readonly<Record<string, string>> | undefined;
}

export interface FavoritesRow {
  readonly id: string;
  readonly etag: string | null;
  readonly items: UiMenuItems;
}

/** The labels a first favorite creates its row with. */
export interface FavoritesNames {
  readonly name: string;
  readonly displayName: string;
}

const NAMES: FavoritesNames = { name: 'favorites', displayName: 'Favorites' };

export const favoritesKey = (slug: string): readonly unknown[] => ['kn-favorites', slug];

/**
 * The caller's row, or null before the first favorite: the list alone, so a page shows its
 * favorites in one read. The list carries no `ETag`; a write reads the row for it (`write`).
 */
export async function readFavorites(client: ApiClient, signal?: AbortSignal): Promise<FavoritesRow | null> {
  const options = signal === undefined ? {} : { signal };
  const list = await client.get<{ readonly data: readonly JsonApiResource[] }>(PATH, options);
  const first = list.data.data[0];
  if (first === undefined) {
    return null;
  }
  return { id: first.id, etag: null, items: (first.attributes?.items ?? []) as UiMenuItems };
}

/** The row with its `ETag`, which a `PATCH` sends as `If-Match`. */
async function readRow(client: ApiClient, id: string): Promise<FavoritesRow> {
  const one = await client.get<{ readonly data: JsonApiResource }>(`${PATH}/${id}`);
  return { id, etag: one.etag, items: (one.data.data.attributes?.items ?? []) as UiMenuItems };
}

function sameParams(left: FavoriteLink['params'], right: FavoriteLink['params']): boolean {
  const a = Object.entries(left ?? {}).sort(([x], [y]) => x.localeCompare(y));
  const b = Object.entries(right ?? {}).sort(([x], [y]) => x.localeCompare(y));
  return JSON.stringify(a) === JSON.stringify(b);
}

/** True when `items` holds a link to exactly this route and these params. */
export function hasFavorite(items: UiMenuItems, link: FavoriteLink): boolean {
  return items.some((item) => item.route === link.route && sameParams(item.params, link.params));
}

function freeKey(items: UiMenuItems): string {
  const keys = new Set(items.map((item) => item.key));
  let next = items.length + 1;
  while (keys.has(`favorite-${next}`)) {
    next += 1;
  }
  return `favorite-${next}`;
}

/** `items` with the link added at the end, or removed when it is there. */
export function toggled(items: UiMenuItems, link: FavoriteLink): UiMenuItems {
  if (hasFavorite(items, link)) {
    return items.filter((item) => !(item.route === link.route && sameParams(item.params, link.params)));
  }
  const params = link.params !== undefined && Object.keys(link.params).length > 0 ? { params: link.params } : {};
  return [...items, { key: freeKey(items), route: link.route, ...params }];
}

async function write(client: ApiClient, row: FavoritesRow | null, link: FavoriteLink): Promise<void> {
  if (row === null) {
    const attributes = { ...NAMES, items: toggled([], link) };
    await client.post(PATH, { data: { type: 'ui-menus', attributes } });
    return;
  }
  const current = row.etag === null ? await readRow(client, row.id) : row;
  const body = { data: { type: 'ui-menus', id: current.id, attributes: { items: toggled(current.items, link) } } };
  await client.patch(`${PATH}/${current.id}`, body, current.etag === null ? {} : { ifMatch: current.etag });
}

/** Applies the toggle; on a `409` (another tab won) reads the row and applies it once more. */
export async function toggleFavorite(client: ApiClient, row: FavoritesRow | null, link: FavoriteLink): Promise<void> {
  try {
    await write(client, row, link);
  } catch (error) {
    if (!isApiError(error) || error.status !== 409) {
      throw error;
    }
    await write(client, await readFavorites(client), link);
  }
}

export interface FavoritesState {
  readonly row: FavoritesRow | null;
  readonly ready: boolean;
  readonly pending: boolean;
  toggle(link: FavoriteLink): Promise<void>;
}

/** The caller's favorites; every reader shares one query, so a toggle shows everywhere. */
export function useFavorites(enabled = true): FavoritesState {
  const client = useApi();
  const queries = useQueryClient();
  const key = favoritesKey(client.slug);
  const row = useQuery({
    queryKey: key,
    queryFn: ({ signal }) => readFavorites(client, signal),
    enabled,
    retry: false,
  });
  const current = row.data ?? null;
  const change = useMutation({
    mutationFn: (link: FavoriteLink) => toggleFavorite(client, current, link),
    onSettled: () => queries.invalidateQueries({ queryKey: key }),
  });
  const { mutateAsync } = change;
  const toggle = useCallback(
    async (link: FavoriteLink) => {
      await mutateAsync(link);
    },
    [mutateAsync],
  );
  return { row: current, ready: row.isSuccess, pending: change.isPending, toggle };
}
