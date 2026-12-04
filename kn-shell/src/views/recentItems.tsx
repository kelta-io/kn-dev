// `kn.recent-items` (kn-dev spec p1/11 → Home): the last records this browser opened in the
// workspace (`localStorage` `kelta:recent-records:<slug>`, `src/home/recent.ts`), as a shell view
// block an admin places in any app view. An entry stores `{collection, id}` only: its title is read
// through the API, and an entry that answers `404` or `403` is dropped.
import { displayValue, RouteLink } from '@kn/blocks';
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { type ApiClient, type JsonApiResource, recordPath } from '@kn/sdk';
import { collectionSchemaQuery, recordKeys, useApi } from '@kn/sdk/react';
import { EmptyState, Icon, Section, Skeleton, useT } from '@kn/ui';
import { type QueryClient, useQueries, useQueryClient } from '@tanstack/react-query';
import { type ReactNode, useEffect, useState } from 'react';
import { dropRecentRecord, isGoneRecord, listRecentRecords, type RecentRecord } from '../home/recent.ts';
import { useShellNavigation } from '../router/navigation.ts';
import { useShell } from '../shell/context.tsx';

const RECORD_ROUTE = 'core.app.record';

/** The record and its collection's schema, for the entry's display value. */
async function recentTitle(client: ApiClient, queries: QueryClient, entry: RecentRecord, signal: AbortSignal) {
  const [record, schema] = await Promise.all([
    client.get<{ data: JsonApiResource }>(recordPath(entry.collection, entry.id), { signal }),
    queries.fetchQuery(collectionSchemaQuery(client, entry.collection)),
  ]);
  return displayValue(record.data.data, schema);
}

export function RecentItemsBlock({ testId }: Pick<ViewComponentProps, 'testId'>): ReactNode {
  const t = useT();
  const client = useApi();
  const queries = useQueryClient();
  const { localStorage, workspace } = useShell();
  const navigation = useShellNavigation();
  const [entries, setEntries] = useState(() => listRecentRecords(localStorage, workspace.slug));
  const titles = useQueries({
    queries: entries.map((entry) => ({
      queryKey: [...recordKeys.one(client.slug, entry.collection, entry.id), 'recent-title'],
      queryFn: ({ signal }: { signal: AbortSignal }) => recentTitle(client, queries, entry, signal),
      retry: false,
    })),
  });
  const gone = entries.filter((_, index) => isGoneRecord(titles[index]?.error));
  useEffect(() => {
    if (gone.length > 0) {
      for (const entry of gone) {
        dropRecentRecord(localStorage, workspace.slug, entry);
      }
      setEntries(listRecentRecords(localStorage, workspace.slug));
    }
  }, [gone, localStorage, workspace.slug]);

  return (
    <div data-testid={testId}>
      <Section title={t('shell.recent.title')} testId="recent-items-block">
        {entries.length === 0 ? (
          <EmptyState title={t('shell.recent.empty')} icon="clock" testId="recent-empty" />
        ) : (
          <ul className="flex flex-col gap-1">
            {entries.map((entry, index) => {
              const title = titles[index];
              if (title === undefined || title.isError) {
                return null;
              }
              const target = navigation.recordRoute?.(entry.collection, entry.id) ?? {
                route: RECORD_ROUTE,
                params: { collection: entry.collection },
              };
              return (
                <li key={`${entry.collection}:${entry.id}`}>
                  {title.data === undefined ? (
                    <div aria-busy="true">
                      <Skeleton className="h-6 w-64" />
                    </div>
                  ) : (
                    <RouteLink
                      route={target.route}
                      params={{ ...target.params, id: entry.id }}
                      className="flex items-center gap-2 rounded-md px-2 py-1.5 hover:bg-accent"
                    >
                      <Icon name="file" className="text-muted-fg" />
                      {title.data}
                    </RouteLink>
                  )}
                </li>
              );
            })}
          </ul>
        )}
      </Section>
    </div>
  );
}
