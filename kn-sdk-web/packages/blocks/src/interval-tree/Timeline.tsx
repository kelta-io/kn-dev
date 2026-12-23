/**
 * The timeline of `kn.interval-tree` with `move` (kn-dev spec p8/31 R16-R21): the core's lanes,
 * each bar at the core's place and track. A drop is mapped to `to` and nothing else: `at` is where
 * the bar's left edge lands on the axis, the core snaps it and derives every value written.
 */
import type { RenderModelIntervalTree } from '@kn/protocol';
import { cn, useT } from '@kn/ui';
import type { ReactNode } from 'react';
import { MoveMenu } from '../move/Move.tsx';
import { type Drop, useDrag } from '../move/useDrag.tsx';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';

type Row = NonNullable<RenderModelIntervalTree['rows']>[number];

/** A track's height in pixels: a bar of 44 and the gap. */
const TRACK = 48;
/** A lane-only drag may drift this many pixels, at least, without changing the time. */
const DRIFT = 8;

export function Timeline({
  testId,
  title,
  model,
  drag,
  dispatch,
}: {
  readonly testId: string;
  readonly title: string | undefined;
  readonly model: RenderModelIntervalTree;
  readonly drag: boolean;
  readonly dispatch: ViewComponentProps['dispatch'];
}): ReactNode {
  const t = useT();
  const lanes = model.lanes ?? [];
  const rows = model.rows ?? [];
  const ticks = model.ticks ?? [];
  const span = model.span ?? 0;
  const laned = lanes.some((lane) => lane.label !== '');

  function onDrop({ key, dx, source, target }: Drop): void {
    const row = rows.find((each) => each.key === key);
    const root = source.closest('[data-drop-root]');
    const over = target?.closest('[data-drop-lane]');
    if (row === undefined || over == null || root?.contains(over) !== true) return;
    const lane = lanes[Number(over.getAttribute('data-drop-lane'))];
    const width = source.closest('[data-track]')?.getBoundingClientRect().width ?? 0;
    const to: { lane?: string | null; at?: number } = {};
    if (lane !== undefined && lane.key !== (row.lane ?? null)) to.lane = lane.key;
    // Under half a snap (and a small drift) the horizontal place did not change.
    const half = span > 0 ? (((model.snap ?? 1) * 60_000) / span / 2) * width : 0;
    // A clipped bar's drawn edge is not its start, so only its lane can be dragged.
    if (row.clipped !== true && width > 0 && Math.abs(dx) >= Math.max(DRIFT, half)) {
      to.at = Math.min(1, Math.max(0, row.left / 100 + dx / width));
    }
    if (to.lane !== undefined || to.at !== undefined) dispatch('move', { key, to });
  }
  const draggable = useDrag(onDrop);

  const bar = (row: Row): ReactNode => {
    const hours = [row.startText, row.endText].filter(Boolean).join(' – ');
    const label = [row.detail, row.label, hours, row.flag].filter(Boolean).join(', ');
    const movable = row.movable === true;
    const menu = movable && model.moveLabel !== undefined;
    const least = menu ? 88 : 44;
    const body = (
      <span aria-hidden className="block min-w-0 text-left">
        <span className="block truncate font-semibold">{row.detail ?? row.label}</span>
        <span className="block truncate">{hours}</span>
      </span>
    );
    const bodyClass = 'min-h-11 min-w-11 flex-1 overflow-hidden rounded-md px-1';
    return (
      <li
        key={row.key}
        data-testid={`${testId}-row`}
        data-marker={row.marker === true ? 'true' : undefined}
        aria-busy={row.busy === true ? 'true' : undefined}
        className={cn(
          'absolute flex h-11 items-center rounded-md border text-xs',
          row.flag === undefined ? 'border-primary/25 bg-primary/15' : 'border-warning/40 bg-warning/15',
          row.marker === true && 'border-dashed',
          row.selected && 'outline-2 outline-primary',
          row.busy === true && 'opacity-60',
        )}
        {...(movable && drag && row.busy !== true ? draggable(row.key) : {})}
        style={{
          ...(movable && drag ? { WebkitTouchCallout: 'none', userSelect: 'none' } : {}),
          left: `min(${row.left}%, calc(100% - ${least}px))`,
          width: `${row.width}%`,
          minWidth: least,
          top: (row.track ?? 0) * TRACK + 2,
        }}
      >
        <span data-testid={`${testId}-bar`} className="contents">
          {model.selectable === true ? (
            <button
              type="button"
              aria-label={label}
              aria-pressed={row.selected}
              className={bodyClass}
              onClick={() => dispatch('selectRow', { key: row.key })}
            >
              {body}
            </button>
          ) : (
            <span className={bodyClass}>
              <span className="sr-only">{label}</span>
              {body}
            </span>
          )}
        </span>
        {menu ? (
          <MoveMenu
            itemKey={row.key}
            testId={`${testId}-move`}
            label={t('blocks.move.title', { name: row.label })}
            items={[
              {
                key: 'dialog',
                label: model.moveLabel ?? '',
                onSelect: () => dispatch('moveOpen', { key: row.key }),
              },
            ]}
          />
        ) : null}
      </li>
    );
  };

  const columns = laned ? 'grid grid-cols-[10rem_minmax(0,1fr)]' : 'grid grid-cols-[minmax(0,1fr)]';
  return (
    <div className="min-w-0 max-w-full overflow-x-auto rounded-lg border border-border">
      <div data-testid={testId} data-drop-root="" className="min-w-[36rem] bg-surface text-sm">
        <div data-testid={`${testId}-axis`} aria-hidden className={cn(columns, 'border-b border-border bg-muted py-2')}>
          {laned ? <span /> : null}
          <div className="relative h-5 text-muted-fg text-xs">
            {ticks.map((tick, index) => (
              <span
                key={tick.at}
                className="absolute whitespace-nowrap"
                style={{
                  left: `${span > 0 ? (tick.at * 100) / span : 0}%`,
                  transform:
                    index === 0 ? undefined : index === ticks.length - 1 ? 'translateX(-100%)' : 'translateX(-50%)',
                }}
              >
                {tick.text}
              </span>
            ))}
          </div>
        </div>
        <ul aria-label={title} className="m-0 list-none p-0">
          {lanes.map((lane, index) => (
            <li
              key={lane.key ?? ''}
              data-testid={`${testId}-lane`}
              data-lane={lane.key ?? ''}
              data-drop-lane={index}
              className={cn(columns, 'border-b border-border')}
            >
              {laned ? <span className="min-w-0 break-words px-3 py-3 font-semibold">{lane.label}</span> : null}
              <ul
                data-track=""
                aria-label={lane.label === '' ? title : lane.label}
                className="relative m-0 list-none border-l border-border p-0"
                style={{ height: lane.tracks * TRACK + 2 }}
              >
                {rows.filter((row) => (row.lane ?? null) === lane.key).map(bar)}
              </ul>
            </li>
          ))}
        </ul>
      </div>
    </div>
  );
}
