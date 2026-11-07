// The search results page (`shell.search-results`; kn-dev spec p2/32 → §9.10, R16, C13): the
// route's `q` query parameter is the text. It searches on load and after each pause in typing
// (`SearchBox`), keeps the text in the URL, groups hits by collection, and opens a hit through its
// collection's record route by name. A failed search shows an error, never "no results".
import { RouteLink, SearchBox } from '@kn/blocks';
import { isApiError } from '@kn/sdk';
import { EmptyState, ErrorMessage, Page, PageHeader, Section, Skeleton, useT } from '@kn/ui';
import type { ReactNode } from 'react';
import { useCurrentPage, useShellNavigation } from '../router/navigation.ts';
import { groupHits, hitRoute, useCollectionLabels, useRecordSearch } from './search.ts';

export function SearchResults(): ReactNode {
  const t = useT();
  const navigation = useShellNavigation();
  const page = useCurrentPage();
  const text = (navigation.query?.('q') ?? '').trim();
  const hits = useRecordSearch(text);
  const labels = useCollectionLabels();

  const onSearch = (next: string) => {
    if (page !== null) {
      navigation.navigate(page.route, page.params, { replace: true, query: next === '' ? {} : { q: next } });
    }
  };

  let body: ReactNode = null;
  if (text === '') {
    body = <p className="text-muted-fg text-sm">{t('shell.search.prompt')}</p>;
  } else if (hits.isPending) {
    body = (
      <div aria-busy="true" className="flex flex-col gap-2">
        <Skeleton className="h-6 w-full" />
        <Skeleton className="h-6 w-full" />
      </div>
    );
  } else if (hits.isError) {
    body = (
      <ErrorMessage
        title={t('shell.search.failed')}
        detail={isApiError(hits.error) ? hits.error.detail : null}
        requestId={isApiError(hits.error) ? hits.error.requestId : null}
        onRetry={() => void hits.refetch()}
        retryLabel={t('ui.error.retry')}
      />
    );
  } else if (hits.data.length === 0) {
    body = <EmptyState title={t('shell.search.none')} icon="search" testId="search-empty" />;
  } else {
    body = (
      <div data-testid="search-results" className="flex flex-col gap-6">
        {groupHits(hits.data, labels).map((group) => (
          <Section key={group.collection} title={group.label} testId={`search-group-${group.collection}`}>
            <ul className="flex flex-col gap-1">
              {group.hits.map((hit) => {
                const target = hitRoute(hit, (collection) => navigation.recordRoute?.(collection, hit.id) ?? null);
                return (
                  <li key={hit.id}>
                    {target === null ? (
                      <span className="text-sm">{hit.meta.label}</span>
                    ) : (
                      <RouteLink
                        route={target.route}
                        params={target.params}
                        testId={`search-hit-${hit.type}-${hit.id}`}
                        className="text-primary text-sm hover:underline"
                      >
                        {hit.meta.label}
                      </RouteLink>
                    )}
                  </li>
                );
              })}
            </ul>
          </Section>
        ))}
      </div>
    );
  }

  return (
    <Page testId="search-results-page">
      <PageHeader title={t('shell.search.title')} />
      <SearchBox label={t('shell.search.input')} initialValue={text} onSearch={onSearch} testId="search-input" />
      {body}
    </Page>
  );
}
