import { ErrorMessage, Skeleton, useT } from '@kn/ui';
import type { ReactNode } from 'react';
import { formatDuration, type RowPath } from '../data-table/format.ts';
import { useViewSource } from '../view-runtime/sourcePort.ts';
import { useStateEntry } from '../view-runtime/statePort.ts';
import { layout, ticks } from './tree.ts';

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
  readonly testId?: string | undefined;
}

/**
 * Rows drawn as nested bars on one time axis (kn-dev spec p4/16 G6): a trace's spans, a
 * schedule, process stages. Each row is indented by its depth; its bar starts at its offset and is
 * as wide as its duration. Choosing a row writes its id to the `select` entry.
 */
export function IntervalTree({
  source,
  id = ['id'],
  parent = ['parentId'],
  start = ['start'],
  duration = ['duration'],
  label = ['name'],
  select,
  title,
  testId = 'interval-tree',
}: IntervalTreeProps): ReactNode {
  const t = useT();
  const port = useViewSource();
  const selection = useStateEntry(select ?? '');
  const status = port?.status(source) ?? { kind: 'missing' as const };
  if (status.kind === 'pending') {
    return <Skeleton testId={`${testId}-loading`} className="h-24 w-full" />;
  }
  if (status.kind === 'error') {
    return (
      <ErrorMessage
        testId={`${testId}-error`}
        title={t('blocks.intervalTree.failed')}
        onRetry={() => port?.retry(source)}
        retryLabel={t('blocks.view.retry')}
      />
    );
  }
  const data =
    status.kind === 'value' && typeof status.value === 'object' && status.value !== null
      ? (status.value as { data?: unknown }).data
      : undefined;
  const { rows, span } = layout(Array.isArray(data) ? data : [], { id, parent, start, duration, label });
  if (rows.length === 0) {
    return (
      <p data-testid={`${testId}-empty`} className="text-muted-fg text-sm">
        {t('blocks.intervalTree.empty')}
      </p>
    );
  }
  return (
    <div data-testid={testId} className="flex flex-col gap-1 text-sm">
      <div data-testid={`${testId}-axis`} aria-hidden className="relative ml-[40%] h-5 text-muted-fg text-xs">
        {ticks(span).map((tick, index) => (
          <span
            key={tick}
            className="absolute top-0"
            style={{
              left: `${index * 25}%`,
              transform: index === 0 ? undefined : index === 4 ? 'translateX(-100%)' : 'translateX(-50%)',
            }}
          >
            {formatDuration(tick)}
          </span>
        ))}
      </div>
      <ul aria-label={title} className="flex flex-col">
        {rows.map((row) => {
          const chosen = select !== undefined && selection.value === row.id;
          return (
            <li key={row.id} data-testid={`${testId}-row`} data-depth={row.depth}>
              <button
                type="button"
                aria-pressed={select === undefined ? undefined : chosen}
                aria-label={`${row.label}, ${formatDuration(row.duration)}`}
                disabled={select === undefined}
                onClick={() => selection.write(row.id)}
                className={`flex w-full items-center rounded px-1 py-0.5 text-left disabled:cursor-default ${chosen ? 'bg-primary/10' : 'enabled:hover:bg-muted'}`}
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
          );
        })}
      </ul>
    </div>
  );
}
