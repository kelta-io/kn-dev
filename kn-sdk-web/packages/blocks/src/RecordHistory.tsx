import type { CollectionSchemaField, JsonApiResource } from '@kn/sdk';
import { recordKeys, useApi, useCollectionDefinition } from '@kn/sdk/react';
import { Badge, Button, ErrorMessage, Icon, Skeleton, useT } from '@kn/ui';
import { useInfiniteQuery, useQuery } from '@tanstack/react-query';
import { type ReactNode, useContext, useMemo } from 'react';
import { useBlocks } from './context.tsx';
import { FieldValue } from './FieldValue.tsx';
import { fieldLabel, readableFields } from './fields.ts';
import { RecordContext } from './record-page.tsx';
import { RecordVersion, useUserLabels } from './record-version.ts';

interface HistoryChange {
  readonly field: string;
  readonly meta?: { readonly keys?: readonly string[] };
}

const PAGE_SIZE = 20;

interface VersionList {
  readonly data: readonly JsonApiResource[];
  readonly links?: { readonly next?: string | null };
}

function author(version: JsonApiResource): string | null {
  const related = version.relationships?.changedBy as { readonly data?: { readonly id?: string } | null } | undefined;
  return related?.data?.id ?? null;
}

function summary(version: JsonApiResource, t: ReturnType<typeof useT>): string {
  const { changeType, changedFields } = version.attributes;
  const fields = Array.isArray(changedFields) ? (changedFields as string[]) : [];
  if (changeType === 'CREATED') return t('blocks.activity.created');
  if (changeType === 'DELETED') return t('blocks.activity.deleted');
  return t(fields.length === 1 ? 'blocks.activity.updatedOne' : 'blocks.activity.updatedMany', {
    count: String(fields.length),
    fields: fields.join(', '),
  });
}

/** The record's versions, newest first (R17, R18), or the open one (R19, R20). Read-only. */
export function RecordHistory(): ReactNode {
  const context = useContext(RecordContext);
  if (context === null) {
    return null;
  }
  return <RecordHistoryPanel collection={context.collection} id={context.record.id} fields={context.fields} />;
}

/**
 * The History tab of one record, given its collection and id (a view's `kn.record-detail` gives
 * the core's model's). Without `fields` the open version is labelled from the collection's
 * definition, read here.
 */
export function RecordHistoryPanel({
  collection,
  id,
  fields,
}: {
  readonly collection: string;
  readonly id: string;
  /** The fields the caller may see; default the definition's readable fields. */
  readonly fields?: readonly CollectionSchemaField[] | undefined;
}): ReactNode {
  const selection = useContext(RecordVersion);
  if (selection === null) {
    return null;
  }
  if (selection.version === null) {
    return <VersionRows collection={collection} id={id} open={selection.open} />;
  }
  return fields === undefined ? (
    <ReadVersionDetail collection={collection} id={id} version={selection.version} back={selection.back} />
  ) : (
    <VersionDetail collection={collection} id={id} version={selection.version} fields={fields} back={selection.back} />
  );
}

function ReadVersionDetail(props: {
  readonly collection: string;
  readonly id: string;
  readonly version: number;
  readonly back: () => void;
}): ReactNode {
  const schema = useCollectionDefinition(props.collection);
  const { permissions } = useBlocks();
  const fields = useMemo(
    () => (schema.data === undefined ? undefined : readableFields(schema.data, permissions)),
    [schema.data, permissions],
  );
  if (fields === undefined) {
    return schema.isError ? null : <Skeleton className="h-24 w-full" />;
  }
  return <VersionDetail {...props} fields={fields} />;
}

function VersionRows({
  collection,
  id,
  open,
}: {
  readonly collection: string;
  readonly id: string;
  readonly open: (version: number) => void;
}): ReactNode {
  const t = useT();
  const client = useApi();
  const pages = useInfiniteQuery({
    queryKey: [...recordKeys.one(client.slug, collection, id), 'history'],
    initialPageParam: 1,
    queryFn: async ({ pageParam, signal }) => {
      const query = [
        ['page[number]', String(pageParam)],
        ['page[size]', String(PAGE_SIZE)],
      ] as const;
      const path = `/api/${encodeURIComponent(collection)}/${encodeURIComponent(id)}/_history` as const;
      return (await client.get<VersionList>(path, { query, signal })).data;
    },
    getNextPageParam: (last, _all, page) => (last.links?.next == null ? undefined : page + 1),
  });
  const rows = useMemo(() => pages.data?.pages.flatMap((page) => page.data) ?? [], [pages.data]);
  const authors = useMemo(() => rows.flatMap((row) => author(row) ?? []), [rows]);
  const label = useUserLabels(authors);
  if (pages.isError) {
    return <ErrorMessage title={t('blocks.history.failed')} onRetry={() => void pages.refetch()} />;
  }
  if (pages.isPending) {
    return <Skeleton className="h-24 w-full" />;
  }
  if (rows.length === 0) {
    return <p className="m-0 text-muted-fg text-sm">{t('blocks.history.empty')}</p>;
  }
  return (
    <div className="flex flex-col gap-1">
      {rows.map((row) => {
        const number = Number(row.attributes.versionNumber);
        const by = author(row);
        const time = row.attributes.createdAt;
        return (
          <button
            key={row.id}
            type="button"
            data-testid="record-version-row"
            onClick={() => open(number)}
            className="flex flex-wrap items-baseline gap-x-3 rounded p-2 text-left text-sm hover:bg-muted"
          >
            <span className="font-medium">{`v${number}`}</span>
            <span className="min-w-0 flex-1">{summary(row, t)}</span>
            {typeof time === 'string' ? (
              <span className="text-muted-fg text-xs">{new Date(time).toLocaleString()}</span>
            ) : null}
            {by === null ? null : <span className="text-muted-fg text-xs">{label(by)}</span>}
          </button>
        );
      })}
      {pages.hasNextPage ? (
        <Button variant="secondary" onClick={() => void pages.fetchNextPage()}>
          {t('blocks.activity.more')}
        </Button>
      ) : null}
    </div>
  );
}

function VersionDetail({
  collection,
  id,
  version,
  fields,
  back,
}: {
  readonly collection: string;
  readonly id: string;
  readonly version: number;
  readonly fields: readonly CollectionSchemaField[];
  readonly back: () => void;
}): ReactNode {
  const t = useT();
  const client = useApi();
  const row = useQuery({
    queryKey: [...recordKeys.one(client.slug, collection, id), 'history', version],
    queryFn: async ({ signal }) => {
      const path = `/api/${encodeURIComponent(collection)}/${encodeURIComponent(id)}/_history/${version}` as const;
      return (await client.get<{ readonly data: JsonApiResource }>(path, { signal })).data.data;
    },
  });
  const diff = useQuery({
    queryKey: [...recordKeys.one(client.slug, collection, id), 'history-diff', version],
    enabled: version > 1 && fields.some((field) => field.type === 'DEFINED_VALUES'),
    queryFn: async ({ signal }) => {
      const path = `/api/${encodeURIComponent(collection)}/${encodeURIComponent(id)}/_diff` as const;
      const query = [
        ['fromVersion', String(version - 1)],
        ['toVersion', String(version)],
      ] as const;
      const { data } = await client.get<{ readonly data: JsonApiResource }>(path, { query, signal });
      return data.data.attributes.changes as readonly HistoryChange[];
    },
  });
  const backButton = (
    <Button variant="secondary" onClick={back}>
      <Icon name="arrow-left" />
      {t('blocks.history.back')}
    </Button>
  );
  if (row.isError) {
    return (
      <div className="flex flex-col items-start gap-2">
        {backButton}
        <ErrorMessage title={t('blocks.history.failed')} onRetry={() => void row.refetch()} />
      </div>
    );
  }
  if (row.data === undefined) {
    return <Skeleton className="h-24 w-full" />;
  }
  const snapshot = (row.data.attributes.snapshot ?? {}) as Readonly<Record<string, unknown>>;
  const changed = new Set(row.data.attributes.changedFields as readonly string[]);
  return (
    <div data-testid="record-version-detail" className="flex flex-col items-start gap-3">
      {backButton}
      <h3 className="m-0 font-medium text-sm">{`v${version}`}</h3>
      <dl className="m-0 grid w-full gap-x-4 gap-y-1 min-[480px]:grid-cols-[minmax(10rem,12rem)_1fr]">
        {fields.map((field) => (
          <div key={field.name} className="contents">
            <dt className="flex items-center gap-2 font-medium text-muted-fg text-xs min-[480px]:pt-1">
              {fieldLabel(field)}
              {changed.has(field.name) ? (
                <Badge testId="record-version-changed">{t('blocks.history.changed')}</Badge>
              ) : null}
            </dt>
            <dd className="m-0 min-w-0 text-fg min-[480px]:py-1">
              {field.type === 'DEFINED_VALUES' && definedEntries(snapshot[field.name]) !== null ? (
                <DefinedHistoryValue
                  value={snapshot[field.name]}
                  changedKeys={diff.data?.find((change) => change.field === field.name)?.meta?.keys ?? []}
                />
              ) : field.name in snapshot ? (
                <FieldValue field={field} value={snapshot[field.name]} attributes={snapshot} />
              ) : (
                <span className="text-muted-fg">{t('blocks.history.notRecorded')}</span>
              )}
            </dd>
          </div>
        ))}
      </dl>
    </div>
  );
}

function definedEntries(value: unknown): [string, unknown][] | null {
  if (value === null || typeof value !== 'object' || !('values' in value)) return null;
  const values = value.values;
  return values !== null && typeof values === 'object' && !Array.isArray(values) ? Object.entries(values) : null;
}

function DefinedHistoryValue({ value, changedKeys }: { value: unknown; changedKeys: readonly string[] }): ReactNode {
  const t = useT();
  const entries = new Map(definedEntries(value) ?? []);
  const keys = new Set([...entries.keys(), ...changedKeys]);
  return (
    <dl className="m-0 grid grid-cols-[minmax(0,max-content)_1fr] gap-x-3 gap-y-1 text-sm">
      {[...keys].map((key) => (
        <div key={key} className="contents">
          <dt className="text-muted-fg">{key}</dt>
          <dd className="m-0 flex flex-wrap items-baseline gap-2 break-all">
            {entries.has(key) ? JSON.stringify(entries.get(key)) : t('blocks.history.notRecorded')}
            {changedKeys.includes(key) ? <Badge>{t('blocks.history.changed')}</Badge> : null}
          </dd>
        </div>
      ))}
    </dl>
  );
}
