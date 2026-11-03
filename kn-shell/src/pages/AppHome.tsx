// The end-user home (`shell.app-home`; spec p1/11 → End-user shell, R28): "Quick Actions" (a
// "New <collection>" link per listed collection the user may create in) and "Recent Items" (the
// last records this browser opened). A recent entry's title is read through the API; an entry
// that answers 404 or 403 is dropped.
import { displayValue, RouteLink } from '@kn/blocks';
import { type ApiClient, type JsonApiResource, recordPath } from '@kn/sdk';
import { collectionSchemaQuery, recordKeys, useApi } from '@kn/sdk/react';
import { EmptyState, Icon, Page, PageHeader, Section, Skeleton, useT } from '@kn/ui';
import { type QueryClient, useQueries, useQueryClient } from '@tanstack/react-query';
import { type ReactNode, useEffect, useState } from 'react';
import { dropRecentRecord, isGoneRecord, listRecentRecords, type RecentRecord } from '../home/recent.ts';
import { useShellNavigation } from '../router/navigation.ts';
import { useCollections } from '../shell/collections.ts';
import { useShell } from '../shell/context.tsx';

const NEW_RECORD_ROUTE = 'core.app.record-new';
const RECORD_ROUTE = 'core.app.record';

/** The record and its collection's schema, for the entry's display value. */
async function recentTitle(client: ApiClient, queries: QueryClient, entry: RecentRecord, signal: AbortSignal) {
  const [record, schema] = await Promise.all([
    client.get<{ data: JsonApiResource }>(recordPath(entry.collection, entry.id), { signal }),
    queries.fetchQuery(collectionSchemaQuery(client, entry.collection)),
  ]);
  return displayValue(record.data.data, schema);
}

function QuickActions(): ReactNode {
  const t = useT();
  const { permissions } = useShell();
  const navigation = useShellNavigation();
  const collections = useCollections('app');
  if (!navigation.has(NEW_RECORD_ROUTE)) {
    return null;
  }
  const creatable = (collections.data ?? []).filter((c) => permissions.objectPermissions[c.name]?.canCreate !== false);
  return (
    <Section title={t('shell.home.quickActions')}>
      {collections.isPending ? (
        <div aria-busy="true">
          <Skeleton className="h-9 w-full" />
        </div>
      ) : creatable.length === 0 ? (
        <p className="text-muted-fg text-sm">{t('shell.home.noCollections')}</p>
      ) : (
        <ul className="flex flex-wrap gap-2">
          {creatable.map((collection) => (
            <li key={collection.id}>
              <RouteLink
                route={NEW_RECORD_ROUTE}
                params={{ collection: collection.name }}
                className="flex items-center gap-2 rounded-md border border-border bg-surface px-3 py-2 text-sm hover:bg-accent"
              >
                <Icon name="plus" />
                {t('shell.home.newRecord', { collection: collection.displayName })}
              </RouteLink>
            </li>
          ))}
        </ul>
      )}
    </Section>
  );
}

function RecentItems(): ReactNode {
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
    <Section title={t('shell.home.recent')}>
      {entries.length === 0 ? (
        <EmptyState title={t('shell.home.noRecent')} icon="clock" testId="recent-empty" />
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
  );
}

export function AppHome(): ReactNode {
  const t = useT();
  const { workspace } = useShell();
  return (
    <Page testId="app-home-page">
      <PageHeader title={t('shell.home.title')} description={workspace.name} />
      <QuickActions />
      <RecentItems />
    </Page>
  );
}
