import type { RenderModelIntervalTree } from '@kn/protocol';
import { ErrorMessage, Skeleton, useT } from '@kn/ui';
import { Fragment, type ReactNode } from 'react';
import type { RowPath } from '../data-table/format.ts';
import { MoveFrame } from '../move/Move.tsx';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';
import { Timeline } from './Timeline.tsx';

export interface IntervalTreeProps {
  /** A declared view source; its result's `data` list is the rows. */
  readonly source: string;
  readonly id?: RowPath | undefined;
  readonly parent?: RowPath | undefined;
  /** Milliseconds, or a date-time string. */
  readonly start?: RowPath | undefined;
  /** Milliseconds. */
  readonly duration?: RowPath | undefined;
  readonly label?: RowPath | undefined;
  /** A string state entry: choosing a row writes its id. */
  readonly select?: string | undefined;
  /** The accessible name of the list. */
  readonly title?: string | undefined;
  /** Moving records (kn-dev spec p8/31 R13): the fields a move writes. */
  readonly move?:
    | {
        readonly startField: string;
        readonly endField?: string;
        readonly laneField?: string;
        readonly snapMinutes?: number;
        readonly lanes?: { readonly source: string; readonly label?: string };
      }
    | undefined;
  /** With `move`: where the axis starts and ends (instants). */
  readonly from?: string | undefined;
  readonly to?: string | undefined;
}

/**
 * `kn.interval-tree` in a view (kn-dev spec p4/16 G6, p2/46 R25): rows drawn as nested bars on one
 * time axis (a trace's spans, a schedule, process stages). The core lays them out (tree order,
 * depth, the bar's offset and width, the ticks, the durations' text); this draws
 * `render-models/kn.interval-tree.v1` and sends `selectRow {key}`. With `move` it draws the lanes of
 * `Timeline.tsx` in a frame that moves records (kn-dev spec p8/31).
 */
export function IntervalTreeNode(node: ViewComponentProps<RenderModelIntervalTree>): ReactNode {
  const { testId: nodeTestId, props, model, dispatch } = node;
  const testId = `${nodeTestId}-tree`;
  if (props.move === undefined) return <Tree {...node} />;
  // The frame stays mounted over a re-read: it holds the alert, the Undo bar and the dialog.
  return (
    <MoveFrame testId={testId} model={model ?? {}} error={model?.error} dispatch={dispatch}>
      {(drag) =>
        model?.lanes === undefined || model.lanes.length === 0 ? (
          <Tree {...node} />
        ) : (
          <Timeline
            testId={testId}
            title={typeof props.title === 'string' ? props.title : undefined}
            model={model}
            drag={drag}
            dispatch={dispatch}
          />
        )
      }
    </MoveFrame>
  );
}

function Tree({ testId: nodeTestId, props, model, dispatch }: ViewComponentProps<RenderModelIntervalTree>): ReactNode {
  const t = useT();
  const testId = `${nodeTestId}-tree`;
  if (model === undefined || model.data === 'pending') {
    return <Skeleton testId={`${testId}-loading`} className="h-24 w-full" />;
  }
  if (model.data === 'error') {
    return (
      <ErrorMessage
        testId={`${testId}-error`}
        title={t('blocks.intervalTree.failed')}
        onRetry={() => dispatch('$retry')}
        retryLabel={t('blocks.view.retry')}
      />
    );
  }
  const rows = model.rows ?? [];
  if (model.empty === true || rows.length === 0) {
    return (
      <p data-testid={`${testId}-empty`} className="text-muted-fg text-sm">
        {t('blocks.intervalTree.empty')}
      </p>
    );
  }
  const selectable = model.selectable === true;
  const ticks = model.ticks ?? [];
  if (rows.some((row) => row.startText !== undefined)) {
    return (
      <div className="min-w-0 max-w-full overflow-x-auto rounded-lg border border-border">
        <div data-testid={testId} className="min-w-[36rem] bg-surface text-sm">
          <div
            data-testid={`${testId}-axis`}
            className="grid grid-cols-[12rem_minmax(0,1fr)] items-center border-b border-border bg-muted px-4 py-3 font-medium"
          >
            <span>{t('blocks.intervalTree.shift')}</span>
            <div className="relative h-5 text-muted-fg text-xs">
              {ticks.map((tick, index) => (
                <span
                  key={tick.at}
                  className="absolute whitespace-nowrap"
                  style={{
                    left: `${(index * 100) / (ticks.length - 1)}%`,
                    transform:
                      index === 0 ? undefined : index === ticks.length - 1 ? 'translateX(-100%)' : 'translateX(-50%)',
                  }}
                >
                  {tick.text}
                </span>
              ))}
            </div>
          </div>
          <ul aria-label={typeof props.title === 'string' ? props.title : undefined} className="m-0 list-none p-0">
            {rows.map((row, index) => {
              const hours = [row.startText, row.endText].filter(Boolean).join(' – ');
              const label = [row.group, row.label, row.detail, hours, row.flag].filter(Boolean).join(', ');
              const content = (
                <>
                  <span aria-hidden className="min-w-0 py-2.5 pr-3">
                    <span className="block break-words font-semibold">{row.detail ?? row.label}</span>
                    {row.detail === undefined ? null : <span className="block text-muted-fg text-xs">{row.label}</span>}
                    <span className="block text-muted-fg text-xs sm:hidden">{hours}</span>
                    {row.flag === undefined ? null : (
                      <span className="block text-xs font-medium text-warning">{row.flag}</span>
                    )}
                  </span>
                  <span aria-hidden className="relative h-full min-h-12 border-r border-border">
                    {[0, 25, 50, 75].map((tick) => (
                      <span
                        key={tick}
                        className="absolute inset-y-0 border-l border-border"
                        style={{ left: `${tick}%` }}
                      />
                    ))}
                    <span
                      data-testid={`${testId}-bar`}
                      className={`absolute top-1/2 min-w-px -translate-y-1/2 overflow-hidden rounded-md border px-0 py-1.5 text-center text-xs font-semibold ${row.flag === undefined ? 'border-primary/25 bg-primary/15 text-fg' : 'border-warning/40 bg-warning/15 text-fg'}`}
                      style={{ left: `${row.left}%`, width: `${row.width}%` }}
                    >
                      <span className="block truncate px-1">{hours}</span>
                    </span>
                  </span>
                </>
              );
              const rowStyle =
                'grid w-full grid-cols-[12rem_minmax(0,1fr)] items-center border-b border-border px-4 text-left';
              return (
                <Fragment key={row.key}>
                  {row.group !== undefined && row.group !== rows[index - 1]?.group ? (
                    <li className="border-b border-border bg-muted px-4 py-2 font-semibold">{row.group}</li>
                  ) : null}
                  <li data-testid={`${testId}-row`}>
                    {selectable ? (
                      <button
                        type="button"
                        aria-label={label}
                        aria-pressed={row.selected}
                        onClick={() => dispatch('selectRow', { key: row.key })}
                        className={`${rowStyle} hover:bg-muted focus-visible:outline-2 focus-visible:-outline-offset-2 ${row.selected ? 'bg-primary/10' : ''}`}
                      >
                        {content}
                      </button>
                    ) : (
                      <div className={rowStyle}>
                        <span className="sr-only">{label}</span>
                        {content}
                      </div>
                    )}
                  </li>
                </Fragment>
              );
            })}
          </ul>
        </div>
      </div>
    );
  }
  const last = ticks.length - 1;
  return (
    <div data-testid={testId} className="flex flex-col gap-1 text-sm">
      <div data-testid={`${testId}-axis`} aria-hidden className="relative ml-[40%] h-5 text-muted-fg text-xs">
        {ticks.map((tick, index) => (
          <span
            key={tick.at}
            className="absolute top-0"
            style={{
              left: `${last <= 0 ? 0 : (index * 100) / last}%`,
              transform: index === 0 ? undefined : index === last ? 'translateX(-100%)' : 'translateX(-50%)',
            }}
          >
            {tick.text}
          </span>
        ))}
      </div>
      <ul aria-label={typeof props.title === 'string' ? props.title : undefined} className="flex flex-col">
        {rows.map((row) => (
          <li key={row.key} data-testid={`${testId}-row`} data-depth={row.depth}>
            <button
              type="button"
              aria-pressed={selectable ? row.selected : undefined}
              aria-label={`${row.label}, ${row.durationText}`}
              disabled={!selectable}
              onClick={() => dispatch('selectRow', { key: row.key })}
              className={`flex w-full items-center rounded px-1 py-0.5 text-left disabled:cursor-default ${row.selected ? 'bg-primary/10' : 'enabled:hover:bg-muted'}`}
            >
              <span className="w-[40%] shrink-0 truncate" style={{ paddingLeft: `${row.depth}rem` }}>
                {row.label}
              </span>
              <span className="relative h-4 grow">
                <span
                  data-testid={`${testId}-bar`}
                  className="absolute top-0 h-4 min-w-px rounded-sm bg-primary"
                  style={{ left: `${row.left}%`, width: `${row.width}%` }}
                />
              </span>
            </button>
          </li>
        ))}
      </ul>
    </div>
  );
}
