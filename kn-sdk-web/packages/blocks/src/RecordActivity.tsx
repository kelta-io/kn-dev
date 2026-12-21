import { fetchAllByKey, isApiError, type JsonApiResource } from '@kn/sdk';
import { recordKeys, useApi } from '@kn/sdk/react';
import { Button, ErrorMessage, Skeleton, useMessages, useT } from '@kn/ui';
import { useQueries, useQuery } from '@tanstack/react-query';
import { type MouseEvent, type ReactNode, useContext, useMemo, useState } from 'react';
import {
  type ActivityEntry,
  type ActivitySource,
  entryTitle,
  mayAsk,
  mergeActivity,
  type SourcePages,
  sourceLabel,
  sourceRequest,
  stampEntries,
  toEntry,
  toSource,
} from './activity.ts';
import { useBlocks } from './context.tsx';
import { RecordContext } from './record-page.tsx';
import { RecordVersion, useUserLabels } from './record-version.ts';

const PAGE_SIZE = 20;
const STEP = 5;
const NO_PAGES: Readonly<Record<string, number>> = {};
const NO_SOURCES: readonly ActivitySource[] = [];

interface SourceList {
  readonly data: readonly JsonApiResource[];
  readonly links?: { readonly next?: string | null };
}

/** A source that is not this reader's is left out silently; only another failure tells (C11). */
function isNotYours(error: unknown): boolean {
  return isApiError(error) && (error.status === 401 || error.status === 403 || error.status === 404);
}

/** A source that failed for a reason other than not being the caller's (kn-dev spec p8/23 R24). */
interface Failure {
  readonly source: string;
  retry(): void;
}

interface Activity {
  readonly loading: boolean;
  /** The sources that failed, each with its own Retry; the other sources' entries stay. */
  readonly failures: readonly Failure[];
  /** The list of sources itself could not be read. */
  readonly listFailed: boolean;
  retryList(): void;
  readonly entries: readonly ActivityEntry[];
  readonly holder: string | null;
  fetchMore(source: string): void;
}

/**
 * Every source of one record, one page each until the block asks for more. Called only below the
 * record's own read (spec p2/30 → Mail): `RecordContext` exists once that read succeeded.
 */
function useActivity(collection: string, record: JsonApiResource, tracked: boolean): Activity {
  const client = useApi();
  const { permissions } = useBlocks();
  const [pages, setPages] = useState(NO_PAGES);
  const rows = useQuery({
    queryKey: [...recordKeys.all(client.slug), 'activity-sources'],
    queryFn: ({ signal }) => fetchAllByKey(client, '/api/activity-sources', 'name', [], { signal }),
    retry: false,
  });
  const sources = useMemo(
    () =>
      (rows.data ?? NO_SOURCES)
        .flatMap((row) => {
          const source = 'attributes' in row ? toSource(row as JsonApiResource) : null;
          return source === null ? [] : [source];
        })
        .filter((source) => source.kind !== 'versions' || tracked)
        // R23: a source whose operation's gate the caller lacks is not asked, and shows no error.
        .filter((source) => mayAsk(source, permissions.systemPermissions)),
    [rows.data, tracked, permissions.systemPermissions],
  );
  const wanted = sources.flatMap((source) =>
    Array.from({ length: pages[source.name] ?? 1 }, (_, index) => ({ source, page: index + 1 })),
  );
  const results = useQueries({
    queries: wanted.map(({ source, page }) => ({
      queryKey: [...recordKeys.one(client.slug, collection, record.id), 'activity', source.name, page],
      queryFn: async ({ signal }: { readonly signal: AbortSignal }) => {
        const { path, query } = sourceRequest(source, collection, record.id);
        const size = [
          ['page[number]', String(page)],
          ['page[size]', String(PAGE_SIZE)],
        ] as const;
        return (await client.get<SourceList>(path, { query: [...query, ...size], signal })).data;
      },
      retry: false,
    })),
  });
  const merged = useMemo(() => {
    const bySource: SourcePages[] = sources.map((source) => {
      const own = wanted.flatMap(({ source: of }, index) => (of === source ? [results[index]] : []));
      const last = own.at(-1)?.data;
      return {
        source: source.name,
        entries: own.flatMap((result) => (result?.data?.data ?? []).map((row) => toEntry(source, row))),
        more: last?.links?.next != null,
      };
    });
    return mergeActivity(
      tracked ? bySource : [...bySource, { source: 'stamps', entries: stampEntries(record), more: false }],
    );
  }, [sources, wanted, results, tracked, record]);
  const failed = new Map<string, Failure>();
  results.forEach((result, index) => {
    const name = wanted[index]?.source.name;
    if (name !== undefined && result.error !== null && !isNotYours(result.error) && !failed.has(name)) {
      failed.set(name, {
        source: name,
        retry: () => {
          for (const [at, other] of results.entries()) {
            if (wanted[at]?.source.name === name && other.error !== null) {
              void other.refetch();
            }
          }
        },
      });
    }
  });
  return {
    loading: rows.isPending || results.some((result) => result.isPending),
    failures: [...failed.values()],
    listFailed: rows.error !== null && !isNotYours(rows.error),
    retryList: () => void rows.refetch(),
    entries: merged.entries,
    holder: merged.holder,
    fetchMore: (source) => setPages((current) => ({ ...current, [source]: (current[source] ?? 1) + 1 })),
  };
}

function formatted(time: string | null): string {
  return time === null ? '' : new Date(time).toLocaleString();
}

function Entry({ entry, author }: { readonly entry: ActivityEntry; readonly author: string | null }): ReactNode {
  const t = useT();
  const messages = useMessages();
  const selection = useContext(RecordVersion);
  const { version } = entry;
  const label =
    version === undefined
      ? entry.stamp === undefined
        ? entryTitle(entry, messages, t)
        : t(`blocks.activity.${entry.stamp}`)
      : version.type === 'UPDATED'
        ? t(version.fields.length === 1 ? 'blocks.activity.updatedOne' : 'blocks.activity.updatedMany', {
            count: String(version.fields.length),
            fields: version.fields.join(', '),
          })
        : t(version.type === 'CREATED' ? 'blocks.activity.created' : 'blocks.activity.deleted');
  function open(event: MouseEvent<HTMLAnchorElement>): void {
    if (version !== undefined && selection !== null) {
      event.preventDefault();
      selection.open(version.number);
    }
  }
  return (
    <li data-testid="activity-entry" className="flex flex-col gap-0.5 text-sm">
      {version === undefined ? (
        <span>{label}</span>
      ) : (
        <a href={`?tab=history&version=${version.number}`} onClick={open} className="text-primary hover:underline">
          {label}
        </a>
      )}
      {entry.detail === undefined ? null : <span className="whitespace-pre-line break-words">{entry.detail}</span>}
      <span className="text-muted-fg text-xs">
        {[author, formatted(entry.time)].filter((part) => part !== null && part !== '').join(' · ')}
      </span>
    </li>
  );
}

/**
 * The record's activity, newest first across `activity-sources` (R21–R24): versions when the
 * collection tracks them, else the record's stamps, and every other source the reader may read.
 */
export function RecordActivity(): ReactNode {
  const context = useContext(RecordContext);
  return context === null || context.schema.systemCollection ? null : (
    <RecordActivityPanel
      collection={context.collection}
      record={context.record}
      tracked={context.schema.trackHistory === true}
    />
  );
}

/** The timeline of one record, given it (a view's `kn.record-detail` gives the core's model's). */
export function RecordActivityPanel({
  collection,
  record,
  tracked,
}: {
  readonly collection: string;
  readonly record: JsonApiResource;
  /** The collection's `trackHistory`. */
  readonly tracked: boolean;
}): ReactNode {
  return <Timeline key={record.id} collection={collection} record={record} tracked={tracked} />;
}

function Timeline({
  collection,
  record,
  tracked,
}: {
  readonly collection: string;
  readonly record: JsonApiResource;
  readonly tracked: boolean;
}): ReactNode {
  const t = useT();
  const messages = useMessages();
  const activity = useActivity(collection, record, tracked);
  const [shown, setShown] = useState(STEP);
  const visible = activity.entries.slice(0, shown);
  const authors = useMemo(() => visible.flatMap(({ actor }) => (actor === null ? [] : [actor])), [visible]);
  const author = useUserLabels(authors);
  const hidden = activity.entries.length > shown;
  function more(): void {
    if (!hidden && activity.holder !== null) {
      activity.fetchMore(activity.holder);
    }
    setShown((current) => current + STEP);
  }
  return (
    <section
      data-testid="record-activity"
      aria-label={t('blocks.activity.title')}
      className="kn-record-activity flex flex-col gap-2"
    >
      <h2 className="m-0 font-medium text-sm">{t('blocks.activity.title')}</h2>
      {activity.listFailed ? (
        <ErrorMessage
          testId="activity-failure"
          title={t('blocks.activity.partial')}
          retryLabel={t('blocks.activity.retry')}
          onRetry={activity.retryList}
        />
      ) : null}
      {activity.failures.map((failure) => (
        // R24: the failing source is named, with its own Retry; the others' entries stay.
        <div key={failure.source} data-source={failure.source}>
          <ErrorMessage
            testId="activity-failure"
            title={t('blocks.activity.sourceFailed', {
              source: Object.hasOwn(messages, `blocks.activity.source.${failure.source}`)
                ? t(`blocks.activity.source.${failure.source}`)
                : sourceLabel(failure.source),
            })}
            retryLabel={t('blocks.activity.retry')}
            onRetry={failure.retry}
          />
        </div>
      ))}
      {activity.loading && activity.entries.length === 0 ? (
        <Skeleton className="h-16 w-full" />
      ) : activity.entries.length === 0 ? (
        <p className="m-0 text-muted-fg text-sm">{t('blocks.activity.empty')}</p>
      ) : (
        <ol className="m-0 flex list-none flex-col gap-2 p-0">
          {visible.map((entry) => (
            <Entry key={entry.key} entry={entry} author={entry.actor === null ? null : author(entry.actor)} />
          ))}
        </ol>
      )}
      {hidden || activity.holder !== null ? (
        <Button variant="secondary" onClick={more}>
          {t('blocks.activity.more')}
        </Button>
      ) : null}
    </section>
  );
}
