// Record search (kn-dev spec p2/32 → §9.10, R15, R16, C13): the query both the palette's record
// group and the results page read, and the grouping of hits by collection. The client holds no
// copy of the server's minimum query length: any non-empty text is sent, and the server's empty
// answer to a short one is the rule. A failure stays an error (the query's `isError`), never an
// empty list.
import type { RouteParams as BlockRouteParams } from '@kn/blocks';
import { type JsonApiResource, type SearchHit, search } from '@kn/sdk';
import { recordKeys, useApi } from '@kn/sdk/react';
import { type UseQueryResult, useQuery } from '@tanstack/react-query';
import { useEffect, useMemo, useState } from 'react';
import { useCollections } from '../shell/collections.ts';

/** The end-user results page (kn-core's `ui-routes` seed); its `q` query parameter is the text. */
export const SEARCH_ROUTE = 'core.app.search';
/** The palette's pause before it searches (spec p2/32 R15), as `SearchBox`'s. */
export const SEARCH_DEBOUNCE_MS = 300;

/** The hits for `text` (trimmed); idle while it is empty. */
export function useRecordSearch(text: string, enabled = true): UseQueryResult<readonly SearchHit[]> {
  const client = useApi();
  const wanted = text.trim();
  return useQuery({
    queryKey: [...recordKeys.all(client.slug), 'search', wanted],
    queryFn: ({ signal }) => search(client, wanted, { signal }),
    enabled: enabled && wanted !== '',
    staleTime: 10_000,
  });
}

/** A report's own page (kn-dev spec p11/02 R34). */
export const REPORT_ROUTE = 'core.app.report';
/** The most reports the palette offers (kn-dev spec p11/07 R22). */
const REPORTS = 5;

/** The reports the caller may open whose title or description has `text`, whatever its case. */
export function useReportSearch(
  text: string,
  enabled = true,
): UseQueryResult<readonly { id: string; label: string }[]> {
  const client = useApi();
  const wanted = text.trim();
  return useQuery({
    queryKey: [...recordKeys.all(client.slug), 'reports', 'search', wanted],
    queryFn: async ({ signal }) => {
      const query = { 'filter[q]': wanted, 'fields[reports]': 'displayName', 'page[size]': String(REPORTS) };
      const { data } = await client.get<{ readonly data: readonly JsonApiResource[] }>('/api/reports', {
        query,
        signal,
      });
      return (data?.data ?? []).map(({ id, attributes }) => ({ id, label: String(attributes.displayName) }));
    },
    enabled: enabled && wanted !== '',
    staleTime: 10_000,
  });
}

/** `value` once it has not changed for `ms`. */
export function useDebounced(value: string, ms: number = SEARCH_DEBOUNCE_MS): string {
  const [settled, setSettled] = useState(value);
  useEffect(() => {
    const timer = setTimeout(() => setSettled(value), ms);
    return () => clearTimeout(timer);
  }, [value, ms]);
  return settled;
}

export interface HitGroup {
  /** The collection's name: the hits' `type`. */
  readonly collection: string;
  /** Its display name, or its name while the list of collections is unknown. */
  readonly label: string;
  readonly hits: readonly SearchHit[];
}

/** Hits grouped by collection: groups in the order of their best hit, hits in rank order. */
export function groupHits(hits: readonly SearchHit[], labels: ReadonlyMap<string, string>): readonly HitGroup[] {
  const groups = new Map<string, SearchHit[]>();
  for (const hit of hits) {
    const group = groups.get(hit.type);
    if (group === undefined) {
      groups.set(hit.type, [hit]);
    } else {
      group.push(hit);
    }
  }
  return [...groups].map(([collection, grouped]) => ({
    collection,
    label: labels.get(collection) ?? collection,
    hits: grouped,
  }));
}

/** The app's collections' display names, by name. */
export function useCollectionLabels(): ReadonlyMap<string, string> {
  const collections = useCollections('app');
  return useMemo(
    () => new Map((collections.data ?? []).map((collection) => [collection.name, collection.displayName])),
    [collections.data],
  );
}

/** A hit's record route and parameters, or null when the caller has no record route for it. */
export function hitRoute(
  hit: SearchHit,
  recordRoute: (collection: string) => { readonly route: string; readonly params: BlockRouteParams } | null,
): { readonly route: string; readonly params: BlockRouteParams } | null {
  const found = recordRoute(hit.type);
  return found === null ? null : { route: found.route, params: { ...found.params, id: hit.id } };
}
