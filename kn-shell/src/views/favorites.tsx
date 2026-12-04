// `kn.favorites` (kn-dev spec p2/22 → Favorites): the caller's favorites, as a shell view block an
// admin places in any app view (a tenant's home view, say; spec p1/11 → Home). The links come from
// the caller's personal `ui-menus` row, in stored order. A favorite stores no title, so the block
// reads them: one read per collection (`filter[id][in]`). A record that read does not return is
// hidden; the favorite stays, because access can come back.
import { displayValue, RouteLink, useFavorites } from '@kn/blocks';
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import type { ApiClient, JsonApiResource } from '@kn/sdk';
import { collectionSchemaQuery, recordKeys, useApi } from '@kn/sdk/react';
import { EmptyState, Icon, Section, useT } from '@kn/ui';
import { type QueryClient, useQueries, useQueryClient } from '@tanstack/react-query';
import type { ReactNode } from 'react';
import { useShellNavigation } from '../router/navigation.ts';
import { useCollections } from '../shell/collections.ts';
import { useShell } from '../shell/context.tsx';

/** One read per collection: the records it returns, by id. A record it does not return is hidden. */
async function favoriteTitles(client: ApiClient, queries: QueryClient, collection: string, ids: readonly string[]) {
  const [records, schema] = await Promise.all([
    client.get<{ data: JsonApiResource[] }>(`/api/${collection}`, { query: { 'filter[id][in]': ids.join(',') } }),
    queries.fetchQuery(collectionSchemaQuery(client, collection)),
  ]);
  return new Map(records.data.data.map((record) => [record.id, displayValue(record, schema)]));
}

export function FavoritesBlock({ testId }: Pick<ViewComponentProps, 'testId'>): ReactNode {
  const t = useT();
  const client = useApi();
  const queries = useQueryClient();
  const navigation = useShellNavigation();
  const { routes } = useShell();
  const collections = useCollections('app');
  const { row } = useFavorites();
  const links = (row?.items ?? []).filter((item) => item.route !== undefined && navigation.has(item.route));
  const wanted = new Map<string, string[]>();
  for (const { params } of links) {
    if (params?.collection !== undefined && params.id !== undefined) {
      wanted.set(params.collection, [...(wanted.get(params.collection) ?? []), params.id]);
    }
  }
  const reads = [...wanted];
  const titles = useQueries({
    queries: reads.map(([collection, ids]) => ({
      queryKey: [...recordKeys.collection(client.slug, collection), 'favorite-titles', ids],
      queryFn: () => favoriteTitles(client, queries, collection, ids),
      retry: false,
    })),
  });
  const labelOf = (item: (typeof links)[number]): string | null => {
    const { collection, id } = item.params ?? {};
    if (collection !== undefined && id !== undefined) {
      const at = reads.findIndex(([name]) => name === collection);
      return titles[at]?.data?.get(id) ?? null;
    }
    const named = collections.data?.find((candidate) => candidate.name === collection)?.displayName;
    return item.label ?? named ?? routes.get(item.route ?? '')?.title ?? item.key;
  };
  const shown = links.flatMap((item) => {
    const label = labelOf(item);
    return label === null ? [] : [{ item, label }];
  });
  return (
    <div data-testid={testId}>
      <Section title={t('shell.favorites.title')} testId="favorites-block">
        {shown.length === 0 ? (
          <EmptyState title={t('shell.favorites.empty')} icon="star" testId="favorites-empty" />
        ) : (
          <ul className="flex flex-col gap-1">
            {shown.map(({ item, label }) => (
              <li key={item.key}>
                <RouteLink
                  route={item.route ?? ''}
                  {...(item.params === undefined ? {} : { params: item.params })}
                  className="flex items-center gap-2 rounded-md px-2 py-1.5 hover:bg-accent"
                >
                  <Icon name="star" className="text-muted-fg" />
                  {label}
                </RouteLink>
              </li>
            ))}
          </ul>
        )}
      </Section>
    </div>
  );
}
