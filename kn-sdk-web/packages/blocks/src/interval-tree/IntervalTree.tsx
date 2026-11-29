import type { RenderModelIntervalTree } from '@kn/protocol';
import { ErrorMessage, Skeleton, useT } from '@kn/ui';
import type { ReactNode } from 'react';
import type { RowPath } from '../data-table/format.ts';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';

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
}

/**
 * `kn.interval-tree` in a view (kn-dev spec p4/16 G6, p2/46 R25): rows drawn as nested bars on one
 * time axis (a trace's spans, a schedule, process stages). The core lays them out (tree order,
 * depth, the bar's offset and width, the ticks, the durations' text); this draws
 * `render-models/kn.interval-tree.v1` and sends `selectRow {key}`.
 */
export function IntervalTreeNode({
  testId: nodeTestId,
  props,
  model,
  dispatch,
}: ViewComponentProps<RenderModelIntervalTree>): ReactNode {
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
