/**
 * `kn.chart`'s horizontal bars (kn-dev spec p8/36 R39): a row per x value, its label at the start,
 * its bars measured in the core's exact domain and each value's text at the end of its bar. There is
 * no value axis. A label too long for its column is cut by the browser and keeps its full text in a
 * tooltip; the chart's data table repeats it.
 */
import { cn } from '@kn/ui';
import type { ReactNode } from 'react';
import type { ChartGeometry, ReadyChart } from './model.ts';
import { PATTERNED, type Patterns } from './Patterns.tsx';

export function HorizontalBars({
  model,
  rows,
  reference,
  patterns,
  testId,
  fills,
  text,
  valueText,
  cursor,
  onCursor,
  onChoose,
}: {
  readonly model: ReadyChart;
  /** The bars of each x value, in fractions of the domain. */
  readonly rows: NonNullable<ChartGeometry['rows']>;
  /** The reference line's place in the domain. */
  readonly reference: number | undefined;
  readonly patterns: Patterns;
  readonly testId: string;
  readonly fills: readonly string[];
  readonly text: (xIndex: number) => string;
  readonly valueText: (seriesIndex: number, xIndex: number) => string;
  readonly cursor: number | null;
  readonly onCursor: (xIndex: number) => void;
  readonly onChoose: (xIndex: number, series?: string) => void;
}): ReactNode {
  return (
    <div className="grid grid-cols-[minmax(4rem,30%)_minmax(0,1fr)] gap-x-3 gap-y-1.5 text-xs">
      {model.xValues.map((value, xIndex) => {
        const bars = rows[xIndex] ?? [];
        // Stacked bars share one line, so their values stand together at its end.
        const lines = model.stacked === false ? bars.map((bar) => [bar]) : [bars];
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
                        onClick={(event) => {
                          event.stopPropagation();
                          onChoose(xIndex, model.series[bar.index]?.id);
                        }}
                      >
                        <rect
                          width="100%"
                          height="100%"
                          rx="2"
                          className={patterns.has(bar.index) ? PATTERNED : undefined}
                          style={patterns.style(bar.index)}
                        />
                      </svg>
                    ))}
                    {reference === undefined ? null : (
                      <span
                        aria-hidden="true"
                        data-testid={`${testId}-reference`}
                        className="absolute -inset-y-1 border-fg border-s border-dashed"
                        style={{ insetInlineStart: `${reference * 100}%` }}
                      />
                    )}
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
