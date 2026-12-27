/**
 * The bodies of `kn.record-list` from its render model (kn-dev spec p2/46 R25): the table (with
 * groups and their totals), the board, the gallery and the month, in the markup and test ids of
 * `RecordTable`, `KanbanBoard`, `GalleryGrid` and `CalendarMonth`. The core decided every row,
 * card, lane, day and label; the collapsed groups, the drag in progress and a broken image are
 * the only state here, and they are rendering. A drag only maps the pointer to `to`.
 */
import type {
  RenderModelRecordList,
  RenderModelRecordListCard,
  RenderModelRecordListError,
  RenderModelRecordListLink,
} from '@kn/protocol';
import { ApiError, type ApiErrorKind } from '@kn/sdk';
import {
  Badge,
  Button,
  Checkbox,
  cn,
  Icon,
  Skeleton,
  Surface,
  Table,
  TableCell,
  TableHead,
  TableHeaderCell,
  TableRow,
  TableBody as TableRows,
  useT,
} from '@kn/ui';
import { type MouseEvent, type ReactNode, useState } from 'react';
import { BlockError } from '../BlockError.tsx';
import { RouteLink } from '../context.tsx';
import { MoveMenu } from '../move/Move.tsx';
import { type Drop, useDrag } from '../move/useDrag.tsx';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';
import { DisplayValue } from './DisplayValue.tsx';
import { Pagination } from './Pagination.tsx';
import { groupTestId, SortableHeader, STICKY_CELL, STICKY_HEADER } from './RecordTable.tsx';
import { SelectAllCell, type Selection, useSelectionGrid } from './Selection.tsx';

type Dispatch = ViewComponentProps['dispatch'];
type Body = NonNullable<RenderModelRecordList['body']>;
type Row = NonNullable<RenderModelRecordList['rows']>[number];
type Column = {
  readonly field: string;
  readonly label: string;
  readonly sortable: boolean;
  readonly sort: 'asc' | 'desc' | null;
  readonly sortLevel?: number | null;
};
type Group = NonNullable<Extract<Body, { kind: 'table' }>['groups']>[number];
type SplitRow = Extract<Body, { kind: 'split' }>['cards'][number];

/** A model's failed read as the client's error, so `BlockError` draws it as it draws a read's. */
export function apiErrorOf(error: RenderModelRecordListError | null | undefined): ApiError {
  const status = typeof error?.status === 'number' ? error.status : null;
  const kind: ApiErrorKind = error?.kind ?? (status === null ? 'network' : 'http');
  return new ApiError({
    kind,
    status,
    errors:
      error?.code === undefined && error?.detail === undefined
        ? []
        : [
            {
              ...(error.code == null ? {} : { code: error.code }),
              ...(error.detail == null ? {} : { detail: error.detail }),
            },
          ],
    requestId: error?.requestId ?? null,
  });
}

/** A lane's test id, as `KanbanBoard`'s. */
function laneTestId(key: string | null): string {
  return `kanban-lane-${key ?? '—'}`;
}

export interface Pager {
  readonly pagination: NonNullable<RenderModelRecordList['pagination']>;
  /** The list's heading, naming the `nav`. */
  readonly list: string;
  readonly dispatch: Dispatch;
}

/** A destination, or its text alone when the core has none. */
function Destination({
  link,
  className,
  children,
}: {
  readonly link: RenderModelRecordListLink | null;
  readonly className: string;
  readonly children: ReactNode;
}): ReactNode {
  if (link === null) return <span className={className}>{children}</span>;
  return (
    <RouteLink route={link.route} params={link.params} className={className}>
      {children}
    </RouteLink>
  );
}

function Pages({ pager }: { readonly pager: Pager | undefined }): ReactNode {
  if (pager === undefined) return null;
  const { pagination, dispatch } = pager;
  const page = pagination.page ?? 1;
  return (
    <Pagination
      page={page}
      pages={pagination.pages ?? 1}
      count={pagination.total ?? 0}
      clampedSize={pagination.clampedSize}
      onPage={(number) => dispatch('page', { number })}
      {...(pagination.sizes === undefined
        ? {}
        : {
            sizes: pagination.sizes,
            ...(pagination.size == null ? {} : { size: pagination.size }),
            onSize: (size: number) => dispatch('pageSize', { size }),
          })}
      list={pager.list}
    />
  );
}

/** The groups the user closed: drawing, not the list's state. */
function useCollapsed(): { readonly closed: (group: Group) => boolean; readonly toggle: (group: Group) => void } {
  const [collapsed, setCollapsed] = useState<ReadonlySet<string>>(() => new Set());
  return {
    closed: (group) => collapsed.has(group.key ?? ''),
    toggle: (group) =>
      setCollapsed((current) => {
        const next = new Set(current);
        if (!next.delete(group.key ?? '')) next.add(group.key ?? '');
        return next;
      }),
  };
}

/** A group's header: its label, true count and totals, and the button that closes it. */
function GroupToggle({
  group,
  closed,
  onToggle,
}: {
  readonly group: Group;
  readonly closed: boolean;
  readonly onToggle: () => void;
}): ReactNode {
  const t = useT();
  return (
    <button
      type="button"
      data-testid={groupTestId(group.key)}
      aria-expanded={!closed}
      onClick={onToggle}
      className="inline-flex items-center gap-2 rounded-sm font-medium text-fg text-sm"
    >
      <Icon name={closed ? 'chevron-right' : 'chevron-down'} className="size-3.5" />
      <span>{group.label}</span>
      {group.count === null ? null : <Badge>{t('blocks.list.groupCount', { count: group.count })}</Badge>}
      {(group.sums ?? []).map((sum) => (
        <span key={sum.label} className="text-muted-fg text-xs">
          {t('blocks.list.groupSum', { field: sum.label, sum: sum.value })}
        </span>
      ))}
    </button>
  );
}

export interface TableBodyProps {
  readonly label: string;
  readonly columns: readonly Column[];
  readonly rows: readonly Row[];
  readonly actionsLabel?: string | undefined;
  readonly fetching: boolean;
  /** Numbered badges for the sort levels, and Shift for a further level (views). */
  readonly numbered: boolean;
  readonly groups?: readonly Group[] | undefined;
  readonly groupNotice?: string | undefined;
  readonly pager: Pager | undefined;
  /** With `selectable` (kn-dev spec p8/26): the selection column of a multi-select grid. */
  readonly selection?: Selection | undefined;
  readonly dispatch: Dispatch;
}

/** The table and its pages: `RecordTable`'s markup. */
export function TableBody({
  label,
  columns,
  rows,
  actionsLabel,
  fetching,
  numbered,
  groups,
  groupNotice,
  pager,
  selection,
  dispatch,
}: TableBodyProps): ReactNode {
  const grid = useSelectionGrid(selection, dispatch);
  const choosing = selection !== undefined;
  const { closed: isClosed, toggle } = useCollapsed();
  const hasActions = actionsLabel !== undefined;
  const width = columns.length + (hasActions ? 1 : 0) + (choosing ? 1 : 0);
  const levels = columns.filter((column) => column.sortLevel != null).length;
  const byKey = new Map(rows.map((row) => [row.key, row] as const));
  let index = -1;
  const draw = (row: Row): ReactNode => {
    index += 1;
    const at = index;
    function open(event: MouseEvent<HTMLTableRowElement>): void {
      if ((event.target as Element).closest('a, button, input, select, textarea') !== null) return;
      dispatch('open', { key: row.key });
    }
    return (
      // The first cell's link is the keyboard path to the record; the row click is a mouse shortcut.
      <TableRow
        key={row.key}
        testId={`row-${at}`}
        className="cursor-pointer"
        onClick={open}
        data-row-key={choosing ? row.key : undefined}
        data-record-key={row.selected === undefined ? undefined : row.key}
        {...(row.selected === undefined ? {} : { 'aria-selected': row.selected })}
      >
        {selection === undefined ? null : (
          <TableCell className={cn('w-10', STICKY_CELL)} onClick={(event) => event.stopPropagation()}>
            <Checkbox
              testId={`select-row-${at}`}
              data-select-row=""
              aria-label={`${selection.rowLabel} ${row.title ?? ''}`.trim()}
              checked={row.selected === true}
              onClick={(event) => grid.toggle(row.key, event)}
              onCheckedChange={() => dispatch('select', { key: row.key })}
            />
          </TableCell>
        )}
        {row.cells.map((cell, column) => {
          const picks = row.selected !== undefined && !choosing;
          const value = (
            <DisplayValue
              value={cell}
              interactive={!(column === 0 && picks)}
              className="inline-block max-w-80 truncate whitespace-nowrap align-middle"
            />
          );
          // With `selectState` (kn-dev spec p2/45 R38) the first cell's button is the keyboard path to choose.
          const shown =
            column === 0 && picks ? (
              <button
                type="button"
                aria-pressed={row.selected}
                className="font-medium text-primary underline-offset-4 hover:underline"
                onClick={() => dispatch('open', { key: row.key })}
              >
                {value}
              </button>
            ) : (
              value
            );
          return (
            <TableCell
              key={columns[column]?.field ?? column}
              className={column === 0 ? (choosing ? STICKY_CELL.replace('left-0', 'left-10') : STICKY_CELL) : undefined}
              data-numeric={cell.numeric === true ? true : undefined}
              title={cell.empty === true || cell.unavailable !== undefined ? undefined : cell.text}
            >
              {column === 0 && row.link !== null ? (
                <RouteLink
                  route={row.link.route}
                  params={row.link.params}
                  className="font-medium text-primary underline-offset-4 hover:underline"
                >
                  {shown}
                </RouteLink>
              ) : (
                shown
              )}
            </TableCell>
          );
        })}
        {hasActions ? (
          <TableCell className="whitespace-nowrap py-0 text-right">
            {row.edit === undefined ? null : (
              <Button asChild variant="ghost" size="icon" testId={`edit-button-${at}`}>
                <RouteLink route={row.edit.link.route} params={row.edit.link.params} aria-label={row.edit.label}>
                  <Icon name="pencil" />
                </RouteLink>
              </Button>
            )}
            {row.delete === undefined ? null : (
              <Button
                variant="ghost"
                size="icon"
                testId={`delete-button-${at}`}
                aria-label={row.delete.label}
                onClick={() => dispatch('delete', { key: row.key })}
              >
                <Icon name="trash" />
              </Button>
            )}
          </TableCell>
        ) : null}
      </TableRow>
    );
  };
  return (
    <div aria-busy={fetching ? 'true' : undefined} className="flex flex-col gap-2">
      <div className="min-w-0">
        {groupNotice === undefined ? null : (
          <p data-testid="group-totals-unavailable" className="m-0 mb-1 text-muted-fg text-sm">
            {groupNotice}
          </p>
        )}
        <Table
          testId="data-table"
          aria-label={label}
          className="min-w-[48rem]"
          {...(choosing ? { role: 'grid', 'aria-multiselectable': true, onKeyDown: grid.onKeyDown } : {})}
        >
          <TableHead>
            <tr>
              {selection === undefined ? null : (
                <TableHeaderCell className={cn('w-10', STICKY_HEADER)}>
                  <SelectAllCell selection={selection} dispatch={dispatch} />
                </TableHeaderCell>
              )}
              {columns.map((column, at) => {
                const sticky =
                  at === 0 ? (choosing ? STICKY_HEADER.replace('left-0', 'left-10') : STICKY_HEADER) : undefined;
                if (!column.sortable) {
                  return (
                    <TableHeaderCell key={column.field} testId={`header-${column.field}`} className={sticky}>
                      {column.label}
                    </TableHeaderCell>
                  );
                }
                const level = column.sortLevel ?? (column.sort === null ? null : 1);
                return (
                  <SortableHeader
                    key={column.field}
                    field={column.field}
                    label={column.label}
                    className={sticky}
                    direction={column.sort ?? undefined}
                    first={level === 1}
                    badge={numbered && levels > 1 && level !== null ? level : null}
                    onSort={(field, add) => dispatch('sort', numbered ? { field, add } : { field })}
                  />
                );
              })}
              {hasActions ? (
                <TableHeaderCell>
                  <span className="sr-only">{actionsLabel}</span>
                </TableHeaderCell>
              ) : null}
            </tr>
          </TableHead>
          <TableRows>
            {groups === undefined
              ? rows.map(draw)
              : groups.map((group) => {
                  const id = group.key ?? '';
                  const closed = isClosed(group);
                  return [
                    <tr key={`group:${id}`} className="bg-muted/60">
                      <td colSpan={width} className={cn('border-border border-b px-3 py-1')}>
                        <GroupToggle group={group} closed={closed} onToggle={() => toggle(group)} />
                      </td>
                    </tr>,
                    ...(closed
                      ? []
                      : group.rows.flatMap((key) => {
                          const row = byKey.get(key);
                          return row === undefined ? [] : [draw(row)];
                        })),
                  ];
                })}
          </TableRows>
        </Table>
      </div>
      <Pages pager={pager} />
    </div>
  );
}

/**
 * The split list's rows (kn-dev spec p8/36 R23, R24): one button a row, two lines, the chosen one
 * pressed. `open {key}` puts the record in the pane beside the list.
 */
export function SplitBody({
  body,
  pager,
  dispatch,
}: {
  readonly body: Extract<Body, { kind: 'split' }>;
  readonly pager: Pager | undefined;
  readonly dispatch: Dispatch;
}): ReactNode {
  const { closed, toggle } = useCollapsed();
  const places = new Map(body.cards.map((row, index) => [row.key, { row, index }] as const));
  const draw = ({ row, index }: { readonly row: SplitRow; readonly index: number }): ReactNode => (
    <li key={row.key} data-record-key={row.key} className="border-border border-b last:border-b-0">
      <button
        type="button"
        data-testid={`split-row-${index}`}
        aria-pressed={row.selected}
        onClick={() => dispatch('open', { key: row.key })}
        className={cn(
          'flex min-h-11 w-full flex-col gap-0.5 border-transparent border-s-2 px-3 py-2 text-start hover:bg-muted/60',
          row.selected && 'border-primary bg-primary/10 hover:bg-primary/10',
        )}
      >
        <span className="flex w-full items-center justify-between gap-2">
          <span className="min-w-0 truncate font-medium text-fg text-sm">{row.title}</span>
          {row.badge === undefined ? null : (
            <span data-testid={`split-row-badge-${index}`} className="shrink-0">
              <DisplayValue value={row.badge} interactive={false} />
            </span>
          )}
        </span>
        {row.fields.length === 0 ? null : (
          <span className="flex w-full min-w-0 gap-3 text-muted-fg text-xs">
            {row.fields.map((field) => (
              <span key={field.label} title={field.label} className="min-w-0 truncate">
                <span className="sr-only">{field.label} </span>
                <DisplayValue value={field.value} interactive={false} />
              </span>
            ))}
          </span>
        )}
      </button>
    </li>
  );
  const rows = 'm-0 flex list-none flex-col rounded-md border border-border bg-surface p-0';
  return (
    <div
      data-testid="split-list"
      aria-busy={body.fetching ? 'true' : undefined}
      className="flex min-w-0 flex-col gap-2"
    >
      {body.groupNotice === undefined ? null : (
        <p data-testid="group-totals-unavailable" className="m-0 text-muted-fg text-sm">
          {body.groupNotice}
        </p>
      )}
      {body.groups === undefined ? (
        <ul aria-label={body.label} className={rows}>
          {[...places.values()].map(draw)}
        </ul>
      ) : (
        body.groups.map((group) => (
          <div key={group.key ?? ''} className="flex flex-col gap-1">
            <GroupToggle group={group} closed={closed(group)} onToggle={() => toggle(group)} />
            {closed(group) ? null : (
              <ul aria-label={group.label} className={rows}>
                {group.rows.flatMap((key) => {
                  const place = places.get(key);
                  return place === undefined ? [] : [draw(place)];
                })}
              </ul>
            )}
          </div>
        ))
      )}
      <Pages pager={pager} />
    </div>
  );
}

function CardFields({ card }: { readonly card: RenderModelRecordListCard }): ReactNode {
  return card.fields.map((field) => (
    <div key={field.label} className="flex gap-1 text-muted-fg text-xs">
      <span>{field.label}</span>
      <DisplayValue value={field.value} />
    </div>
  ));
}

/** The drop target of a pointer, when it is one of `root`'s. */
function dropTarget(drop: Drop, attribute: string): string | null {
  const target = drop.target?.closest(`[${attribute}]`);
  // Another block of the page is not a target.
  if (target == null || !drop.source.closest('[data-drop-root]')?.contains(target)) return null;
  return target.getAttribute(attribute);
}

/** The board (`KanbanBoard`'s markup): a lane per value, `move {key, to: {lane}}` by drag or menu. */
export function KanbanBody({
  body,
  moveLabel,
  drag,
  pager,
  dispatch,
}: {
  readonly body: Extract<Body, { kind: 'kanban' }>;
  readonly moveLabel: string | undefined;
  /** False at compact (kn-dev spec p8/31 R21). */
  readonly drag: boolean;
  readonly pager: Pager | undefined;
  readonly dispatch: Dispatch;
}): ReactNode {
  const t = useT();
  const move = (key: string, lane: string | null): void => dispatch('move', { key, to: { lane } });
  const draggable = useDrag((drop) => {
    const index = dropTarget(drop, 'data-drop-lane');
    const lane = index === null ? undefined : body.lanes[Number(index)];
    if (lane === undefined || lane.cards.some((card) => card.key === drop.key)) return;
    move(drop.key, lane.key);
  });
  return (
    <div aria-busy={body.fetching ? 'true' : undefined} className="flex flex-col gap-2">
      <div data-testid="kanban-board" data-drop-root="" className="flex gap-3 overflow-x-auto pb-2">
        {body.lanes.map((lane, index) => (
          <section
            key={lane.key ?? ''}
            data-testid={laneTestId(lane.key)}
            data-drop-lane={index}
            aria-label={lane.label}
            className="flex w-72 shrink-0 flex-col gap-2 rounded-md border border-border bg-muted/40 p-2"
          >
            <h2 className="m-0 flex items-center justify-between gap-2 font-medium text-sm">
              <span>{lane.label}</span>
              {lane.count === null ? null : <Badge>{String(lane.count)}</Badge>}
            </h2>
            <ul className="m-0 flex list-none flex-col gap-2 p-0">
              {lane.cards.map((card) => {
                const movable = body.canMove && card.movable;
                return (
                  <li
                    key={card.key}
                    data-testid={`kanban-card-${card.key}`}
                    aria-busy={card.busy === true ? 'true' : undefined}
                    className={card.busy === true ? 'opacity-60' : undefined}
                    {...(movable && drag && card.busy !== true ? draggable(card.key) : {})}
                  >
                    <Surface className="flex flex-col gap-1 p-2">
                      <div className="flex items-start justify-between gap-2">
                        <Destination
                          link={card.link}
                          className="font-medium text-primary text-sm underline-offset-4 hover:underline"
                        >
                          {card.title}
                        </Destination>
                        {movable ? (
                          <MoveMenu
                            itemKey={card.key}
                            testId={`kanban-move-${card.key}`}
                            label={t('blocks.kanban.move', { name: card.title })}
                            items={[
                              ...body.lanes
                                .filter((target) => target.key !== lane.key)
                                .map((target) => ({
                                  key: `lane:${target.key ?? ''}`,
                                  label: target.label,
                                  onSelect: () => move(card.key, target.key),
                                })),
                              ...(moveLabel === undefined
                                ? []
                                : [
                                    {
                                      key: 'dialog',
                                      label: moveLabel,
                                      onSelect: () => dispatch('moveOpen', { key: card.key }),
                                    },
                                  ]),
                            ]}
                          />
                        ) : null}
                      </div>
                      <CardFields card={card} />
                    </Surface>
                  </li>
                );
              })}
            </ul>
          </section>
        ))}
      </div>
      <Pages pager={pager} />
    </div>
  );
}

/** The gallery (`GalleryGrid`'s markup): only an `https://` image the core passed, else the initial. */
export function GalleryBody({
  body,
  pager,
}: {
  readonly body: Extract<Body, { kind: 'gallery' }>;
  readonly pager: Pager | undefined;
}): ReactNode {
  const [failed, setFailed] = useState<ReadonlySet<string>>(() => new Set());
  return (
    <div aria-busy={body.fetching ? 'true' : undefined} className="flex flex-col gap-2">
      <ul
        data-testid="gallery-grid"
        aria-label={body.label}
        className="m-0 grid list-none grid-cols-[repeat(auto-fill,minmax(14rem,1fr))] gap-3 p-0"
      >
        {body.cards.map((card) => {
          const image = card.image != null && !failed.has(card.key) ? card.image : null;
          return (
            <li
              key={card.key}
              data-testid={`gallery-card-${card.key}`}
              data-record-key={card.selected === undefined ? undefined : card.key}
            >
              <Surface className="flex h-full flex-col overflow-hidden p-0">
                {image === null ? (
                  <div
                    data-testid={`gallery-placeholder-${card.key}`}
                    aria-hidden
                    className="flex aspect-video items-center justify-center bg-muted font-semibold text-3xl text-muted-fg"
                  >
                    {Array.from(card.title)[0]?.toUpperCase() ?? ''}
                  </div>
                ) : (
                  <img
                    src={image}
                    alt=""
                    loading="lazy"
                    referrerPolicy="no-referrer"
                    className="aspect-video w-full object-cover"
                    onError={() => setFailed((current) => new Set(current).add(card.key))}
                  />
                )}
                <div className="flex flex-col gap-1 p-3">
                  <Destination link={card.link} className="font-medium text-primary underline-offset-4 hover:underline">
                    {card.title}
                  </Destination>
                  <dl className="m-0 grid grid-cols-[auto_1fr] gap-x-2 gap-y-0.5 text-xs">
                    {card.fields.map((field) => (
                      <div key={field.label} className="contents">
                        <dt className="text-muted-fg">{field.label}</dt>
                        <dd className="m-0 min-w-0 truncate">
                          <DisplayValue value={field.value} />
                        </dd>
                      </div>
                    ))}
                  </dl>
                </div>
              </Surface>
            </li>
          );
        })}
      </ul>
      <Pages pager={pager} />
    </div>
  );
}

/**
 * The month (`CalendarMonth`'s markup): `calendarStep {by}`, `calendarToday`, `calendarDay {day}`,
 * and `move {key, to: {day}}` by drag.
 */
export function CalendarBody({
  body,
  moveLabel,
  drag,
  dispatch,
}: {
  readonly body: Extract<Body, { kind: 'calendar' }>;
  readonly moveLabel: string | undefined;
  readonly drag: boolean;
  readonly dispatch: Dispatch;
}): ReactNode {
  const t = useT();
  const draggable = useDrag((drop) => {
    const day = dropTarget(drop, 'data-drop-day');
    if (day === null || day === drop.source.closest('[data-drop-day]')?.getAttribute('data-drop-day')) return;
    dispatch('move', { key: drop.key, to: { day } });
  });
  const title = body.title ?? '';
  return (
    <div className="flex flex-col gap-2">
      <div className="flex flex-wrap items-center gap-2">
        <Button
          variant="secondary"
          size="icon"
          testId="calendar-prev"
          aria-label={t('blocks.calendar.previous')}
          onClick={() => dispatch('calendarStep', { by: -1 })}
        >
          <Icon name="chevron-left" />
        </Button>
        <Button variant="secondary" size="sm" testId="calendar-today" onClick={() => dispatch('calendarToday')}>
          {t('blocks.calendar.today')}
        </Button>
        <Button
          variant="secondary"
          size="icon"
          testId="calendar-next"
          aria-label={t('blocks.calendar.next')}
          onClick={() => dispatch('calendarStep', { by: 1 })}
        >
          <Icon name="chevron-right" />
        </Button>
        <h2 aria-live="polite" className="m-0 font-medium text-base">
          {title}
        </h2>
      </div>
      {body.status === 'error' ? (
        <BlockError error={apiErrorOf(body.error)} onRetry={() => dispatch('retryList')} what="collection" />
      ) : body.status === 'loading' ? (
        <Skeleton className="h-96 w-full" />
      ) : (
        <>
          {body.truncated === null ? null : (
            <p data-testid="calendar-truncated" className="m-0 text-muted-fg text-sm">
              {body.truncated}
            </p>
          )}
          <table
            data-testid="calendar-grid"
            data-drop-root=""
            aria-label={title}
            className="w-full table-fixed border-collapse text-sm"
          >
            <thead>
              <tr>
                {body.weekdays.map((weekday) => (
                  <th key={weekday} scope="col" className="p-1 font-medium text-muted-fg text-xs">
                    {weekday}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {body.weeks.map((week) => (
                <tr key={week[0]?.day ?? ''}>
                  {week.map((day) => (
                    <td
                      key={day.day}
                      data-testid={`calendar-day-${day.day}`}
                      data-drop-day={day.day}
                      aria-label={day.label}
                      aria-current={day.today ? 'date' : undefined}
                      className={`h-24 border border-border p-1 align-top ${day.inMonth ? '' : 'bg-muted/40 text-muted-fg'}`}
                    >
                      <span className="text-xs tabular-nums">{String(day.number)}</span>
                      <ul className="m-0 flex list-none flex-col gap-0.5 p-0">
                        {day.entries.map((entry) => (
                          <li
                            key={entry.key}
                            data-testid={`calendar-entry-${entry.key}`}
                            aria-busy={entry.busy === true ? 'true' : undefined}
                            className={cn('flex flex-wrap items-center', entry.busy === true && 'opacity-60')}
                            {...(entry.movable && drag && entry.busy !== true ? draggable(entry.key) : {})}
                          >
                            <Destination
                              link={entry.link}
                              className={cn(
                                'block min-w-0 flex-1 truncate rounded-sm bg-primary/10 px-1 text-primary text-xs',
                                entry.movable && 'min-h-11 min-w-11 content-center',
                              )}
                            >
                              {entry.title}
                            </Destination>
                            {entry.movable && moveLabel !== undefined ? (
                              <MoveMenu
                                itemKey={entry.key}
                                testId={`calendar-move-${entry.key}`}
                                label={t('blocks.move.title', { name: entry.title })}
                                items={[
                                  {
                                    key: 'dialog',
                                    label: moveLabel,
                                    onSelect: () => dispatch('moveOpen', { key: entry.key }),
                                  },
                                ]}
                              />
                            ) : null}
                          </li>
                        ))}
                      </ul>
                      {day.more === null ? null : (
                        <button
                          type="button"
                          onClick={() => dispatch('calendarDay', { day: day.day })}
                          className="text-muted-fg text-xs underline-offset-4 hover:underline"
                        >
                          {day.more}
                        </button>
                      )}
                    </td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </>
      )}
    </div>
  );
}
