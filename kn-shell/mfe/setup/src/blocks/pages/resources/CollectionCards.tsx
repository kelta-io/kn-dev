// `kn.collection-cards` (spec p2/41, was the resource browser; spec p1/11 → Resource browser, R27): a
// card per collection the caller may read, system ones included, with a client-side search over
// name and display name (the list is small and the block needs both names) and a result count. A
// card opens the route `recordsRoute` names, with the collection's name as its `collection`.
import { RouteLink } from '@kn/blocks';
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { isApiError } from '@kn/sdk';
import { type CollectionSummary, useCollections, usePermissions } from '@kn/shell-api';
import { Badge, Button, EmptyState, ErrorMessage, Icon, Input, Skeleton, Surface, useT } from '@kn/ui';
import { type ReactNode, useState } from 'react';
import { text } from '../props.ts';

export function matchesSearch(collection: CollectionSummary, search: string): boolean {
  const needle = search.trim().toLowerCase();
  return (
    needle === '' ||
    collection.name.toLowerCase().includes(needle) ||
    collection.displayName.toLowerCase().includes(needle)
  );
}

export function CollectionCards({ props }: ViewComponentProps): ReactNode {
  const recordsRoute = text(props.recordsRoute) ?? '';
  const t = useT();
  const permissions = usePermissions();
  const collections = useCollections('all');
  const [search, setSearch] = useState('');
  const readable = (collections.data ?? []).filter((c) => permissions.objectPermissions[c.name]?.canRead !== false);
  const shown = readable.filter((collection) => matchesSearch(collection, search));

  let body: ReactNode;
  if (collections.isPending) {
    body = (
      <div aria-busy="true" className="grid gap-4 sm:grid-cols-2 lg:grid-cols-3">
        <Skeleton className="h-24 w-full" />
        <Skeleton className="h-24 w-full" />
        <Skeleton className="h-24 w-full" />
      </div>
    );
  } else if (collections.isError) {
    body = (
      <ErrorMessage
        detail={isApiError(collections.error) ? collections.error.detail : null}
        requestId={isApiError(collections.error) ? collections.error.requestId : null}
        onRetry={() => void collections.refetch()}
        retryLabel={t('ui.error.retry')}
      />
    );
  } else if (readable.length === 0) {
    body = <EmptyState title={t('core.resources.empty')} icon="database" />;
  } else {
    body = (
      <>
        <p data-testid="results-count" className="text-muted-fg text-sm" aria-live="polite">
          {t('core.resources.count', { count: shown.length })}
        </p>
        <ul data-testid="collections-grid" className="grid gap-4 sm:grid-cols-2 lg:grid-cols-3">
          {shown.map((collection, index) => (
            <li key={collection.id}>
              <RouteLink
                route={recordsRoute}
                params={{ collection: collection.name }}
                testId={`collection-card-${index}`}
                className="block h-full rounded-lg focus-visible:outline-2 focus-visible:outline-ring"
              >
                <Surface className="flex h-full flex-col gap-2 hover:bg-accent">
                  <span className="flex items-center gap-2 font-medium text-fg">
                    <Icon name="database" className="text-muted-fg" />
                    {collection.displayName}
                  </span>
                  <span className="font-mono text-muted-fg text-xs">{collection.name}</span>
                  {collection.description === null ? null : (
                    <span className="text-muted-fg text-sm">{collection.description}</span>
                  )}
                  <span className="mt-auto flex gap-2">
                    {collection.systemCollection ? <Badge>{t('core.resources.system')}</Badge> : null}
                    {collection.active ? null : <Badge tone="danger">{t('core.resources.inactive')}</Badge>}
                  </span>
                </Surface>
              </RouteLink>
            </li>
          ))}
        </ul>
      </>
    );
  }

  return (
    <div data-testid="resource-browser-page" className="flex flex-col gap-4">
      <div className="flex max-w-md items-center gap-2">
        <Input
          type="search"
          testId="collection-search"
          aria-label={t('core.resources.search')}
          placeholder={t('core.resources.search')}
          value={search}
          onChange={(event) => setSearch(event.target.value)}
        />
        {search === '' ? null : (
          <Button variant="ghost" size="sm" testId="clear-search" onClick={() => setSearch('')}>
            {t('core.resources.clear')}
          </Button>
        )}
      </div>
      {body}
    </div>
  );
}
