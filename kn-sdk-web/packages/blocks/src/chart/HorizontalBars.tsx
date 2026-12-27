/**
 * `kn.chart`'s horizontal bars (kn-dev spec p8/36 R39): a row per x value, its label at the start,
 * its bars measured in the core's exact domain and each value's text at the end of its bar. There is
 * no value axis. A label too long for its column is cut by the browser and keeps its full text in a
 * tooltip; the chart's data table repeats it.
 */
import { cn } from '@kn/ui';
import type { ReactNode } from 'react';
import type { ReadyChart } from './layout.ts';

export interface HorizontalBar {
  readonly index: number;
  readonly xIndex: number;
  /** Fractions of the domain, 0 to 1. */
  readonly start: number;
  readonly size: number;
}

/** One row's bars: side by side for several series, end to end when stacked. */
export function horizontalBars(model: ReadyChart, xIndex: number, stacked: boolean): readonly HorizontalBar[] {
  const { min, max } = model.domain ?? { min: 0, max: 1 };
  const span = max - min || 1;
  const hidden = new Set(model.hidden);
  let above = 0;
  let below = 0;
  return model.series.flatMap((series, index) => {
    const value = series.values[xIndex] ?? null;
    if (value === null || hidden.has(series.id)) return [];
    const from = !stacked ? 0 : value >= 0 ? above : below;
    if (value >= 0) above += value;
    else below += value;
    const low = Math.min(from, from + value);
    return [{ index, xIndex, start: (low - min) / span, size: Math.abs(value) / span }];
  });
}

export function HorizontalBars({
  model,
  stacked,
  testId,
  fills,
  text,
  valueText,
  cursor,
  onCursor,
  onChoose,
}: {
  readonly model: ReadyChart;
  readonly stacked: boolean;
  readonly testId: string;
  readonly fills: readonly string[];
  readonly text: (xIndex: number) => string;
  readonly valueText: (seriesIndex: number, xIndex: number) => string;
  readonly cursor: number | null;
  readonly onCursor: (xIndex: number) => void;
  readonly onChoose: (xIndex: number) => void;
}): ReactNode {
  return (
    <div className="grid grid-cols-[minmax(4rem,30%)_minmax(0,1fr)] gap-x-3 gap-y-1.5 text-xs">
      {model.xValues.map((value, xIndex) => {
        const bars = horizontalBars(model, xIndex, stacked);
        // Stacked bars share one line, so their values stand together at its end.
        const lines = stacked ? [bars] : bars.map((bar) => [bar]);
        return (
          // biome-ignore lint/a11y/noStaticElementInteractions: the pointer twin of the chart's keyboard cursor (p2/43 R18, R20)
          // biome-ignore lint/a11y/useKeyWithClickEvents: the chart itself takes the keys
          <div
            // biome-ignore lint/suspicious/noArrayIndexKey: x values are positional, and a key may repeat as text
            key={xIndex}
            data-testid={`${testId}-mark`}
            data-x={value.key == null ? '' : String(value.key)}
            className={cn(
              'col-span-2 grid cursor-pointer grid-cols-subgrid items-center rounded-sm py-0.5',
              cursor === xIndex && 'bg-muted/60',
            )}
            onClick={() => onChoose(xIndex)}
            onPointerEnter={() => onCursor(xIndex)}
          >
            <span data-testid={`${testId}-label`} title={text(xIndex)} className="min-w-0 truncate text-fg">
              {text(xIndex)}
            </span>
            <span className="flex min-w-0 flex-col gap-0.5">
              {lines.map((line, at) => {
                const end = Math.max(...line.map((bar) => bar.start + bar.size));
                return (
                  // The values keep 5rem at the end, so the longest bar leaves its text room.
                  <span key={line[0]?.index ?? at} className="relative me-20 h-4">
                    {line.map((bar) => (
                      <svg
                        key={bar.index}
                        aria-hidden="true"
                        className={cn('absolute inset-y-0 h-full', fills[bar.index % fills.length])}
                        style={{ insetInlineStart: `${bar.start * 100}%`, width: `${bar.size * 100}%` }}
                      >
                        <rect width="100%" height="100%" rx="2" />
                      </svg>
                    ))}
                    <span
                      data-testid={`${testId}-value`}
                      className="absolute inset-y-0 whitespace-nowrap ps-1.5 text-fg leading-4 tabular-nums"
                      style={{ insetInlineStart: `${end * 100}%` }}
                    >
                      {line.map((bar) => valueText(bar.index, xIndex)).join(' · ')}
                    </span>
                  </span>
                );
              })}
            </span>
          </div>
        );
      })}
    </div>
  );
}
