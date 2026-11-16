// `kn.search-settings` (spec p2/41, was the page `core.search-settings`; kn-dev spec p2/32 → §9.7, §9.8, §9.10, R12, R17, C16):
// the index status of every user collection (`GET /api/admin/search-indexes`: the last finished
// coverage check's counts, missing, stale, orphan and failed records included, and when it ran),
// the total indexed, and a reindex of all collections or of one (`POST
// /api/admin/search-reindexes`). A started job is polled (`GET …/search-reindexes/{id}`) until it
// is done or failed; then the counts are read again. Needs `CUSTOMIZE_APPLICATION` (the route's
// permission and the API's).

import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import {
  fetchSearchIndexes,
  fetchSearchReindex,
  isApiError,
  isReindexFinished,
  type SearchIndex,
  type SearchReindex,
  startSearchReindex,
} from '@kn/sdk';
import { recordKeys, useApi } from '@kn/sdk/react';
import { useCollections } from '@kn/shell-api';
import {
  Badge,
  Button,
  EmptyState,
  ErrorMessage,
  PageHeader,
  Section,
  Skeleton,
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeaderCell,
  TableRow,
  toast,
  useT,
} from '@kn/ui';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { type ReactNode, useEffect, useMemo, useState } from 'react';

/** How often a running job is read again. */
export const REINDEX_POLL_MS = 1_000;
/** The key of the all-collections job in the page's started jobs. */
const ALL = '';

const indexesKey = (slug: string) => [...recordKeys.all(slug), 'search-indexes'] as const;
const jobKey = (slug: string, id: string) => [...recordKeys.all(slug), 'search-reindexes', id] as const;

const STATE_TONE = { PENDING: 'neutral', RUNNING: 'primary', DONE: 'success', FAILED: 'danger' } as const;
const STATE_MESSAGE = {
  PENDING: 'core.search.statePending',
  RUNNING: 'core.search.stateRunning',
  DONE: 'core.search.stateDone',
  FAILED: 'core.search.stateFailed',
} as const;

/** One job's state, read until it finishes; then the index counts are read again. */
function JobState({ id, testId }: { readonly id: string; readonly testId: string }): ReactNode {
  const t = useT();
  const client = useApi();
  const queries = useQueryClient();
  const job = useQuery({
    queryKey: jobKey(client.slug, id),
    queryFn: ({ signal }) => fetchSearchReindex(client, id, { signal }),
    refetchInterval: (query) =>
      query.state.data !== undefined && isReindexFinished(query.state.data) ? false : REINDEX_POLL_MS,
  });
  const finished = job.data !== undefined && isReindexFinished(job.data);
  useEffect(() => {
    if (finished) {
      void queries.invalidateQueries({ queryKey: indexesKey(client.slug) });
    }
  }, [finished, queries, client.slug]);
  if (job.data === undefined) {
    return job.isError ? <Badge tone="danger">{t('core.search.jobUnknown')}</Badge> : null;
  }
  const state = job.data.attributes.state;
  return (
    <Badge tone={STATE_TONE[state]} testId={testId}>
      {t(STATE_MESSAGE[state])}
    </Badge>
  );
}

const when = (value: string | null, never: string): string =>
  value === null ? never : new Date(value).toLocaleString();

export function SearchSettings(_props: ViewComponentProps): ReactNode {
  const t = useT();
  const client = useApi();
  const queries = useQueryClient();
  const collections = useCollections('all');
  const [started, setStarted] = useState<Readonly<Record<string, string>>>({});

  const indexes = useQuery({
    queryKey: indexesKey(client.slug),
    queryFn: ({ signal }) => fetchSearchIndexes(client, { signal }),
  });
  const labels = useMemo(
    () => new Map((collections.data ?? []).map((collection) => [collection.name, collection.displayName])),
    [collections.data],
  );

  const reindex = useMutation({
    mutationFn: (collection: string | null) => startSearchReindex(client, collection),
    onSuccess: (job: SearchReindex, collection) => {
      queries.setQueryData(jobKey(client.slug, job.id), job);
      setStarted((current) => ({ ...current, [collection ?? ALL]: job.id }));
      toast(t('core.search.started'), 'success');
    },
    onError: (error) => {
      toast(isApiError(error) && error.detail !== null ? error.detail : t('core.search.startFailed'), 'danger');
    },
  });

  const jobOf = (index: SearchIndex): string | undefined =>
    started[index.attributes.collection] ?? index.relationships.reindex.data?.id ?? undefined;

  let body: ReactNode;
  if (indexes.isPending) {
    body = (
      <div aria-busy="true" className="flex flex-col gap-2">
        <Skeleton className="h-8 w-full" />
        <Skeleton className="h-8 w-full" />
      </div>
    );
  } else if (indexes.isError) {
    body = (
      <ErrorMessage
        detail={isApiError(indexes.error) ? indexes.error.detail : null}
        requestId={isApiError(indexes.error) ? indexes.error.requestId : null}
        onRetry={() => void indexes.refetch()}
        retryLabel={t('ui.error.retry')}
      />
    );
  } else if (indexes.data.indexes.length === 0) {
    body = <EmptyState title={t('core.search.empty')} icon="search" testId="search-indexes-empty" />;
  } else {
    body = (
      <Table testId="search-indexes-table" aria-label={t('core.search.table')}>
        <TableHead>
          <TableRow>
            <TableHeaderCell>{t('core.search.collection')}</TableHeaderCell>
            <TableHeaderCell>{t('core.search.indexable')}</TableHeaderCell>
            <TableHeaderCell>{t('core.search.indexed')}</TableHeaderCell>
            <TableHeaderCell>{t('core.search.missing')}</TableHeaderCell>
            <TableHeaderCell>{t('core.search.stale')}</TableHeaderCell>
            <TableHeaderCell>{t('core.search.orphan')}</TableHeaderCell>
            <TableHeaderCell>{t('core.search.failed')}</TableHeaderCell>
            <TableHeaderCell>{t('core.search.checkedAt')}</TableHeaderCell>
            <TableHeaderCell>{t('core.search.job')}</TableHeaderCell>
            <TableHeaderCell>
              <span className="sr-only">{t('core.search.actions')}</span>
            </TableHeaderCell>
          </TableRow>
        </TableHead>
        <TableBody>
          {indexes.data.indexes.map((index) => {
            const { attributes } = index;
            const label = labels.get(attributes.collection) ?? attributes.collection;
            const job = jobOf(index);
            return (
              <TableRow key={index.id} testId={`search-index-row-${attributes.collection}`}>
                <TableCell>
                  <span className="font-medium">{label}</span>{' '}
                  <span className="font-mono text-muted-fg text-xs">{attributes.collection}</span>
                </TableCell>
                <TableCell>{attributes.indexableRecords}</TableCell>
                <TableCell>{attributes.indexedRecords}</TableCell>
                <TableCell>{attributes.missingRecords}</TableCell>
                <TableCell>{attributes.staleRecords}</TableCell>
                <TableCell>{attributes.orphanRecords}</TableCell>
                <TableCell>{attributes.failedRecords}</TableCell>
                <TableCell>{when(attributes.checkedAt, t('core.search.never'))}</TableCell>
                <TableCell>
                  {job === undefined ? null : (
                    <JobState id={job} testId={`search-job-state-${attributes.collection}`} />
                  )}
                </TableCell>
                <TableCell>
                  <Button
                    variant="secondary"
                    size="sm"
                    testId={`search-reindex-${attributes.collection}`}
                    disabled={reindex.isPending}
                    aria-label={t('core.search.reindexOne', { collection: label })}
                    onClick={() => reindex.mutate(attributes.collection)}
                  >
                    {t('core.search.reindex')}
                  </Button>
                </TableCell>
              </TableRow>
            );
          })}
        </TableBody>
      </Table>
    );
  }

  const allJob = started[ALL];
  return (
    <div data-testid="search-settings-page" className="flex flex-col gap-4">
      <PageHeader
        title={t('core.search.title')}
        description={t('core.search.description')}
        actions={
          <Button testId="search-reindex-all" disabled={reindex.isPending} onClick={() => reindex.mutate(null)}>
            {t('core.search.reindexAll')}
          </Button>
        }
      />
      <Section title={t('core.search.summary')}>
        <p className="text-sm" data-testid="search-total-indexed">
          {indexes.data === undefined ? null : t('core.search.total', { count: indexes.data.totalIndexed })}
        </p>
        {allJob === undefined ? null : (
          <p className="flex items-center gap-2 text-sm">
            {t('core.search.allJob')} <JobState id={allJob} testId="search-job-state-all" />
          </p>
        )}
      </Section>
      {body}
    </div>
  );
}
