// The collection lists the shell's own pages read: the app navigation and home (active,
// non-system, by display name; spec p1/11 → End-user shell) and the resource browser (every
// collection, system ones included, by name; R27). Every row once: the list is read by its
// unique `name` (`fetchAllByKey`), never by `page[number]`, which reads a row twice or skips one
// when another client defines or deletes a collection between two pages. The query key sits
// under the `collections` list keys, so a block that writes a collection refreshes them.
import { fetchAllByKey, filterParam, type JsonApiResource, type QueryPair } from '@kn/sdk';
import { recordKeys, useApi } from '@kn/sdk/react';
import { type UseQueryResult, useQuery } from '@tanstack/react-query';
import { useRealtimeCollection } from '../realtime/provider.tsx';

export interface CollectionSummary {
  readonly id: string;
  readonly name: string;
  /** The immutable wire-id prefix (p10/09 R7), when served by the collection API. */
  readonly idPrefix?: string;
  readonly displayName: string;
  readonly description: string | null;
  readonly active: boolean;
  readonly systemCollection: boolean;
  /** Offered in the app header's New menu (spec p8/27 R10). */
  readonly inNewMenu: boolean;
}

export type CollectionScope = 'app' | 'all';

const FILTERS: Readonly<Record<CollectionScope, readonly QueryPair[]>> = {
  app: [filterParam('systemCollection', 'eq', false), filterParam('active', 'eq', true)],
  all: [],
};

/** Code-unit order, as the server's byte-wise text sort (collation `C`). */
function compareText(a: string, b: string): number {
  return a < b ? -1 : a > b ? 1 : 0;
}

/** `app` lists by display name, then name (unique); `all` keeps the server's order by name. */
function ordered(scope: CollectionScope, rows: CollectionSummary[]): CollectionSummary[] {
  return scope === 'app'
    ? rows.sort((a, b) => compareText(a.displayName, b.displayName) || compareText(a.name, b.name))
    : rows;
}

export function toCollectionSummary(resource: JsonApiResource): CollectionSummary | null {
  const a = resource.attributes;
  if (typeof a.name !== 'string') {
    return null;
  }
  return {
    id: resource.id,
    name: a.name,
    ...(typeof a.idPrefix === 'string' ? { idPrefix: a.idPrefix } : {}),
    displayName: typeof a.displayName === 'string' && a.displayName !== '' ? a.displayName : a.name,
    description: typeof a.description === 'string' ? a.description : null,
    active: a.active !== false,
    systemCollection: a.systemCollection === true,
    inNewMenu: a.inNewMenu === true,
  };
}

export function useCollections(scope: CollectionScope): UseQueryResult<CollectionSummary[]> {
  const client = useApi();
  // A collection defined or deleted elsewhere refreshes the lists (spec p2/02 S2).
  useRealtimeCollection('collections');
  return useQuery({
    queryKey: [...recordKeys.collection(client.slug, 'collections'), 'list', 'all-pages', scope],
    queryFn: async ({ signal }) =>
      ordered(
        scope,
        (await fetchAllByKey(client, '/api/collections', 'name', FILTERS[scope], { signal }))
          .map(toCollectionSummary)
          .filter((summary): summary is CollectionSummary => summary !== null),
      ),
    staleTime: 30_000,
  });
}
