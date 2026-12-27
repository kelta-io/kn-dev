import type { RenderModelRecordDetailRelatedList, RenderModelRecordFormControl } from '@kn/protocol';
import {
  AlertDialog,
  Button,
  ErrorMessage,
  Icon,
  Menu,
  type MenuItem,
  Section,
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeaderCell,
  TableRow,
  useT,
  VisuallyHidden,
} from '@kn/ui';
import {
  type DragEvent,
  type FocusEvent,
  type KeyboardEvent,
  type ReactNode,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from 'react';
import { CoreFieldControl, controlId } from '../CoreFieldControl.tsx';
import { RouteLink } from '../context.tsx';
import { RecordConflictDialog } from '../RecordConflictDialog.tsx';
import { ModelValue } from '../record-page.tsx';

type Ready = Extract<RenderModelRecordDetailRelatedList, { status: 'ready' }>;
type Row = Ready['rows'][number];
type Dispatch = (name: string, payload?: unknown) => void;

/**
 * Whether a related list's model is a line grid (kn-dev spec p8/15): it edits, adds, deletes,
 * moves, nests or totals. A plain list keeps the plain table.
 */
export function isLineGrid(model: Ready): boolean {
  return (
    model.draft === true ||
    model.add !== undefined ||
    model.totals !== undefined ||
    model.reorder !== undefined ||
    model.columns.some((column) => column.editable === true) ||
    model.rows.some((row) => row.depth !== undefined || row.actions !== undefined || row.editing !== undefined)
  );
}

/** A row's place among its siblings (`aria-posinset`, `aria-setsize`) and whether it has children. */
interface Place {
  readonly position: number;
  readonly size: number;
  readonly parent: boolean;
}

function places(rows: readonly Row[]): Map<string, Place> {
  const siblings = new Map<string, string[]>();
  for (const row of rows) {
    const parent = row.parent ?? '';
    siblings.set(parent, [...(siblings.get(parent) ?? []), row.key]);
  }
  const parents = new Set(rows.map((row) => row.parent).filter((parent) => parent !== undefined));
  const out = new Map<string, Place>();
  for (const keys of siblings.values()) {
    keys.forEach((key, index) => {
      out.set(key, { position: index + 1, size: keys.length, parent: parents.has(key) });
    });
  }
  return out;
}

/** The rows a collapsed ancestor hides. */
function visible(rows: readonly Row[], collapsed: ReadonlySet<string>): Row[] {
  const hidden = new Set<string>();
  return rows.filter((row) => {
    if (row.parent !== undefined && (hidden.has(row.parent) || collapsed.has(row.parent))) {
      hidden.add(row.key);
      return false;
    }
    return true;
  });
}

/**
 * `kn.related-list` as a line grid (kn-dev spec p8/15 R24): the WAI-ARIA grid (a treegrid when
 * rows nest). Arrows move between cells, Enter or F2 opens a cell (`editCell`), Escape leaves the
 * control and a second Escape cancels the row (`cancelRow`); leaving the open row for another one
 * saves it (`saveRow`), as does Enter on its last editable cell. Every value, control, label,
 * permission and action is the core's model; this component only sends its events.
 *
 * A `draft` grid is a create form's lines (kn-dev spec p8/32 R21): the same grid, whose rows the
 * form saves, so leaving one writes nothing (the core takes `saveRow` as closing it), Enter never
 * submits the form around it, and each row shows its `problems`.
 */
export function LineGrid({
  model,
  dispatch,
  testId,
}: {
  readonly model: Ready;
  readonly dispatch: Dispatch;
  readonly testId: string;
}): ReactNode {
  const t = useT();
  const [collapsed, setCollapsed] = useState<ReadonlySet<string>>(new Set());
  const [active, setActive] = useState<readonly [number, number]>([0, 0]);
  const [dragging, setDragging] = useState<string | null>(null);
  const tableRef = useRef<HTMLTableElement>(null);
  const tree = model.rows.some((row) => row.depth !== undefined);
  const shown = useMemo(() => visible(model.rows, collapsed), [model.rows, collapsed]);
  const placed = useMemo(() => places(model.rows), [model.rows]);
  const editingRow = model.rows.find((row) => row.editing !== undefined);
  const movable = model.reorder?.available === true;
  const columns = model.columns;

  const cellOf = useCallback(
    (row: number, column: number) =>
      tableRef.current?.querySelector<HTMLElement>(`[data-cell="${row}:${column}"]`) ?? null,
    [],
  );
  const focusCell = useCallback(
    (row: number, column: number) => {
      const bounded: [number, number] = [
        Math.max(0, Math.min(row, shown.length - 1)),
        Math.max(0, Math.min(column, columns.length - 1)),
      ];
      setActive(bounded);
      cellOf(bounded[0], bounded[1])?.focus();
    },
    [cellOf, shown.length, columns.length],
  );

  // A cell the core opened takes focus: its control.
  const openField = editingRow?.editing?.field;
  const openKey = editingRow?.key;
  useEffect(() => {
    if (openKey === undefined || openField === undefined) return;
    const row = tableRef.current?.querySelector<HTMLElement>(`[data-row-key="${CSS.escape(openKey)}"]`);
    const id = controlId(openField, model.draft === true ? openKey : undefined);
    row?.querySelector<HTMLElement>(`#${CSS.escape(id)}`)?.focus();
  }, [openKey, openField, model.draft]);

  const onKeyDown = (event: KeyboardEvent<HTMLTableElement>) => {
    const target = event.target as HTMLElement;
    const cell = target.closest<HTMLElement>('[data-cell]');
    if (cell === null) return;
    const [rowText, columnText] = (cell.dataset.cell ?? '0:0').split(':');
    const rowIndex = Number(rowText);
    const columnIndex = Number(columnText);
    const row = shown[rowIndex];
    const column = columns[columnIndex];
    if (row === undefined || column === undefined) return;
    const inControl = target !== cell;
    if (inControl) {
      if (event.key === 'Escape') {
        event.preventDefault();
        cell.focus();
      } else if (event.key === 'Enter' && !event.shiftKey && target.tagName !== 'TEXTAREA') {
        // An input's Enter would submit the create form a draft grid sits in.
        if (model.draft === true && target.tagName === 'INPUT') event.preventDefault();
        const editable = Object.keys(row.editing?.cells ?? {});
        const last = columns.map((each) => each.field).filter((field) => editable.includes(field));
        if (last.at(-1) === column.field) {
          event.preventDefault();
          dispatch('saveRow', { key: row.key });
        }
      }
      return;
    }
    const move = (next: number, nextColumn: number) => {
      event.preventDefault();
      if (row.editing !== undefined && next !== rowIndex) {
        dispatch('saveRow', { key: row.key });
      }
      focusCell(next, nextColumn);
    };
    switch (event.key) {
      case 'ArrowDown':
        return move(rowIndex + 1, columnIndex);
      case 'ArrowUp':
        return move(rowIndex - 1, columnIndex);
      case 'ArrowRight':
        if (tree && columnIndex === 0 && placed.get(row.key)?.parent && collapsed.has(row.key)) {
          event.preventDefault();
          return setCollapsed(without(collapsed, row.key));
        }
        return move(rowIndex, columnIndex + 1);
      case 'ArrowLeft':
        if (tree && columnIndex === 0 && placed.get(row.key)?.parent && !collapsed.has(row.key)) {
          event.preventDefault();
          return setCollapsed(new Set([...collapsed, row.key]));
        }
        return move(rowIndex, columnIndex - 1);
      case 'Home':
        return move(rowIndex, 0);
      case 'End':
        return move(rowIndex, columns.length - 1);
      case 'Enter':
      case 'F2':
        if (column.editable === true && row.notApplicable?.includes(column.field) !== true) {
          event.preventDefault();
          dispatch('editCell', { key: row.key, field: column.field });
        }
        return;
      case 'Escape':
        if (row.editing !== undefined) {
          event.preventDefault();
          dispatch('cancelRow', { key: row.key });
        }
        return;
      default:
        return;
    }
  };

  // Focus leaving the open row for another row of this grid saves it (R10, R24).
  const onRowBlur = (row: Row) => (event: FocusEvent<HTMLTableRowElement>) => {
    if (row.editing === undefined || row.editing.busy) return;
    const next = event.relatedTarget as HTMLElement | null;
    if (next === null || event.currentTarget.contains(next)) return;
    if (tableRef.current?.contains(next) === true) {
      dispatch('saveRow', { key: row.key });
    }
  };

  const drop = (row: Row) => (event: DragEvent<HTMLTableRowElement>) => {
    event.preventDefault();
    const from = dragging;
    setDragging(null);
    if (from === null || from === row.key) return;
    dispatch('move', { key: from, before: row.key });
  };
  const sameParent = (row: Row) =>
    dragging !== null && model.rows.find((each) => each.key === dragging)?.parent === row.parent;

  const conflictRow = model.rows.find((row) => row.conflict !== undefined);
  const deleting = model.deleting;
  const hasActions = movable || model.rows.some((row) => row.actions !== undefined || row.editing !== undefined);

  return (
    <Section testId={testId} title={model.title}>
      {model.problem === undefined ? null : (
        <p role="alert" data-testid="related-problem" className="m-0 flex items-center gap-1 text-danger text-sm">
          <Icon name="circle-alert" className="size-3.5 shrink-0" />
          {model.problem}
        </p>
      )}
      <Table
        ref={tableRef}
        role={tree ? 'treegrid' : 'grid'}
        aria-label={model.title}
        onKeyDown={onKeyDown}
        testId={`${testId}-grid`}
      >
        <TableHead>
          <TableRow>
            {columns.map((column) => (
              <TableHeaderCell key={column.field}>{column.label}</TableHeaderCell>
            ))}
            {hasActions ? (
              <TableHeaderCell>
                <VisuallyHidden>{t('blocks.related.rowMenu')}</VisuallyHidden>
              </TableHeaderCell>
            ) : null}
          </TableRow>
        </TableHead>
        <TableBody>
          {shown.length === 0 && model.emptyText !== undefined ? (
            <TableRow>
              <TableCell colSpan={columns.length + (hasActions ? 1 : 0)}>
                <span className="text-muted-fg text-sm">{model.emptyText}</span>
              </TableCell>
            </TableRow>
          ) : null}
          {shown.map((row, index) => {
            const place = placed.get(row.key);
            const editing = row.editing;
            // A draft row's refusals show whether or not it is open (kn-dev spec p8/32 R14).
            const errors = [
              ...(editing?.errors ?? row.problems?.row ?? []),
              ...(row.error === undefined ? [] : [row.error]),
            ];
            const notices = [...(editing?.notices ?? []), ...(row.notChecked === undefined ? [] : [row.notChecked])];
            return [
              <TableRow
                key={row.key}
                testId={`related-row-${index}`}
                data-row-key={row.key}
                aria-busy={editing?.busy === true || undefined}
                {...(tree
                  ? {
                      'aria-level': (row.depth ?? 0) + 1,
                      'aria-posinset': place?.position,
                      'aria-setsize': place?.size,
                      ...(place?.parent ? { 'aria-expanded': !collapsed.has(row.key) } : {}),
                    }
                  : {})}
                draggable={movable && editing === undefined}
                onDragStart={() => setDragging(row.key)}
                onDragEnd={() => setDragging(null)}
                onDragOver={(event) => {
                  if (sameParent(row)) event.preventDefault();
                }}
                onDrop={drop(row)}
                onBlur={onRowBlur(row)}
              >
                {columns.map((column, position) => {
                  const control = editing?.cells[column.field];
                  const problem = control === undefined ? row.problems?.cells[column.field] : undefined;
                  const value = row.cells[position];
                  const isActive = active[0] === index && active[1] === position;
                  return (
                    <TableCell
                      key={column.field}
                      role="gridcell"
                      data-testid={`related-cell-${index}-${column.field}`}
                      data-cell={`${index}:${position}`}
                      tabIndex={isActive ? 0 : -1}
                      onFocus={(event) => {
                        if (event.target === event.currentTarget) setActive([index, position]);
                      }}
                      onClick={(event) => {
                        const link = (event.target as HTMLElement).closest('a');
                        if (column.editable === true && control === undefined && link === null) {
                          dispatch('editCell', { key: row.key, field: column.field });
                        }
                      }}
                      {...(column.editable === true ? { 'aria-readonly': false } : {})}
                    >
                      <div
                        className="flex items-center gap-1"
                        style={position === 0 && tree ? { paddingInlineStart: `${(row.depth ?? 0) * 1.25}rem` } : {}}
                      >
                        {position === 0 && tree && place?.parent ? (
                          <Button
                            variant="ghost"
                            size="icon"
                            tabIndex={-1}
                            aria-label={t(
                              collapsed.has(row.key) ? 'blocks.section.expand' : 'blocks.section.collapse',
                              {
                                section: typeof value?.text === 'string' ? value.text : '',
                              },
                            )}
                            onClick={() =>
                              setCollapsed(
                                collapsed.has(row.key) ? without(collapsed, row.key) : new Set([...collapsed, row.key]),
                              )
                            }
                          >
                            <Icon name={collapsed.has(row.key) ? 'chevron-right' : 'chevron-down'} />
                          </Button>
                        ) : null}
                        {control === undefined ? (
                          <CellValue row={row} field={column.field} position={position} value={value} />
                        ) : (
                          <CellControl
                            rowKey={row.key}
                            control={control}
                            dispatch={dispatch}
                            idScope={model.draft === true ? row.key : undefined}
                          />
                        )}
                      </div>
                      {problem === undefined ? null : (
                        <p className="m-0 flex items-center gap-1 text-danger text-sm">
                          <Icon name="circle-alert" className="size-3.5 shrink-0" />
                          {problem}
                        </p>
                      )}
                    </TableCell>
                  );
                })}
                {hasActions ? (
                  <TableCell>
                    <RowActions row={row} index={index} model={model} movable={movable} dispatch={dispatch} />
                  </TableCell>
                ) : null}
              </TableRow>,
              errors.length > 0 || notices.length > 0 || row.childrenTruncated !== undefined ? (
                <TableRow key={`${row.key}:notes`} testId={`related-row-error-${index}`}>
                  <TableCell colSpan={columns.length + (hasActions ? 1 : 0)}>
                    <div aria-live="polite" className="flex flex-col gap-1 text-sm">
                      {errors.map((error) => (
                        <p key={error} className="m-0 flex items-center gap-1 text-danger">
                          <Icon name="circle-alert" className="size-3.5 shrink-0" />
                          {error}
                        </p>
                      ))}
                      {notices.map((notice) => (
                        <p key={notice} className="m-0 text-muted-fg">
                          {notice}
                        </p>
                      ))}
                      {row.childrenTruncated === undefined ? null : (
                        <p className="m-0 text-muted-fg">
                          {row.childrenTruncated.link === null ? (
                            row.childrenTruncated.text
                          ) : (
                            <RouteLink
                              route={row.childrenTruncated.link.route}
                              params={row.childrenTruncated.link.params}
                              query={row.childrenTruncated.link.query}
                              className="text-primary underline"
                            >
                              {row.childrenTruncated.text}
                            </RouteLink>
                          )}
                        </p>
                      )}
                    </div>
                  </TableCell>
                </TableRow>
              ) : null,
            ];
          })}
        </TableBody>
        {model.totals === undefined ? null : (
          <Totals totals={model.totals} columns={columns.length} actions={hasActions} />
        )}
      </Table>
      <div className="flex flex-wrap items-center gap-3">
        {model.add === undefined ? null : (
          <Button variant="secondary" testId="related-add" onClick={() => dispatch('addRow', {})}>
            <Icon name="plus" />
            {model.add.label}
          </Button>
        )}
        {model.addUnavailable === undefined ? null : (
          <p className="m-0 text-muted-fg text-xs" data-testid="related-add-unavailable">
            {model.addUnavailable}
          </p>
        )}
        {model.reorder?.available === false && model.reorder.reason !== undefined ? (
          <p className="m-0 text-muted-fg text-xs">{model.reorder.reason}</p>
        ) : null}
        {model.more === undefined ? null : (
          <RouteLink
            route={model.more.link.route}
            params={model.more.link.params}
            data-testid="related-more"
            className="text-primary text-sm underline"
          >
            {model.more.label}
          </RouteLink>
        )}
      </div>
      <RecordConflictDialog
        open={conflictRow !== undefined}
        onReload={() => dispatch('reloadRow', { key: conflictRow?.key })}
        onKeepEditing={() => dispatch('keepEditing', { key: conflictRow?.key })}
        {...(conflictRow?.conflict === undefined ? {} : { copy: conflictRow.conflict })}
      />
      <AlertDialog
        key={deleting?.stage ?? 'closed'}
        open={deleting !== undefined}
        onOpenChange={(open) => {
          if (!open) dispatch('cancelDelete');
        }}
        title={deleting?.title ?? ''}
        description={deleting?.description ?? ''}
        confirmLabel={deleting?.confirmLabel ?? t('blocks.delete.confirm')}
        confirmTestId="related-delete-confirm"
        busy={deleting?.busy === true}
        onConfirm={() => dispatch('confirmDelete')}
      >
        {deleting?.error == null ? null : (
          <ErrorMessage
            title={deleting.error.title}
            detail={deleting.error.detail}
            requestId={deleting.error.requestId}
          />
        )}
      </AlertDialog>
    </Section>
  );
}

function without(set: ReadonlySet<string>, key: string): ReadonlySet<string> {
  const next = new Set(set);
  next.delete(key);
  return next;
}

/** A closed cell: its display, the row's link in the first one. */
function CellValue({
  row,
  field,
  position,
  value,
}: {
  readonly row: Row;
  readonly field: string;
  readonly position: number;
  readonly value: Row['cells'][number] | undefined;
}): ReactNode {
  if (value === undefined || row.notApplicable?.includes(field) === true) {
    return null;
  }
  if (position === 0 && row.link !== null && row.draft !== true) {
    return (
      // A 24px target of its own: the cell around it is a target too (WCAG 2.5.8).
      <RouteLink
        route={row.link.route}
        params={row.link.params}
        className="inline-flex min-h-6 min-w-6 items-center text-primary underline"
      >
        <ModelValue value={value} linked={false} />
      </RouteLink>
    );
  }
  return <ModelValue value={value} />;
}

/** An open cell: the record form's control, its events the row's. */
function CellControl({
  rowKey,
  control,
  dispatch,
  idScope,
}: {
  readonly rowKey: string;
  readonly control: RenderModelRecordFormControl;
  readonly dispatch: Dispatch;
  readonly idScope: string | undefined;
}): ReactNode {
  const cellDispatch = useCallback(
    (name: string, payload?: unknown) => {
      const body = (payload ?? {}) as { field?: string; value?: unknown; text?: string };
      if (name === 'change') {
        dispatch('cellChange', { key: rowKey, field: body.field, value: body.value });
      } else if (name === 'search') {
        dispatch('cellSearch', { key: rowKey, field: body.field, text: body.text });
      }
    },
    [dispatch, rowKey],
  );
  return (
    <div className="min-w-32 flex-1">
      <CoreFieldControl control={control} dispatch={cellDispatch} labelHidden idScope={idScope} />
    </div>
  );
}

/** Save and Cancel for the open row; else the row menu and the drag handle. */
function RowActions({
  row,
  index,
  model,
  movable,
  dispatch,
}: {
  readonly row: Row;
  readonly index: number;
  readonly model: Ready;
  readonly movable: boolean;
  readonly dispatch: Dispatch;
}): ReactNode {
  const t = useT();
  if (row.editing !== undefined) {
    return (
      <div className="flex items-center gap-1">
        <Button
          size="sm"
          testId={`related-save-${index}`}
          disabled={row.editing.busy}
          aria-busy={row.editing.busy || undefined}
          onClick={() => dispatch('saveRow', { key: row.key })}
        >
          {model.labels?.save ?? t('blocks.related.save')}
        </Button>
        <Button
          size="sm"
          variant="ghost"
          testId={`related-cancel-${index}`}
          disabled={row.editing.busy}
          onClick={() => dispatch('cancelRow', { key: row.key })}
        >
          {model.labels?.cancel ?? t('blocks.related.cancel')}
        </Button>
      </div>
    );
  }
  const actions = row.actions;
  const items: MenuItem[] = [];
  if (actions?.addUnder !== undefined) {
    items.push({
      key: 'addUnder',
      label: actions.addUnder.label,
      icon: 'plus',
      movesFocus: true,
      onSelect: () => dispatch('addRow', { under: row.key }),
    });
  }
  if (actions?.moveUp !== undefined) {
    items.push({
      key: 'moveUp',
      label: actions.moveUp.label,
      icon: 'arrow-up',
      onSelect: () => dispatch('moveUp', { key: row.key }),
    });
  }
  if (actions?.moveDown !== undefined) {
    items.push({
      key: 'moveDown',
      label: actions.moveDown.label,
      icon: 'arrow-down',
      onSelect: () => dispatch('moveDown', { key: row.key }),
    });
  }
  if (actions?.delete !== undefined) {
    items.push({
      key: 'delete',
      label: actions.delete.label,
      icon: 'trash-2',
      tone: 'danger',
      onSelect: () => dispatch('delete', { key: row.key }),
    });
  }
  return (
    <div className="flex items-center justify-end gap-1">
      {movable && (actions?.moveUp !== undefined || actions?.moveDown !== undefined) ? (
        <span className="cursor-grab text-muted-fg" aria-hidden="true">
          <Icon name="grip-vertical" />
        </span>
      ) : null}
      {items.length === 0 ? null : (
        <Menu
          testId={`related-row-menu-${index}-items`}
          items={items}
          trigger={
            <Button
              variant="ghost"
              size="icon"
              testId={`related-row-menu-${index}`}
              aria-label={t('blocks.related.rowMenu')}
            >
              <Icon name="ellipsis" />
            </Button>
          }
        />
      )}
    </div>
  );
}

/** The totals row (R6, R22): a `tfoot` row, the count in the first cell. */
function Totals({
  totals,
  columns,
  actions,
}: {
  readonly totals: NonNullable<Ready['totals']>;
  readonly columns: number;
  readonly actions: boolean;
}): ReactNode {
  const t = useT();
  return (
    <tfoot>
      <TableRow testId="related-totals" aria-busy={totals.status === 'loading' || undefined}>
        {Array.from({ length: columns }, (_, position) => {
          const cell = totals.cells[position] ?? null;
          let content: ReactNode = null;
          if (position === 0 && totals.status === 'error') {
            content = <span className="text-danger">{totals.error ?? t('blocks.related.totalsFailed')}</span>;
          } else if (position === 0 && totals.count !== undefined) {
            content = (
              <span className="flex flex-col">
                <ModelValue value={totals.count} />
                {cell === null ? null : <ModelValue value={cell} />}
              </span>
            );
          } else if (cell !== null && totals.status === 'ready') {
            content = <ModelValue value={cell} />;
          }
          return (
            // biome-ignore lint/suspicious/noArrayIndexKey: a totals cell follows its column
            <TableCell key={position} className="font-medium">
              {position === 0 ? <VisuallyHidden>{t('blocks.related.totals')}</VisuallyHidden> : null}
              {content}
            </TableCell>
          );
        })}
        {actions ? <TableCell /> : null}
      </TableRow>
    </tfoot>
  );
}
