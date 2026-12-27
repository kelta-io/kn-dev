/**
 * `kn.chart`, the web renderer (kn-dev spec p2/43 R13–R22, p2/46 R25): the core's model (the
 * series, the x values with their texts, the summary, the tick choices, the hidden series) drawn
 * as inline SVG with no chart library (C8) through the pure geometry of `layout.ts`, or as
 * horizontal bars (`HorizontalBars.tsx`). Every text is
 * a text node of a formatted value (R21); no data reaches an attribute that loads a URL. The
 * legend sends `toggleSeries {id}`, a chosen bar or point `select {key}`.
 */

import type { RenderModelChart } from '@kn/protocol';
import { Button, ErrorMessage, Skeleton, useT } from '@kn/ui';
import { type KeyboardEvent, type ReactNode, type RefObject, useLayoutEffect, useMemo, useRef, useState } from 'react';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';
import { HorizontalBars } from './HorizontalBars.tsx';
import { type ChartKind, chartGeometry, type ReadyChart } from './layout.ts';

export type ChartHeight = 'sm' | 'md' | 'lg';

/** The drawing's height in pixels, per `height` (R22). */
export const CHART_HEIGHTS: Readonly<Record<ChartHeight, number>> = { sm: 160, md: 240, lg: 360 };
const HEIGHT_CLASS: Readonly<Record<ChartHeight, string>> = { sm: 'h-40', md: 'h-60', lg: 'h-90' };
/** Width before the container is measured (and in a host with no `ResizeObserver`). */
const DEFAULT_WIDTH = 640;

/** The eight palette slots of the theme (R18, R34). */
const STROKE = [
  'stroke-chart-1',
  'stroke-chart-2',
  'stroke-chart-3',
  'stroke-chart-4',
  'stroke-chart-5',
  'stroke-chart-6',
  'stroke-chart-7',
  'stroke-chart-8',
] as const;
const FILL = [
  'fill-chart-1',
  'fill-chart-2',
  'fill-chart-3',
  'fill-chart-4',
  'fill-chart-5',
  'fill-chart-6',
  'fill-chart-7',
  'fill-chart-8',
] as const;
const SWATCH = [
  'bg-chart-1',
  'bg-chart-2',
  'bg-chart-3',
  'bg-chart-4',
  'bg-chart-5',
  'bg-chart-6',
  'bg-chart-7',
  'bg-chart-8',
] as const;
/** Line series differ by dash pattern too, so colour is never the only cue (R18). */
const DASHES = [undefined, '6 3', '2 3', '8 3 2 3', '1 2', '10 4', '4 4', '6 2 2 2 2 2'] as const;

const slot = (index: number) => index % STROKE.length;

/** The container's width, through the web host's `ResizeObserver` (R22). */
function useWidth(): [RefObject<HTMLDivElement | null>, number] {
  const ref = useRef<HTMLDivElement | null>(null);
  const [width, setWidth] = useState(DEFAULT_WIDTH);
  useLayoutEffect(() => {
    const element = ref.current;
    if (element === null || typeof ResizeObserver === 'undefined') {
      return;
    }
    const observer = new ResizeObserver(([entry]) => {
      const next = Math.floor(entry?.contentRect.width ?? 0);
      if (next > 0) {
        setWidth(next);
      }
    });
    observer.observe(element);
    return () => observer.disconnect();
  }, []);
  return [ref, width];
}

type XValue = ReadyChart['xValues'][number];

const HEIGHTS: readonly string[] = ['sm', 'md', 'lg'];
const KINDS: readonly string[] = ['bar', 'line', 'area'];

/** `kn.chart` in a view: a bar, line or area chart of a view source (kn-dev spec p2/43). */
export function ChartNode({ props, model, dispatch }: ViewComponentProps<RenderModelChart>): ReactNode {
  const t = useT();
  const testId = 'kn-chart';
  const title = typeof props.title === 'string' ? props.title : '';
  const height = (HEIGHTS.includes(props.height as string) ? props.height : 'md') as ChartHeight;
  if (model === undefined || model.data === 'pending' || model.data === undefined) {
    return (
      <figure data-testid={testId} aria-busy="true" className="flex flex-col gap-2">
        <figcaption className="font-medium text-sm">{title}</figcaption>
        <Skeleton testId={`${testId}-loading`} className={`${HEIGHT_CLASS[height]} w-full`} />
      </figure>
    );
  }
  if (model.data === 'error') {
    return (
      <ErrorMessage
        testId={`${testId}-error`}
        title={t('blocks.chart.failed')}
        onRetry={() => dispatch('$retry')}
        retryLabel={t('blocks.view.retry')}
      />
    );
  }
  return (
    <ChartFigure
      model={model as ReadyChart}
      title={title}
      height={height}
      kind={(KINDS.includes(props.kind as string) ? props.kind : 'bar') as ChartKind}
      stacked={props.stacked === true}
      dispatch={dispatch}
      testId={testId}
    />
  );
}

interface FigureProps {
  readonly model: ReadyChart;
  readonly title: string;
  readonly height: ChartHeight;
  readonly kind: ChartKind;
  readonly stacked: boolean;
  readonly dispatch: (name: string, payload?: unknown) => void;
  readonly testId: string;
}

function ChartFigure({ model, title, height, kind, stacked, dispatch, testId }: FigureProps): ReactNode {
  const t = useT();
  const [ref, width] = useWidth();
  const [cursor, setCursor] = useState<number | null>(null);
  const [tableShown, setTableShown] = useState(false);
  const pixels = CHART_HEIGHTS[height];
  const layout = useMemo(
    () => chartGeometry(model, { width, height: pixels }, { kind, stacked }),
    [model, width, pixels, kind, stacked],
  );
  const hidden = new Set(model.hidden);
  const empty = t('blocks.chart.emptyKey');
  const seriesName = (index: number) => model.series[index]?.label ?? empty;
  const xText = (value: XValue | undefined): string => (value === undefined ? '' : (value.text ?? empty));
  const valueText = (seriesIndex: number, xIndex: number): string => model.series[seriesIndex]?.texts[xIndex] ?? '';
  const summaryX = (value: unknown): string => xText(value === null ? undefined : (value as XValue | undefined));

  if (model.empty) {
    return (
      <figure data-testid={testId} className="flex flex-col gap-2">
        <figcaption className="font-medium text-sm">{title}</figcaption>
        <div
          data-testid={`${testId}-empty`}
          className={`${HEIGHT_CLASS[height]} flex w-full items-center justify-center rounded-md border border-border border-dashed text-muted-fg text-sm`}
        >
          {t('blocks.chart.empty')}
        </div>
      </figure>
    );
  }

  const name = t('blocks.chart.summary', {
    title,
    kind: t(`blocks.chart.kind.${model.summary.kind}`),
    series: model.summary.series.map((label) => (typeof label === 'string' ? label : empty)).join(', '),
    count: model.summary.pointCount,
    first: summaryX(model.summary.first),
    last: summaryX(model.summary.last),
  });

  function choose(xIndex: number): void {
    const value = model.xValues[xIndex];
    if (value === undefined) return;
    dispatch('select', { key: value.key ?? null });
  }

  const horizontal = model.orientation === 'horizontal';

  function onKeyDown(event: KeyboardEvent<Element>): void {
    const last = model.xValues.length - 1;
    const at = cursor ?? -1;
    const moves: Readonly<Record<string, number>> = {
      ArrowRight: Math.min(last, at + 1),
      ArrowLeft: Math.max(0, at <= 0 ? 0 : at - 1),
      ...(horizontal ? { ArrowDown: Math.min(last, at + 1), ArrowUp: Math.max(0, at - 1) } : {}),
      Home: 0,
      End: last,
    };
    const next = moves[event.key];
    if (next !== undefined) {
      event.preventDefault();
      setCursor(next);
    } else if (event.key === 'Enter' && cursor !== null) {
      event.preventDefault();
      choose(cursor);
    }
  }

  const shown = model.series.map((series, index) => ({ series, index })).filter(({ series }) => !hidden.has(series.id));
  const cursorText =
    cursor === null
      ? ''
      : `${xText(model.xValues[cursor])}: ${shown.map(({ index }) => `${seriesName(index)} ${valueText(index, cursor)}`).join(', ')}`;
  const target = cursor === null ? undefined : layout.targets[cursor];
  const step = layout.targets.length > 1 ? layout.plot.width / layout.targets.length : layout.plot.width;

  return (
    <figure data-testid={testId} className="flex flex-col gap-2">
      <figcaption className="font-medium text-sm">{title}</figcaption>
      {model.series.length > 1 ? (
        <ul data-testid={`${testId}-legend`} className="flex flex-wrap gap-3 text-xs">
          {model.series.map((series, index) => (
            <li key={series.id}>
              <button
                type="button"
                data-testid={`${testId}-legend-item`}
                aria-pressed={!hidden.has(series.id)}
                onClick={() => dispatch('toggleSeries', { id: series.id })}
                className="flex items-center gap-1 aria-[pressed=false]:opacity-50"
              >
                <svg width="16" height="8" aria-hidden="true" className="shrink-0">
                  <line
                    x1="0"
                    y1="4"
                    x2="16"
                    y2="4"
                    strokeWidth="2"
                    strokeDasharray={kind === 'line' ? DASHES[slot(index)] : undefined}
                    className={STROKE[slot(index)]}
                  />
                </svg>
                <span className={`sr-only ${SWATCH[slot(index)]}`} />
                {seriesName(index)}
              </button>
            </li>
          ))}
        </ul>
      ) : null}
      {horizontal ? (
        <div
          role="img"
          aria-label={name}
          // biome-ignore lint/a11y/noNoninteractiveTabindex: the chart is one tab stop with a keyboard cursor (R18)
          tabIndex={0}
          onKeyDown={onKeyDown}
          onBlur={() => setCursor(null)}
          className="focus-visible:outline-2 focus-visible:outline-primary"
        >
          <HorizontalBars
            model={model}
            stacked={stacked}
            testId={testId}
            fills={FILL}
            text={(xIndex) => xText(model.xValues[xIndex])}
            valueText={valueText}
            cursor={cursor}
            onCursor={setCursor}
            onChoose={choose}
          />
        </div>
      ) : (
        <div ref={ref} className={`${HEIGHT_CLASS[height]} relative w-full`}>
          <svg
            role="img"
            aria-label={name}
            // biome-ignore lint/a11y/noNoninteractiveTabindex: the chart is one tab stop with a keyboard cursor (R18)
            tabIndex={0}
            width={width}
            height={pixels}
            onKeyDown={onKeyDown}
            onBlur={() => setCursor(null)}
            className="overflow-visible text-muted-fg focus-visible:outline-2 focus-visible:outline-primary"
          >
            {layout.yTicks.map((tick) => (
              <g key={`y${tick.value}`}>
                <line
                  x1={layout.plot.left}
                  x2={layout.plot.left + layout.plot.width}
                  y1={tick.y}
                  y2={tick.y}
                  className="stroke-border"
                />
                <text
                  x={layout.plot.left - 6}
                  y={tick.y}
                  dy="0.32em"
                  textAnchor="end"
                  className="fill-current text-[10px]"
                >
                  {tick.label}
                </text>
              </g>
            ))}
            {layout.xTicks.map((tick) => (
              <text
                key={`x${tick.xIndex}`}
                x={tick.x}
                y={layout.plot.top + layout.plot.height + 16}
                textAnchor="middle"
                className="fill-current text-[10px]"
              >
                {tick.label ?? empty}
              </text>
            ))}
            <line
              x1={layout.plot.left}
              x2={layout.plot.left + layout.plot.width}
              y1={layout.baseline}
              y2={layout.baseline}
              className="stroke-muted-fg"
            />
            {layout.series.map((series) =>
              series.bars !== undefined ? (
                <g key={series.id} data-testid={`${testId}-series`} className={FILL[slot(series.index)]}>
                  {series.bars.map((bar) => (
                    // biome-ignore lint/a11y/noStaticElementInteractions: the pointer twin of the chart's keyboard cursor (R18, R20)
                    <rect
                      key={bar.xIndex}
                      data-testid={`${testId}-mark`}
                      data-x={keyText(model.xValues[bar.xIndex])}
                      x={bar.x}
                      y={bar.y}
                      width={bar.width}
                      height={bar.height}
                      onClick={() => choose(bar.xIndex)}
                      onPointerEnter={() => setCursor(bar.xIndex)}
                      className="cursor-pointer"
                    />
                  ))}
                </g>
              ) : (
                <path
                  key={series.id}
                  data-testid={`${testId}-series`}
                  d={series.path ?? ''}
                  fill={kind === 'area' ? undefined : 'none'}
                  fillOpacity={kind === 'area' ? 0.25 : undefined}
                  strokeWidth="2"
                  strokeDasharray={kind === 'line' ? DASHES[slot(series.index)] : undefined}
                  className={`${STROKE[slot(series.index)]} ${kind === 'area' ? FILL[slot(series.index)] : ''}`}
                />
              ),
            )}
            {kind === 'bar'
              ? null
              : layout.targets.map((mark) => (
                  // biome-ignore lint/a11y/noStaticElementInteractions: the pointer twin of the chart's keyboard cursor (R18, R20)
                  <rect
                    key={mark.xIndex}
                    data-testid={`${testId}-mark`}
                    data-x={keyText(model.xValues[mark.xIndex])}
                    x={mark.x - step / 2}
                    y={layout.plot.top}
                    width={step}
                    height={layout.plot.height}
                    fill="transparent"
                    onClick={() => choose(mark.xIndex)}
                    onPointerEnter={() => setCursor(mark.xIndex)}
                    className="cursor-pointer"
                  />
                ))}
            {target === undefined ? null : (
              <line
                data-testid={`${testId}-cursor`}
                x1={target.x}
                x2={target.x}
                y1={layout.plot.top}
                y2={layout.plot.top + layout.plot.height}
                className="stroke-fg"
                strokeDasharray="2 2"
              />
            )}
          </svg>
        </div>
      )}
      <div aria-live="polite" data-testid={`${testId}-readout`} className="min-h-4 text-muted-fg text-xs">
        {cursorText}
      </div>
      {model.truncated === null ? null : (
        <p data-testid={`${testId}-truncated`} className="text-muted-fg text-xs">
          {t('blocks.chart.truncated', {
            shown: model.truncated.points.shown,
            total: model.truncated.points.total,
            series: model.truncated.series.shown,
            seriesTotal: model.truncated.series.total,
          })}
        </p>
      )}
      <div>
        <Button
          testId={`${testId}-table-toggle`}
          variant="ghost"
          size="sm"
          aria-expanded={tableShown}
          onClick={() => setTableShown((current) => !current)}
        >
          {t(tableShown ? 'blocks.chart.hideTable' : 'blocks.chart.showTable')}
        </Button>
      </div>
      <table data-testid={`${testId}-table`} className={tableShown ? 'w-full border-collapse text-sm' : 'sr-only'}>
        <caption className="sr-only">{title}</caption>
        <thead>
          <tr>
            <th scope="col" className="border-border border-b px-2 py-1 text-left font-medium">
              {t('blocks.chart.x')}
            </th>
            {model.series.map((series, index) => (
              <th key={series.id} scope="col" className="border-border border-b px-2 py-1 text-right font-medium">
                {seriesName(index)}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {model.xValues.map((value, xIndex) => (
            // biome-ignore lint/suspicious/noArrayIndexKey: x values are positional, and a key may repeat as text
            <tr key={xIndex}>
              <th scope="row" className="border-border border-b px-2 py-1 text-left font-normal">
                {xText(value)}
              </th>
              {model.series.map((series, index) => (
                <td key={series.id} className="border-border border-b px-2 py-1 text-right tabular-nums">
                  {valueText(index, xIndex)}
                </td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
    </figure>
  );
}

function keyText(value: XValue | undefined): string {
  return value === undefined || value.key === null || value.key === undefined ? '' : String(value.key);
}

export type { ChartKind };
