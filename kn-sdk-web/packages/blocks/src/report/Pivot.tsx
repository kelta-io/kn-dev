/**
 * `kn.pivot`, the web renderer (kn-dev spec p11/02 R37, R38): a report's grouped dataset from the
 * core's model (`render-models/kn.pivot.v1`), every text and shade already decided. A wide page
 * draws an ARIA grid with its head and its first row keys in view; past 200 rows only those in
 * view are in the DOM. A narrow page draws the model's outline. This maps keys to cells and a cell
 * to `drill {row, column}`, nothing more.
 */
import type { RenderModelPivot, RenderModelPivotCell, RenderModelPivotChange, RenderModelPivotRow } from '@kn/protocol';
import { cn, ErrorMessage, Icon, Skeleton, useT } from '@kn/ui';
import { type CSSProperties, type KeyboardEvent, type ReactNode, useLayoutEffect, useRef, useState } from 'react';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';

type Ready = Extract<RenderModelPivot, { data: 'ready' }>;
type Dispatch = ViewComponentProps['dispatch'];

/** Past this many rows only those in view are drawn (R37). */
const ALL_ROWS = 200;
/** A row's height in pixels: fixed, so the rows out of view are one spacer's height. */
const ROW = 36;
/** Rows drawn above and below those in view. */
const OVERSCAN = 8;
/** The viewport's height before the browser has laid it out. */
const FIRST_VIEW = 720;
/** A row key's column, in rem; the first two stay in view. */
const HEAD_REM = 10;
const HELD = 2;

const CHANGE_TONE = { positive: 'text-success', negative: 'text-danger', neutral: 'text-muted-fg' } as const;
const SHADE = { size: 'primary', up: 'success', down: 'danger' } as const;

export function Change({
  change,
  plain = false,
}: {
  readonly change: RenderModelPivotChange;
  /** On a shaded cell the change takes the text's own color: a tone on a tint could be too faint. */
  readonly plain?: boolean;
}): ReactNode {
  return (
    <span data-trend={change.trend} className={cn('text-xs', plain ? 'text-fg' : CHANGE_TONE[change.tone])}>
      {change.text}
    </span>
  );
}

/** A cell's shade: five steps of one color over the surface. It repeats the figure, never replaces it. */
function shadeStyle(cell: RenderModelPivotCell | null): CSSProperties | undefined {
  if (cell?.shade === undefined) return undefined;
  const color = SHADE[cell.shade.hue];
  return {
    backgroundColor: `color-mix(in srgb, var(--kn-color-${color}) ${cell.shade.step * 6}%, var(--kn-color-surface))`,
  };
}

/** A row key's cell stays at the start while the figures scroll. */
function held(index: number): CSSProperties {
  const size: CSSProperties = { width: `${HEAD_REM}rem`, minWidth: `${HEAD_REM}rem`, maxWidth: `${HEAD_REM}rem` };
  return index < HELD ? { ...size, position: 'sticky', insetInlineStart: `${index * HEAD_REM}rem`, zIndex: 1 } : size;
}

/** Whether `row` repeats the text above it in head `index`: said for a reader, dimmed for the eye. */
function repeats(row: RenderModelPivotRow, above: RenderModelPivotRow | undefined, index: number): boolean {
  if (above === undefined || row.kind !== 'group' || above.kind !== 'group' || index === row.heads.length - 1) {
    return false;
  }
  return row.heads.slice(0, index + 1).every((text, at) => text === above.heads[at]);
}

interface Place {
  readonly row: number;
  readonly column: number;
}

/** Where a key takes the active cell, or `null` for a key that moves nothing; the caller clamps. */
function movedTo(event: KeyboardEvent, at: Place, last: Place, page: number): Place | null {
  switch (event.key) {
    case 'ArrowUp':
      return { ...at, row: at.row - 1 };
    case 'ArrowDown':
      return { ...at, row: at.row + 1 };
    case 'ArrowLeft':
      return { ...at, column: at.column - 1 };
    case 'ArrowRight':
      return { ...at, column: at.column + 1 };
    case 'Home':
      return { row: event.ctrlKey ? 0 : at.row, column: 0 };
    case 'End':
      return { row: event.ctrlKey ? last.row : at.row, column: last.column };
    case 'PageUp':
      return { ...at, row: at.row - page };
    case 'PageDown':
      return { ...at, row: at.row + page };
    default:
      return null;
  }
}

function Grid({ model, dispatch }: { readonly model: Ready; readonly dispatch: Dispatch }): ReactNode {
  const frame = useRef<HTMLElement>(null);
  const [active, setActive] = useState({ row: 0, column: 0 });
  const [scroll, setScroll] = useState(0);
  const moved = useRef(false);
  const count = model.rows.length;
  const columns = model.columns.length;
  const row = Math.min(active.row, count - 1);
  const column = Math.min(active.column, columns - 1);
  const view = frame.current?.clientHeight || FIRST_VIEW;
  const windowed = count > ALL_ROWS;
  const from = windowed ? Math.max(0, Math.floor(scroll / ROW) - OVERSCAN) : 0;
  const to = windowed ? Math.min(count, Math.ceil((scroll + view) / ROW) + OVERSCAN) : count;
  const depth = model.head.length;
  // The grid keeps one tab stop also when the reader scrolled its cell out of what is drawn.
  const stop = row >= from && row < to ? row : Math.min(from + OVERSCAN, to - 1);

  useLayoutEffect(() => {
    if (!moved.current) return;
    moved.current = false;
    frame.current?.querySelector<HTMLElement>(`[data-row="${row}"][data-column="${column}"]`)?.focus();
  }, [row, column]);

  const go = (nextRow: number, nextColumn: number): void => {
    const target = {
      row: Math.max(0, Math.min(count - 1, nextRow)),
      column: Math.max(0, Math.min(columns - 1, nextColumn)),
    };
    const element = frame.current;
    if (element !== null && windowed) {
      // The row must be drawn before it can take focus, so the window moves in the same render.
      const room = view - (depth + 1) * ROW;
      const top = target.row * ROW;
      const next = top < element.scrollTop ? top : top > element.scrollTop + room ? top - room : element.scrollTop;
      if (next !== element.scrollTop) element.scrollTop = next;
      setScroll(next);
    }
    moved.current = target.row !== row || target.column !== column;
    setActive(target);
  };

  const onKeyDown = (event: KeyboardEvent): void => {
    if (event.altKey || event.metaKey) return;
    const page = Math.max(1, Math.floor(view / ROW) - depth - 1);
    const next = movedTo(event, { row, column }, { row: count - 1, column: columns - 1 }, page);
    if (next !== null) go(next.row, next.column);
    else if (event.key === 'Enter') drill(row, column);
    else return;
    event.preventDefault();
  };

  const drill = (at: number, index: number): void => {
    const key = model.rows[at]?.key;
    if (key !== undefined && model.rows[at]?.cells[index]?.drill === true) {
      dispatch('drill', { row: key, column: index });
    }
  };

  const spacer = (height: number): ReactNode =>
    height <= 0 ? null : (
      // biome-ignore lint/a11y/noAriaHiddenOnFocusable: an empty row that holds the height of the rows not drawn; nothing in it takes focus
      <tr aria-hidden="true" style={{ height }}>
        <td colSpan={model.rowHeads.length + columns} />
      </tr>
    );

  return (
    <section
      ref={frame}
      aria-label={model.label}
      onScroll={(event) => setScroll(event.currentTarget.scrollTop)}
      className="max-h-[min(70vh,48rem)] w-full overflow-auto rounded-lg border border-border bg-surface"
    >
      <table
        // biome-ignore lint/a11y/noNoninteractiveElementToInteractiveRole: the WAI-ARIA grid pattern on a table, so its headers name each cell
        role="grid"
        data-testid="kn-pivot-grid"
        aria-label={model.label}
        aria-readonly="true"
        aria-rowcount={count + depth}
        aria-colcount={model.rowHeads.length + columns}
        onKeyDown={onKeyDown}
        className="border-separate border-spacing-0 text-sm tabular-nums"
      >
        <thead className="sticky top-0 z-10 bg-muted">
          {model.head.map((cells, level) => (
            // biome-ignore lint/suspicious/noArrayIndexKey: a head row is its place
            <tr key={level} aria-rowindex={level + 1} style={{ height: ROW }}>
              {level === 0
                ? model.rowHeads.map((text, index) => (
                    <th
                      // biome-ignore lint/suspicious/noArrayIndexKey: a row key is its place
                      key={index}
                      scope="col"
                      rowSpan={depth}
                      style={held(index)}
                      className="truncate border-border border-b bg-muted px-3 text-start align-bottom font-medium text-muted-fg text-xs"
                    >
                      {text}
                    </th>
                  ))
                : null}
              {cells.map((cell, index) => (
                <th
                  // biome-ignore lint/suspicious/noArrayIndexKey: a head cell is its place
                  key={index}
                  scope={cell.span > 1 ? 'colgroup' : 'col'}
                  colSpan={cell.span}
                  rowSpan={cell.depth}
                  className="whitespace-nowrap border-border border-b px-3 text-end align-bottom font-medium text-muted-fg text-xs"
                >
                  {cell.text}
                </th>
              ))}
            </tr>
          ))}
        </thead>
        <tbody>
          {spacer(from * ROW)}
          {model.rows.slice(from, to).map((entry, offset) => {
            const at = from + offset;
            const strong = entry.kind === 'total' || entry.kind === 'subtotal';
            const ground = entry.kind === 'total' ? 'bg-accent' : entry.kind === 'subtotal' ? 'bg-muted' : 'bg-surface';
            return (
              <tr key={entry.key} data-kind={entry.kind} aria-rowindex={depth + at + 1} style={{ height: ROW }}>
                {entry.heads.map((text, index) => (
                  <th
                    // biome-ignore lint/suspicious/noArrayIndexKey: a row key is its place
                    key={index}
                    scope="row"
                    title={text === '' ? undefined : text}
                    style={held(index)}
                    className={cn(
                      'truncate border-accent border-b px-3 text-start',
                      ground,
                      strong ? 'font-semibold' : 'font-normal',
                      repeats(entry, model.rows[at - 1], index) ? 'text-muted-fg' : 'text-fg',
                    )}
                  >
                    {text}
                  </th>
                ))}
                {entry.cells.map((cell, index) => (
                  // biome-ignore lint/a11y/useKeyWithClickEvents: the grid's own key handler opens the active cell
                  <td
                    // biome-ignore lint/suspicious/noArrayIndexKey: a figure's column is its place
                    key={index}
                    data-testid="kn-pivot-cell"
                    data-row={at}
                    data-column={index}
                    data-hue={cell?.shade?.hue}
                    data-step={cell?.shade?.step}
                    tabIndex={at === stop && index === column ? 0 : -1}
                    title={cell?.previous}
                    style={shadeStyle(cell)}
                    onFocus={() => {
                      if (at !== row || index !== column) setActive({ row: at, column: index });
                    }}
                    onClick={() => drill(at, index)}
                    className={cn(
                      'whitespace-nowrap border-accent border-b px-3 text-end text-fg outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset',
                      cell?.shade === undefined && ground,
                      strong && 'font-semibold',
                      cell?.drill === true && 'cursor-pointer hover:underline',
                    )}
                  >
                    {cell === null ? null : (
                      <>
                        {cell.text}
                        {cell.change === undefined ? null : (
                          <>
                            {' '}
                            <Change change={cell.change} plain={cell.shade !== undefined} />
                          </>
                        )}
                      </>
                    )}
                  </td>
                ))}
              </tr>
            );
          })}
          {spacer((count - to) * ROW)}
        </tbody>
      </table>
    </section>
  );
}

type Entry = Ready['outline'][number];

/** One value of an outline row, under its name when the table has several. */
function Figure({
  entry,
  figure,
  dispatch,
}: {
  readonly entry: Entry;
  readonly figure: Entry['figures'][number];
  readonly dispatch: Dispatch;
}): ReactNode {
  const t = useT();
  const { label, text, change, column } = figure;
  // The spaces keep the words apart where the text is read without the layout, so it is part of the button's name.
  const shown = (
    <>
      {label === null ? null : <span className="font-normal text-muted-fg text-xs">{label}</span>}{' '}
      <span className="font-medium">{text}</span> {change === null ? null : <Change change={change} />}
    </>
  );
  // Under names the figures of a row stand on one line, whether or not one has a change.
  const look = cn('flex flex-col items-end text-end tabular-nums', label === null && 'justify-center');
  if (!figure.drill) return <span className={look}>{shown}</span>;
  return (
    <button
      type="button"
      data-testid="kn-pivot-cell"
      data-row={entry.key}
      data-column={column}
      aria-label={t('blocks.report.figure', {
        name: label === null ? entry.label : `${entry.label}, ${label}`,
        value: change === null ? text : `${text} ${change.text}`,
      })}
      className={cn(look, 'min-h-11 underline-offset-2 hover:underline')}
      onClick={() => dispatch('drill', { row: entry.key, column })}
    >
      {shown}
    </button>
  );
}

/** A narrow page (R38): the outer rows with every value; a row opens the next level. */
function Outline({ model, dispatch }: { readonly model: Ready; readonly dispatch: Dispatch }): ReactNode {
  return (
    <ul
      data-testid="kn-pivot-outline"
      aria-label={model.label}
      className="m-0 flex list-none flex-col rounded-lg border border-border bg-surface p-0"
    >
      {model.outline.map((entry) => (
        <li
          key={entry.key}
          data-kind={entry.kind}
          data-level={entry.level}
          className={cn(
            'flex min-h-11 items-center justify-between gap-3 border-accent border-b px-3 py-1.5 text-sm last:border-b-0',
            entry.kind === 'total' && 'bg-accent font-semibold',
          )}
          style={{ paddingInlineStart: `${0.75 + entry.level}rem` }}
        >
          {entry.expandable ? (
            <button
              type="button"
              data-testid="kn-pivot-toggle"
              data-row={entry.key}
              aria-expanded={entry.open}
              className="flex min-h-11 min-w-0 flex-1 items-center gap-1 text-start"
              onClick={() => dispatch('toggle', { row: entry.key })}
            >
              <Icon name={entry.open ? 'chevron-down' : 'chevron-right'} />
              <span className="min-w-0 break-words">{entry.label}</span>
            </button>
          ) : (
            <span className="min-w-0 flex-1 break-words">{entry.label}</span>
          )}
          {/* Values that do not fit beside each other stand under each other. */}
          <span className="flex max-w-[65%] shrink-0 flex-wrap justify-end gap-x-4">
            {entry.figures.map((figure) => (
              <Figure key={figure.column} entry={entry} figure={figure} dispatch={dispatch} />
            ))}
          </span>
        </li>
      ))}
    </ul>
  );
}

/** `kn.pivot` in a report. */
export function PivotNode({ model, dispatch }: ViewComponentProps<RenderModelPivot>): ReactNode {
  const t = useT();
  if (model === undefined) return <Skeleton testId="kn-pivot-loading" className="h-48 w-full" />;
  if (model.data !== 'ready') {
    return model.data === 'error' ? (
      <ErrorMessage testId="kn-pivot-error" title={t('blocks.view.nodeError')} />
    ) : (
      <Skeleton testId="kn-pivot-loading" className="h-48 w-full" />
    );
  }
  return (
    <section data-testid="kn-pivot" aria-label={model.label} className="flex min-w-0 flex-col gap-2">
      {model.title === null ? null : <h3 className="m-0 font-semibold text-base">{model.title}</h3>}
      {model.empty !== null ? (
        <p data-testid="kn-pivot-empty" className="m-0 text-muted-fg text-sm">
          {model.empty}
        </p>
      ) : model.mode === 'outline' ? (
        <Outline model={model} dispatch={dispatch} />
      ) : (
        <Grid model={model} dispatch={dispatch} />
      )}
    </section>
  );
}
