/**
 * `kn.chart`, the web renderer (kn-dev spec p2/43 R13–R22, p2/46 R25, p11/04 R26–R31): the core's
 * model (what is drawn and how it is stacked, the series, the x values with their texts, the
 * summary, the tick choices, the hidden series) drawn as inline SVG with no chart library (C8) at
 * the pixels the core's `chartGeometry` gives, as horizontal bars (`HorizontalBars.tsx`) or as a
 * ring (`Share.tsx`). Every text is a text node of a formatted value (R21); no data reaches an
 * attribute that loads a URL. The legend sends `toggleSeries {id}`; a chosen bar or point sends
 * `select {key}`, or `drill {x, series}` where it opens records.
 */

import type { RenderModelChart } from '@kn/protocol';
import { Button, cn, ErrorMessage, Skeleton, useT } from '@kn/ui';
import {
  Fragment,
  type KeyboardEvent,
  type ReactNode,
  type RefObject,
  useContext,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from 'react';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';
import { CoreRuntimeContext } from '../view-runtime/runtime.ts';
import { HorizontalBars } from './HorizontalBars.tsx';
import type { ReadyChart } from './model.ts';
import { PATTERNED, PatternTiles, patternsOf } from './Patterns.tsx';
import { ShareRing } from './Share.tsx';

/** The points of a line between two gaps, each a stroke of no length: a dot, once its ends are round. */
const alone = (path: string): string => path.match(/M[^MLh]+h0/g)?.join('') ?? '';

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

/** A scatter's dot, by series: circle, square, diamond, triangle. */
function dot(index: number, x: number, y: number): string {
  const at = (dx: number, dy: number) => `${x + dx},${y + dy}`;
  switch (index % 4) {
    case 1:
      return `M${at(-3.5, -3.5)}h7v7h-7Z`;
    case 2:
      return `M${at(0, -5)}L${at(5, 0)}L${at(0, 5)}L${at(-5, 0)}Z`;
    case 3:
      return `M${at(0, -4.5)}L${at(4.5, 3.5)}L${at(-4.5, 3.5)}Z`;
    default:
      return `M${at(-4, 0)}a4,4 0 1 0 8,0a4,4 0 1 0 -8,0Z`;
  }
}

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

/** `kn.chart` in a view: a chart of a view source (kn-dev spec p2/43). */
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
      up={(props.measures as readonly { readonly label?: unknown }[] | undefined)?.[1]?.label}
      dispatch={dispatch}
      testId={testId}
    />
  );
}

interface FigureProps {
  readonly model: ReadyChart;
  readonly title: string;
  readonly height: ChartHeight;
  /** A scatter's second measure, by its label. */
  readonly up: unknown;
  readonly dispatch: (name: string, payload?: unknown) => void;
  readonly testId: string;
}

function ChartFigure({ model, title, height, up, dispatch, testId }: FigureProps): ReactNode {
  const t = useT();
  const [ref, width] = useWidth();
  const [cursor, setCursor] = useState<number | null>(null);
  const [tableShown, setTableShown] = useState(false);
  const pixels = CHART_HEIGHTS[height];
  const core = useContext(CoreRuntimeContext);
  const layout = useMemo(() => core?.chartGeometry(model, { width, height: pixels }), [core, model, width, pixels]);
  const tiles = useId();
  const { kind, share, across, reference } = model;
  const hidden = new Set(model.hidden);
  const empty = t('blocks.chart.emptyKey');
  const seriesName = (index: number) => model.series[index]?.label ?? empty;
  const xText = (value: XValue | undefined): string => (value === undefined ? '' : (value.text ?? empty));
  const valueText = (seriesIndex: number, xIndex: number): string => {
    const series = model.series[seriesIndex];
    const text = series?.texts[xIndex] ?? '';
    // A percent stack and a ring say each value's part beside it.
    const part = series?.shares?.[xIndex] ?? share?.parts.find((one) => one.xIndex === xIndex)?.percent;
    return part === undefined || part === null ? text : `${text} (${part})`;
  };
  const referenceText =
    reference === undefined
      ? ''
      : `${reference.label ?? t(`blocks.chart.reference.${reference.kind}`)}: ${reference.text}`;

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

  const summary = t('blocks.chart.summary', {
    title,
    kind: t(`blocks.chart.kind.${model.summary.kind}`),
    series: model.summary.series.map((label) => (typeof label === 'string' ? label : empty)).join(', '),
    count: model.summary.pointCount,
    first: xText(model.xValues[0]),
    last: xText(model.xValues.at(-1)),
  });
  const name = reference === undefined ? summary : `${summary}. ${referenceText}`;

  function choose(xIndex: number, series?: string): void {
    const value = model.xValues[xIndex];
    if (value === undefined) return;
    if (model.drill === true) dispatch('drill', { x: xIndex, ...(series === undefined ? {} : { series }) });
    else dispatch('select', { key: value.key ?? null });
  }

  function onKeyDown(event: KeyboardEvent<Element>): void {
    const last = (across?.values ?? model.xValues).length - 1;
    const at = cursor ?? -1;
    const moves: Readonly<Record<string, number>> = {
      ArrowRight: Math.min(last, at + 1),
      ArrowLeft: Math.max(0, at <= 0 ? 0 : at - 1),
      ...(model.orientation === 'horizontal' || share !== undefined
        ? { ArrowDown: Math.min(last, at + 1), ArrowUp: Math.max(0, at - 1) }
        : {}),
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
  const acrossName = across?.label ?? t('blocks.chart.x');
  const upName = typeof up === 'string' ? up : seriesName(0);
  const valuesAt = (xIndex: number): string => {
    if (across === undefined) {
      return shown.map(({ index }) => `${seriesName(index)} ${valueText(index, xIndex)}`).join(', ');
    }
    const one = shown.find(({ series }) => series.values[xIndex] != null);
    return [`${acrossName} ${across.texts[xIndex] ?? ''}`]
      .concat(one === undefined ? [] : `${upName} ${valueText(one.index, xIndex)}`)
      .concat(one === undefined || model.series.length < 2 ? [] : seriesName(one.index))
      .join(', ');
  };
  const cursorText = cursor === null ? '' : `${xText(model.xValues[cursor])}: ${valuesAt(cursor)}`;
  const patterns = patternsOf(tiles, share?.parts.length ?? model.series.length);
  const fill = (index: number) => cn(FILL[slot(index)], patterns.has(index) && PATTERNED);
  /** The chart is one tab stop with a keyboard cursor (R18), whatever draws it. */
  const stop = {
    role: 'img',
    'aria-label': name,
    tabIndex: 0,
    onKeyDown,
    onBlur: () => setCursor(null),
  } as const;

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
                  {kind === 'scatter' ? (
                    <path
                      d={dot(index, 8, 4)}
                      className={FILL[slot(index)]}
                      transform="translate(2.4 1.2) scale(0.7)"
                    />
                  ) : null}
                  {patterns.has(index) && (kind === 'bar' || kind === 'area') ? (
                    <rect
                      width="16"
                      height="8"
                      style={patterns.style(index)}
                      className={cn('hidden print:inline forced-colors:inline', fill(index))}
                    />
                  ) : null}
                  <line
                    x1="0"
                    y1="4"
                    x2="16"
                    y2="4"
                    strokeWidth="2"
                    strokeDasharray={kind === 'line' ? DASHES[slot(index)] : undefined}
                    className={cn(
                      STROKE[slot(index)],
                      kind === 'scatter' && 'hidden',
                      (kind === 'bar' || kind === 'area') && patterns.has(index) && 'print:hidden forced-colors:hidden',
                    )}
                  />
                </svg>
                <span className={`sr-only ${SWATCH[slot(index)]}`} />
                {seriesName(index)}
              </button>
            </li>
          ))}
        </ul>
      ) : null}
      <PatternTiles id={tiles} count={share?.parts.length ?? model.series.length} fills={FILL} />
      {layout === undefined ? (
        <Skeleton testId={`${testId}-loading`} className={`${HEIGHT_CLASS[height]} w-full`} />
      ) : layout.rows !== undefined ? (
        <div {...stop} className="focus-visible:outline-2 focus-visible:outline-primary">
          <HorizontalBars
            model={model}
            rows={layout.rows}
            reference={layout.reference?.at}
            patterns={patterns}
            testId={testId}
            fills={FILL}
            text={(xIndex) => xText(model.xValues[xIndex])}
            valueText={valueText}
            cursor={cursor}
            onCursor={setCursor}
            onChoose={choose}
          />
        </div>
      ) : layout.ring !== undefined && share !== undefined ? (
        <div {...stop} ref={ref} className="focus-visible:outline-2 focus-visible:outline-primary">
          <ShareRing
            share={share}
            ring={layout.ring}
            width={width}
            height={pixels}
            patterns={patterns}
            fills={FILL}
            testId={testId}
            cursor={cursor}
            onCursor={setCursor}
            onChoose={choose}
          />
        </div>
      ) : (
        <div ref={ref} className={`${HEIGHT_CLASS[height]} relative w-full`}>
          <svg
            {...stop}
            role="img"
            aria-label={name}
            width={width}
            height={pixels}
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
              series.path !== undefined ? (
                <Fragment key={series.id}>
                  <path
                    data-testid={`${testId}-series`}
                    d={series.path}
                    fill={kind === 'area' ? undefined : 'none'}
                    fillOpacity={kind === 'area' ? 0.25 : undefined}
                    strokeWidth="2"
                    strokeDasharray={kind === 'line' ? DASHES[slot(series.index)] : undefined}
                    className={cn(STROKE[slot(series.index)], kind === 'area' && fill(series.index))}
                    style={kind === 'area' ? patterns.style(series.index) : undefined}
                  />
                  {alone(series.path) === '' ? null : (
                    <path
                      data-testid={`${testId}-alone`}
                      d={alone(series.path)}
                      fill="none"
                      strokeWidth="6"
                      strokeLinecap="round"
                      className={STROKE[slot(series.index)]}
                    />
                  )}
                </Fragment>
              ) : (
                <g
                  key={series.id}
                  data-testid={`${testId}-series`}
                  className={series.points === undefined ? fill(series.index) : FILL[slot(series.index)]}
                  style={series.points === undefined ? patterns.style(series.index) : undefined}
                >
                  {series.bars?.map((bar) => (
                    // biome-ignore lint/a11y/noStaticElementInteractions: the pointer twin of the chart's keyboard cursor (R18, R20)
                    <rect
                      key={bar.xIndex}
                      data-testid={`${testId}-mark`}
                      data-x={keyText(model.xValues[bar.xIndex])}
                      x={bar.x}
                      y={bar.y}
                      width={bar.width}
                      height={bar.height}
                      onClick={() => choose(bar.xIndex, series.id)}
                      onPointerEnter={() => setCursor(bar.xIndex)}
                      className="cursor-pointer"
                    />
                  ))}
                  {series.points?.map((point) => (
                    // biome-ignore lint/a11y/noStaticElementInteractions: the pointer twin of the chart's keyboard cursor (R18, R20)
                    <path
                      key={point.xIndex}
                      data-testid={`${testId}-mark`}
                      data-x={keyText(model.xValues[point.xIndex])}
                      d={dot(series.index, point.x, point.y)}
                      fillOpacity={cursor === point.xIndex ? 1 : 0.7}
                      strokeWidth={cursor === point.xIndex ? 2 : 1}
                      onClick={() => choose(point.xIndex, series.id)}
                      onPointerEnter={() => setCursor(point.xIndex)}
                      className={cn('cursor-pointer', cursor === point.xIndex ? 'stroke-fg' : 'stroke-surface')}
                    />
                  ))}
                </g>
              ),
            )}
            {kind === 'line' || kind === 'area'
              ? layout.targets.map((mark) => (
                  // biome-ignore lint/a11y/noStaticElementInteractions: the pointer twin of the chart's keyboard cursor (R18, R20)
                  <rect
                    key={mark.xIndex}
                    data-testid={`${testId}-mark`}
                    data-x={keyText(model.xValues[mark.xIndex])}
                    x={mark.x - layout.plot.width / layout.targets.length / 2}
                    y={layout.plot.top}
                    width={layout.plot.width / layout.targets.length}
                    height={layout.plot.height}
                    fill="transparent"
                    onClick={() => choose(mark.xIndex)}
                    onPointerEnter={() => setCursor(mark.xIndex)}
                    className="cursor-pointer"
                  />
                ))
              : null}
            {layout.reference === undefined ? null : (
              <g data-testid={`${testId}-reference`} className="pointer-events-none">
                <line
                  x1={layout.plot.left}
                  x2={layout.plot.left + layout.plot.width}
                  y1={layout.reference.y}
                  y2={layout.reference.y}
                  strokeDasharray="6 4"
                  className="stroke-fg"
                />
                <text
                  x={layout.plot.left + layout.plot.width}
                  y={layout.reference.y - 4}
                  textAnchor="end"
                  strokeWidth="3"
                  className="fill-fg stroke-bg text-[10px] [paint-order:stroke]"
                >
                  {referenceText}
                </text>
              </g>
            )}
            {cursor === null || kind === 'scatter'
              ? null
              : layout.targets
                  .slice(cursor, cursor + 1)
                  .map((target) => (
                    <line
                      key="cursor"
                      data-testid={`${testId}-cursor`}
                      x1={target.x}
                      x2={target.x}
                      y1={layout.plot.top}
                      y2={layout.plot.top + layout.plot.height}
                      className="stroke-fg"
                      strokeDasharray="2 2"
                    />
                  ))}
          </svg>
        </div>
      )}
      <div aria-live="polite" data-testid={`${testId}-readout`} className="min-h-4 text-muted-fg text-xs">
        {cursorText}
      </div>
      {across === undefined ? null : (
        <p data-testid={`${testId}-axes`} className="text-muted-fg text-xs">
          {t('blocks.chart.axes', { across: acrossName, up: upName })}
        </p>
      )}
      {/* Sideways bars have no room for the line's words, so they stand under them. */}
      {layout?.rows === undefined || reference === undefined ? null : (
        <p className="text-muted-fg text-xs">{referenceText}</p>
      )}
      {model.instead === undefined ? null : (
        <p data-testid={`${testId}-instead`} className="text-muted-fg text-xs">
          {t(`blocks.chart.instead.${model.instead}`)}
        </p>
      )}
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
            {across === undefined ? null : (
              <th scope="col" className="border-border border-b px-2 py-1 text-right font-medium">
                {acrossName}
              </th>
            )}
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
              {across === undefined ? null : (
                <td className="border-border border-b px-2 py-1 text-right tabular-nums">{across.texts[xIndex]}</td>
              )}
              {model.series.map((series, index) => (
                <td key={series.id} className="border-border border-b px-2 py-1 text-right tabular-nums">
                  {valueText(index, xIndex)}
                </td>
              ))}
            </tr>
          ))}
        </tbody>
        {reference === undefined ? null : (
          <tfoot>
            <tr>
              <th scope="row" className="px-2 py-1 text-left font-normal text-muted-fg">
                {reference.label ?? t(`blocks.chart.reference.${reference.kind}`)}
              </th>
              <td
                colSpan={model.series.length + (across === undefined ? 0 : 1)}
                className="px-2 py-1 text-right text-muted-fg tabular-nums"
              >
                {reference.text}
              </td>
            </tr>
          </tfoot>
        )}
      </table>
    </figure>
  );
}

function keyText(value: XValue | undefined): string {
  return value === undefined || value.key === null || value.key === undefined ? '' : String(value.key);
}
