import type { RenderModelDataTable } from '@kn/protocol';
import { Badge, Button, ErrorMessage, Skeleton, useT } from '@kn/ui';
import type { ReactNode } from 'react';
import { ConfirmDialog } from '../ConfirmDialog.tsx';
import type { ValueFormat } from '../format/value.ts';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';
import type { CellFormat, RowPath } from './format.ts';

export interface DataTableColumn {
  readonly label: string;
  /** A path into the row. */
  readonly path: RowPath;
  /** A cell format name, or a value format (kn-dev spec p8/14 R24, C4); the core formats the cell. */
  readonly format?: CellFormat | 'reference' | ValueFormat | undefined;
}

export interface DataTableNavigate {
  readonly kind: 'navigate';
  readonly label: string;
  /** A `ui-routes` name. */
  readonly route: string;
  /** Each route param, from a path into the row. */
  readonly params?: Readonly<Record<string, RowPath>> | undefined;
}

export interface DataTableModuleRoute {
  readonly kind: 'moduleRoute';
  readonly label: string;
  readonly module: string;
  readonly route: string;
  /** `POST` (the default) or `DELETE`; `GET` only with `save`. */
  readonly method?: 'GET' | 'POST' | 'DELETE' | undefined;
  /**
   * A `GET` whose answer is a file: its bytes are handed to the host's `Files.save`, named by the
   * answer's `Content-Disposition`, else by `fileName`'s path into the row.
   */
  readonly save?: boolean | undefined;
  /** A save's fallback file name, a path into the row; default `["attributes", "name"]`. */
  readonly fileName?: RowPath | undefined;
  /** A `POST`'s JSON:API `data.type`; without it a `POST` sends no body. */
  readonly type?: string | undefined;
  /** One path into the row per `*` segment of the route's path, in order. */
  readonly params?: readonly RowPath[] | undefined;
  /** A message key: asked before the call when set. */
  readonly confirm?: string | undefined;
}

export type DataTableAction = DataTableNavigate | DataTableModuleRoute;

export interface DataTableProps {
  /** A declared view source; its result's `data` list is the rows. */
  readonly source: string;
  readonly columns: readonly DataTableColumn[];
  /** The path of a row's key; default `["id"]`. */
  readonly rowKey?: RowPath | undefined;
  /** A string state entry: choosing a row writes its key. */
  readonly select?: string | undefined;
  readonly rowActions?: readonly DataTableAction[] | undefined;
  /** The accessible name of the table. */
  readonly label?: string | undefined;
  /** A message key shown with no rows. */
  readonly empty?: string | undefined;
}

type Ready = Extract<RenderModelDataTable, { data: 'ready' }>;

/**
 * `kn.data-table` in a view (kn-dev spec p4/16 G2, G9, p2/46 R25, R33): a table of any source's
 * rows. The core reads the source, pages it, formats each cell, decides which row actions each
 * row can take and runs them (a navigation, a module route call with its confirmation, reread,
 * redirect check and module message, or a `files.save`); this draws
 * `render-models/kn.data-table.v1` and sends `selectRow {key}`, `loadMore`,
 * `rowAction {key, action}`, `confirmAction` and `cancelAction`. Cells are plain text.
 */
export function DataTableNode({
  testId: nodeTestId,
  props,
  model,
  dispatch,
}: ViewComponentProps<RenderModelDataTable>): ReactNode {
  const t = useT();
  const testId = `${nodeTestId}-table`;
  if (model === undefined || model.data === undefined || model.data === 'pending') {
    return (
      <div data-testid={testId} aria-busy="true" className="flex flex-col gap-2">
        <Skeleton testId={`${testId}-loading`} className="h-8 w-full" />
        <Skeleton className="h-8 w-full" />
      </div>
    );
  }
  if (model.data === 'error') {
    return (
      <ErrorMessage
        testId={`${testId}-error`}
        title={t('blocks.dataTable.failed')}
        onRetry={() => dispatch('$retry')}
        retryLabel={t('blocks.view.retry')}
      />
    );
  }
  const ready = model as Ready;
  const columns = Array.isArray(props.columns) ? (props.columns as readonly DataTableColumn[]) : [];
  const label = typeof props.label === 'string' ? props.label : undefined;
  const empty = typeof props.empty === 'string' ? props.empty : 'blocks.dataTable.empty';
  const hasActions = ready.actions.length > 0;
  const width = columns.length + (hasActions ? 1 : 0);
  const { paging, confirm } = ready;
  return (
    <div data-testid={testId} className="flex min-w-0 flex-col gap-2 overflow-x-auto">
      <table aria-label={label} className="w-full border-collapse text-sm [overflow-wrap:anywhere]">
        <thead>
          <tr>
            {columns.map((column, index) => (
              <th
                // biome-ignore lint/suspicious/noArrayIndexKey: columns are a fixed list of the definition
                key={index}
                scope="col"
                className="border-border border-b px-2 py-2 sm:px-3 text-left font-medium text-muted-fg"
              >
                {column.label}
              </th>
            ))}
            {hasActions ? (
              <th scope="col" className="border-border border-b px-2 py-2 sm:px-3">
                <span className="sr-only">{t('blocks.dataTable.actions')}</span>
              </th>
            ) : null}
          </tr>
        </thead>
        <tbody>
          {ready.rows.length === 0 ? (
            <tr>
              <td colSpan={width} data-testid={`${testId}-empty`} className="px-3 py-6 text-center text-muted-fg">
                {t(empty)}
              </td>
            </tr>
          ) : (
            ready.rows.map((row, index) => {
              const { key } = row;
              return (
                <tr
                  key={key ?? `#${index}`}
                  data-testid={`${testId}-row`}
                  aria-selected={ready.selectable ? row.selected : undefined}
                  className={row.selected ? 'bg-primary/10' : undefined}
                >
                  {row.cells.map((cell, at) => (
                    // biome-ignore lint/suspicious/noArrayIndexKey: cells follow the fixed columns of the definition
                    <td key={at} className="border-border border-b px-2 py-2 sm:px-3">
                      {at === 0 && ready.selectable && key !== null ? (
                        <button
                          type="button"
                          data-testid={`${testId}-select`}
                          aria-pressed={row.selected}
                          className="text-left text-primary underline-offset-2 hover:underline"
                          onClick={() => dispatch('selectRow', { key })}
                        >
                          {cell.text === '' ? key : cell.text}
                        </button>
                      ) : cell.tone !== null && cell.text !== '' ? (
                        <Badge tone={cell.tone}>{cell.text}</Badge>
                      ) : (
                        cell.text
                      )}
                    </td>
                  ))}
                  {hasActions ? (
                    <td className="border-border border-b px-2 py-2 sm:px-3">
                      <div className="flex flex-wrap justify-end gap-2">
                        {key === null
                          ? null
                          : row.actions.map((action) => (
                              <span key={action.action} className="inline-flex flex-col items-end gap-1">
                                <Button
                                  testId={`${testId}-action`}
                                  variant="ghost"
                                  size="sm"
                                  disabled={action.busy}
                                  aria-busy={action.busy}
                                  onClick={() => dispatch('rowAction', { key, action: action.action })}
                                >
                                  {action.label}
                                </Button>
                                {action.error === null ? null : (
                                  <span
                                    role="alert"
                                    data-testid={`${testId}-action-error`}
                                    className="text-danger text-xs"
                                  >
                                    {action.error}
                                  </span>
                                )}
                              </span>
                            ))}
                      </div>
                    </td>
                  ) : null}
                </tr>
              );
            })
          )}
        </tbody>
      </table>
      {paging.more || paging.loading || paging.failed ? (
        <div className="flex items-center gap-2">
          <Button
            testId={`${testId}-more`}
            variant="secondary"
            size="sm"
            disabled={paging.loading}
            aria-busy={paging.loading}
            onClick={() => dispatch('loadMore')}
          >
            {t('blocks.dataTable.loadMore')}
          </Button>
          {paging.failed ? (
            <span role="alert" className="text-danger text-sm">
              {t('blocks.dataTable.moreFailed')}
            </span>
          ) : null}
        </div>
      ) : null}
      <ConfirmDialog
        open={confirm !== null}
        onOpenChange={(open) => {
          if (!open) dispatch('cancelAction');
        }}
        title={confirm?.title ?? ''}
        description={confirm?.description ?? ''}
        confirmLabel={confirm?.confirmLabel ?? ''}
        onConfirm={async () => dispatch('confirmAction')}
      />
    </div>
  );
}
