/**
 * `kn.chart`'s share (kn-dev spec p11/04 R27): a ring of at most six parts with the total in its
 * hole, and beside it each part's name, percent and value.
 */
import { cn, useT } from '@kn/ui';
import type { ReactNode } from 'react';
import type { ChartGeometry, ReadyChart } from './model.ts';
import { PATTERNED, type Patterns } from './Patterns.tsx';

type Share = NonNullable<ReadyChart['share']>;

export function partName(part: Share['parts'][number], t: ReturnType<typeof useT>): string {
  return part.label ?? t(part.other ? 'blocks.chart.other' : 'blocks.chart.emptyKey');
}

export function ShareRing({
  share,
  ring,
  width,
  height,
  patterns,
  fills,
  testId,
  cursor,
  onCursor,
  onChoose,
}: {
  readonly share: Share;
  readonly ring: NonNullable<ChartGeometry['ring']>;
  readonly width: number;
  readonly height: number;
  readonly patterns: Patterns;
  readonly fills: readonly string[];
  readonly testId: string;
  readonly cursor: number | null;
  readonly onCursor: (xIndex: number) => void;
  readonly onChoose: (xIndex: number) => void;
}): ReactNode {
  const t = useT();
  const side = Math.min(width, height);
  const fill = (index: number) => cn(fills[index % fills.length], patterns.has(index) && PATTERNED);
  /** A part of several values stands for no one record set, so it is not pressed. */
  const pointer = (xIndex: number | null) =>
    xIndex === null ? {} : { onClick: () => onChoose(xIndex), onPointerEnter: () => onCursor(xIndex) };
  return (
    <div className="flex flex-wrap items-center gap-6">
      <svg
        // The ring stands in the middle of the chart's box; the drawing keeps only its square.
        viewBox={`${(width - side) / 2} ${(height - side) / 2} ${side} ${side}`}
        width={side}
        height={side}
        aria-hidden="true"
        className="shrink-0"
      >
        {ring.parts.map(({ index, path }) => {
          const part = share.parts[index];
          const xIndex = part?.xIndex ?? null;
          return (
            <path
              key={index}
              data-testid={`${testId}-mark`}
              d={path}
              fillRule="evenodd"
              style={patterns.style(index)}
              className={cn(
                fill(index),
                'stroke-2 stroke-surface',
                xIndex !== null && 'cursor-pointer',
                cursor !== null && cursor !== xIndex && 'opacity-50',
              )}
              {...pointer(xIndex)}
            />
          );
        })}
        <text
          x={ring.x}
          y={ring.y}
          dy="0.35em"
          textAnchor="middle"
          data-testid={`${testId}-total`}
          className="fill-fg font-semibold text-sm"
        >
          {share.total}
        </text>
      </svg>
      <ul className="grid min-w-0 grid-cols-[auto_minmax(0,1fr)_auto_auto] gap-x-3 gap-y-1.5 text-xs">
        {share.parts.map((part, index) => (
          <li
            // biome-ignore lint/suspicious/noArrayIndexKey: parts are positional, and two may have one name
            key={index}
            data-testid={`${testId}-part`}
            className={cn('col-span-4 grid grid-cols-subgrid items-center', part.xIndex !== null && 'cursor-pointer')}
            {...pointer(part.xIndex)}
          >
            <svg width="12" height="12" aria-hidden="true">
              <rect width="12" height="12" rx="2" className={fill(index)} style={patterns.style(index)} />
            </svg>
            <span title={partName(part, t)} className="truncate text-fg">
              {partName(part, t)}
            </span>
            <span className="text-end text-fg tabular-nums">{part.percent}</span>
            <span className="text-end text-muted-fg tabular-nums">{part.text}</span>
          </li>
        ))}
      </ul>
    </div>
  );
}
