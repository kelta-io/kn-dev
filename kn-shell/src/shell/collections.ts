// The collection lists the shell's own pages read: the app navigation and home (active,
// non-system, by display name; spec p1/11 → End-user shell) and the resource browser (every
// collection, system ones included; R27). All pages, under the client's link rule. The query
// key sits under the `collections` list keys, so a block that writes a collection refreshes them.
import {
  fetchAllPages,
  filterParam,
  type JsonApiResource,
  type QueryPair,
  recordKeys,
  sortParam,
  useApi,
} from '@kn/sdk';
import { type UseQueryResult, useQuery } from '@tanstack/react-query';

export interface CollectionSummary {
  readonly id: string;
  readonly name: string;
  readonly displayName: string;
  readonly description: string | null;
  readonly active: boolean;
  readonly systemCollection: boolean;
}

export type CollectionScope = 'app' | 'all';

const QUERIES: Readonly<Record<CollectionScope, readonly QueryPair[]>> = {
  app: [filterParam('systemCollection', 'eq', false), filterParam('active', 'eq', true), sortParam('displayName')],
  all: [sortParam('name')],
};

export function toCollectionSummary(resource: JsonApiResource): CollectionSummary | null {
  const a = resource.attributes;
  if (typeof a.name !== 'string') {
    return null;
  }
  return {
    id: resource.id,
    name: a.name,
    displayName: typeof a.displayName === 'string' && a.displayName !== '' ? a.displayName : a.name,
    description: typeof a.description === 'string' ? a.description : null,
    active: a.active !== false,
    systemCollection: a.systemCollection === true,
  };
}

export function useCollections(scope: CollectionScope): UseQueryResult<CollectionSummary[]> {
  const client = useApi();
  const query = QUERIES[scope];
  return useQuery({
    queryKey: [...recordKeys.collection(client.slug, 'collections'), 'list', 'all-pages', scope],
    queryFn: async ({ signal }) =>
      (await fetchAllPages<JsonApiResource>(client, '/api/collections', query, { signal }))
        .map(toCollectionSummary)
        .filter((summary): summary is CollectionSummary => summary !== null),
    staleTime: 30_000,
  });
}
