import type { RenderModelRecordDetailRelatedList } from '@kn/protocol';
import { type CollectionQuery, type CollectionSchema, classifyError, fieldValue, type JsonApiResource } from '@kn/sdk';
import { useCollectionDefinition, useRecords } from '@kn/sdk/react';
import {
  Section,
  Skeleton,
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeaderCell,
  TableRow,
  useT,
  VisuallyHidden,
} from '@kn/ui';
import { type ReactNode, useContext, useMemo, useState } from 'react';
import { BlockError } from './BlockError.tsx';
import { RouteLink, useBlocks } from './context.tsx';
import { FieldValue } from './FieldValue.tsx';
import {
  collectionLabel,
  displayValue,
  fieldLabel,
  fieldVisibility,
  isSortable,
  listColumns,
  objectPermission,
} from './fields.ts';
import { includeRefused, referenceOf, useReferenceLabels } from './hooks.ts';
import { Pagination } from './list/Pagination.tsx';
import { referenceQuery } from './list/state.ts';
import { ModelError, ModelValue, RecordContext, type RecordContextValue } from './record-page.tsx';
import { isLineGrid, LineGrid } from './related-list/LineGrid.tsx';
import type { ViewComponentProps } from './view-runtime/registry.tsx';

export interface RelatedListProps {
  /** The child collection. */
  readonly collection: string;
  /** The child's reference to this record. */
  readonly field: string;
  /** Field names; default as in `RecordList`, without the reference itself. */
  readonly columns?: readonly string[] | undefined;
  readonly sortField?: string | undefined;
  readonly sortDirection?: 'asc' | 'desc' | undefined;
  /** Rows shown, 1 to 200. */
  readonly limit?: number | undefined;
  /** The `h2`; default the child collection's name. */
  readonly title?: string | undefined;
  /**
   * The line grid of kn-dev spec p8/15. A view draws it from the core's model; this standalone
   * block draws the read-only list and ignores them.
   */
  readonly edit?: boolean | undefined;
  readonly create?: boolean | undefined;
  readonly delete?: boolean | undefined;
  readonly orderField?: string | undefined;
  readonly parentField?: string | undefined;
  readonly maxDepth?: number | undefined;
  readonly totals?:
    | readonly { readonly measure: 'sum' | 'avg' | 'min' | 'max' | 'count'; readonly field?: string }[]
    | undefined;
  readonly totalsOf?: 'all' | 'roots' | undefined;
  /** A create form's draft grid (kn-dev spec p8/32 R2): the rows its save needs. */
  readonly minRows?: number | undefined;
  readonly testId?: string | undefined;
}

/**
 * The child records of the record `kn.record-detail` read (spec p2/34 R2, R9): an ordinary list
 * filter on the reference field, so the child's own authorization applies. A caller without read
 * on the child, or on the reference field, sees nothing. When more rows exist it links to the
 * child's list by route, filtered on the reference to this record (the list's URL `filter`).
 * Test ids: `related-list`, `related-row-<i>`, `related-more`.
 */
export function RelatedList(props: RelatedListProps): ReactNode {
  const context = useContext(RecordContext);
  const { permissions } = useBlocks();
  if (
    context === null ||
    !objectPermission(permissions, props.collection).canRead ||
    fieldVisibility(permissions, props.collection, props.field) === 'HIDDEN'
  ) {
    return null;
  }
  return <Readable {...props} parent={context} />;
}

function Readable(props: RelatedListProps & { readonly parent: RecordContextValue }): ReactNode {
  const schema = useCollectionDefinition(props.collection);
  const testId = props.testId ?? 'related-list';
  if (schema.isError) {
    return hiddenFailure(schema.error) ? null : (
      <div data-testid={testId}>
        <BlockError error={schema.error} onRetry={() => void schema.refetch()} what="collection" />
      </div>
    );
  }
  if (schema.data === undefined) {
    return <Loading testId={testId} />;
  }
  return (
    <Rows
      key={JSON.stringify([props.collection, props.field, props.parent.record.id])}
      {...props}
      testId={testId}
      schema={schema.data}
    />
  );
}

/** The child answered that this caller may not have it: the same as no read permission. */
function hiddenFailure(error: unknown): boolean {
  const kind = classifyError(error);
  return kind === 'forbidden' || kind === 'not-found';
}

function Loading({ testId }: { readonly testId: string }): ReactNode {
  const t = useT();
  return (
    <div data-testid={testId} aria-busy="true" className="flex flex-col gap-2">
      <VisuallyHidden>{t('blocks.list.loading')}</VisuallyHidden>
      <Skeleton className="h-9 w-full" />
    </div>
  );
}

interface RowsProps extends RelatedListProps {
  readonly testId: string;
  readonly parent: RecordContextValue;
  readonly schema: CollectionSchema;
}

function Rows({
  collection,
  field,
  columns,
  sortField,
  sortDirection,
  limit = 5,
  title,
  testId,
  parent,
  schema,
}: RowsProps): ReactNode {
  const t = useT();
  const { navigation, permissions } = useBlocks();
  const parentId = parent.record.id;
  const [page, setPage] = useState(1);
  const query = useMemo<CollectionQuery>(
    () => ({
      filter: { [field]: { eq: parentId } },
      ...(sortField !== undefined && isSortable(schema.fields.find((candidate) => candidate.name === sortField))
        ? { sort: [sortDirection === 'desc' ? `-${sortField}` : sortField] }
        : {}),
      page: { number: page, size: limit },
    }),
    [field, parentId, sortField, sortDirection, limit, schema, page],
  );
  const shown = useMemo(
    () => listColumns(schema, permissions, columns).filter((column) => columns !== undefined || column.name !== field),
    [schema, permissions, columns, field],
  );
  const include = useMemo(
    () =>
      shown
        // A self-reference may point to primary data, which JSON:API omits from included.
        .filter(
          ({ reference }) =>
            reference?.target &&
            reference.target !== collection &&
            objectPermission(permissions, reference.target).canRead,
        )
        .map((column) => column.name)
        .slice(0, 10),
    [shown, collection, permissions],
  );
  const compound = useRecords(collection, { ...query, include }, { enabled: include.length > 0 });
  const useCompound = include.length > 0 && !includeRefused(compound.error);
  const plain = useRecords(collection, query, { enabled: !useCompound });
  const list = useCompound ? compound : plain;
  const records = list.data?.data ?? [];
  const references = useReferenceLabels(
    shown,
    records,
    list.data?.included as readonly JsonApiResource[] | undefined,
    useCompound ? include : undefined,
  );
  if (list.isError) {
    return hiddenFailure(list.error) ? null : (
      <div data-testid={testId}>
        <BlockError error={list.error} onRetry={() => void list.refetch()} what="collection" />
      </div>
    );
  }
  if (list.data === undefined) {
    return <Loading testId={testId} />;
  }
  const label = title ?? collectionLabel(schema);
  const listRoute = parent.routes.list;
  const more = (list.data.meta.page?.totalPages ?? 1) > 1;
  return (
    <Section testId={testId} title={label}>
      {records.length === 0 ? (
        <p className="m-0 text-muted-fg text-sm">{t('blocks.related.empty')}</p>
      ) : (
        <Table>
          <TableHead>
            <TableRow>
              {shown.map((column) => (
                <TableHeaderCell key={column.name}>{fieldLabel(column)}</TableHeaderCell>
              ))}
            </TableRow>
          </TableHead>
          <TableBody>
            {records.map((record, index) => {
              const target = navigation.recordRoute?.(collection, record.id) ?? null;
              return (
                <TableRow key={record.id} testId={`related-row-${index}`}>
                  {shown.map((column, position) => {
                    const value = fieldValue(record, column.name);
                    return (
                      <TableCell key={column.name}>
                        {position === 0 && target !== null ? (
                          <RouteLink route={target.route} params={target.params} className="text-primary underline">
                            {column.name === schema.displayField ? (
                              displayValue(record, schema)
                            ) : (
                              <FieldValue
                                field={column}
                                value={value}
                                reference={referenceOf(references, column, record)}
                                attributes={record.attributes}
                                linkReference={false}
                              />
                            )}
                          </RouteLink>
                        ) : (
                          <FieldValue
                            field={column}
                            value={value}
                            reference={referenceOf(references, column, record)}
                            attributes={record.attributes}
                          />
                        )}
                      </TableCell>
                    );
                  })}
                </TableRow>
              );
            })}
          </TableBody>
        </Table>
      )}
      {more && list.data.meta.page && (
        <Pagination
          page={page}
          pages={list.data.meta.page.totalPages}
          count={list.data.meta.page.total}
          clampedSize={null}
          onPage={setPage}
          list={label}
        />
      )}
      {more && listRoute !== undefined ? (
        <RouteLink
          route={listRoute}
          params={{ collection }}
          query={referenceQuery(field, parentId)}
          data-testid="related-more"
          className="text-primary text-sm underline"
        >
          {t('blocks.related.all', { collection: label })}
        </RouteLink>
      ) : null}
    </Section>
  );
}

/**
 * `kn.related-list` in a view (spec p2/34 R8): the core's page of the nearest detail's children;
 * a line grid when it edits, adds, deletes, moves, nests or totals (kn-dev spec p8/15).
 */
export function RelatedListNode({
  model,
  dispatch,
}: ViewComponentProps<RenderModelRecordDetailRelatedList>): ReactNode {
  return (
    <RelatedListView
      model={model}
      onPage={(number) => dispatch('page', { number })}
      onRetry={() => dispatch('retry')}
      dispatch={dispatch}
    />
  );
}

/**
 * One related list from the core's model, shared by `kn.related-list` and the detail's default
 * lists: the same DOM as `RelatedList` (`related-list`, `related-row-<i>`, `related-more`).
 * `hidden` draws nothing.
 */
export function RelatedListView({
  model,
  onPage,
  onRetry,
  dispatch,
  testId = 'related-list',
}: {
  readonly model: RenderModelRecordDetailRelatedList | undefined;
  readonly onPage: (number: number) => void;
  readonly onRetry: () => void;
  /** The node's events, for a line grid (kn-dev spec p8/15); a detail's default lists have none. */
  readonly dispatch?: ((name: string, payload?: unknown) => void) | undefined;
  readonly testId?: string | undefined;
}): ReactNode {
  if (model === undefined || model.status === 'loading') {
    return <Loading testId={testId} />;
  }
  if (model.status === 'hidden') {
    return null;
  }
  if (model.status === 'error') {
    return (
      <div data-testid={testId}>
        <ModelError error={model.error} what="collection" onRetry={onRetry} />
      </div>
    );
  }
  if (model.status !== 'ready') {
    return null;
  }
  if (dispatch !== undefined && isLineGrid(model)) {
    return <LineGrid model={model} dispatch={dispatch} testId={testId} />;
  }
  const { pagination, more } = model;
  return (
    <Section testId={testId} title={model.title}>
      {model.rows.length === 0 ? (
        <p className="m-0 text-muted-fg text-sm">{model.emptyText}</p>
      ) : (
        <Table>
          <TableHead>
            <TableRow>
              {model.columns.map((column) => (
                <TableHeaderCell key={column.field}>{column.label}</TableHeaderCell>
              ))}
            </TableRow>
          </TableHead>
          <TableBody>
            {model.rows.map((row, index) => (
              <TableRow key={row.key} testId={`related-row-${index}`}>
                {row.cells.map((cell, position) => (
                  // biome-ignore lint/suspicious/noArrayIndexKey: a row's cells follow its columns
                  <TableCell key={position}>
                    {position === 0 && row.link !== null ? (
                      <RouteLink route={row.link.route} params={row.link.params} className="text-primary underline">
                        <ModelValue value={cell} linked={false} />
                      </RouteLink>
                    ) : (
                      <ModelValue value={cell} />
                    )}
                  </TableCell>
                ))}
              </TableRow>
            ))}
          </TableBody>
        </Table>
      )}
      {pagination !== undefined && pagination.page !== null && pagination.pages !== null ? (
        <Pagination
          page={pagination.page}
          pages={pagination.pages}
          count={pagination.total ?? 0}
          clampedSize={pagination.clampedSize}
          onPage={onPage}
          list={model.title}
        />
      ) : null}
      {more === undefined ? null : (
        <RouteLink
          route={more.link.route}
          params={more.link.params}
          query={more.link.query}
          data-testid="related-more"
          className="text-primary text-sm underline"
        >
          {more.label}
        </RouteLink>
      )}
    </Section>
  );
}
