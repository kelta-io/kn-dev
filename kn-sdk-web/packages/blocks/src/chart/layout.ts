/**
 * `kn.chart`'s geometry (kn-dev spec p2/43 R16, R22; p2/46 R25): a pure function from the core's
 * model (`render-models/kn.chart.v1`) and a measured size to pixels: which of the core's tick
 * choices fit, the marks and one path per line or area series, which the web renderer draws as
 * inline SVG (no chart library, C8). The series, the ticks and their labels are the core's; only
 * the pixels are decided here. No DOM, no React: text is never measured, the margins are fixed.
 */
import type { RenderModelChart } from '@kn/protocol';

/** The model once its source answered. */
export type ReadyChart = Extract<RenderModelChart, { data: 'ready' }>;
export type ChartKind = 'bar' | 'line' | 'area';

export interface ChartSize {
  readonly width: number;
  readonly height: number;
}

export interface ChartGeometryOptions {
  readonly kind: ChartKind;
  /** Bar and area only. */
  readonly stacked?: boolean | undefined;
}

export interface Plot {
  readonly left: number;
  readonly top: number;
  readonly width: number;
  readonly height: number;
}

export interface XTick {
  readonly x: number;
  readonly xIndex: number;
  /** Null for the empty key: the renderer shows `blocks.chart.emptyKey`. */
  readonly label: string | null;
}

export interface YTick {
  readonly y: number;
  readonly value: number;
  readonly label: string;
}

export interface Bar {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
  readonly xIndex: number;
  readonly value: number;
}

export interface SeriesGeometry {
  /** The index in `model.series`. */
  readonly index: number;
  readonly id: string;
  /** Line and area: one SVG path `d`; a gap starts a new `M`. */
  readonly path?: string | undefined;
  /** Bar: one rectangle per drawn value; none for a null. */
  readonly bars?: readonly Bar[] | undefined;
}

export interface Target {
  readonly xIndex: number;
  readonly x: number;
}

export interface ChartGeometry {
  readonly plot: Plot;
  readonly xTicks: readonly XTick[];
  readonly yTicks: readonly YTick[];
  readonly series: readonly SeriesGeometry[];
  /** One per x value, for pointer and keyboard (R18, R20). */
  readonly targets: readonly Target[];
  /** The y of the value 0. */
  readonly baseline: number;
}

export const MARGIN = { top: 8, right: 12, bottom: 24, left: 48 } as const;
/** About one x tick per this many pixels. */
const X_TICK_SPACING = 72;
/** About one y tick per this many pixels. */
const Y_TICK_SPACING = 40;

const round = (value: number) => Math.round(value * 100) / 100;

function strided(count: number, max: number): number[] {
  const step = Math.ceil(count / max);
  const indexes: number[] = [];
  for (let i = 0; i < count; i += step) indexes.push(i);
  return indexes;
}

/** The x ticks that fit: the core's first step with no more than `max` ticks, else every n-th x value. */
export function xTickIndexes(axis: ReadyChart['xAxis'], count: number, max: number): readonly number[] {
  for (const step of axis.steps) {
    if (step.length <= max) return step;
  }
  return strided(count, max);
}

/** The y scale that fits: the core's scale for the tick count the plot height takes (2 to 8). */
export function yScaleFor(
  scales: ReadyChart['yScales'],
  plotHeight: number,
): ReadyChart['yScales'][number] | undefined {
  const count = Math.min(8, Math.max(2, Math.floor(plotHeight / Y_TICK_SPACING)));
  return scales.find((scale) => scale.count === count) ?? scales[scales.length - 1];
}

/** Pixels for `model` at `size` (R16, R22). */
export function chartGeometry(model: ReadyChart, size: ChartSize, options: ChartGeometryOptions): ChartGeometry {
  const plot: Plot = {
    left: MARGIN.left,
    top: MARGIN.top,
    width: Math.max(0, size.width - MARGIN.left - MARGIN.right),
    height: Math.max(0, size.height - MARGIN.top - MARGIN.bottom),
  };
  const count = model.xValues.length;
  const hidden = new Set(model.hidden);
  const shown = model.series.map((series, index) => ({ series, index })).filter(({ series }) => !hidden.has(series.id));
  const stacked = options.stacked === true && options.kind !== 'line';

  const scale = yScaleFor(model.yScales, plot.height);
  const yMin = scale?.min ?? 0;
  const yMax = scale === undefined || scale.max === scale.min ? yMin + 1 : scale.max;
  const yOf = (value: number) => plot.top + plot.height - ((value - yMin) / (yMax - yMin)) * plot.height;
  const baseline = round(yOf(0));
  const yTicks: YTick[] = (scale?.ticks ?? []).map((tick) => ({
    y: round(yOf(tick.value)),
    value: tick.value,
    label: tick.label,
  }));

  // x positions: bands for bars and categories, a linear time scale for lines and areas in time.
  const band = count === 0 ? 0 : plot.width / count;
  const times = model.xValues.map((x) => x.time);
  const linearTime = options.kind !== 'bar' && count > 1 && times.every((time) => time !== null);
  const first = times[0] ?? 0;
  const last = times[count - 1] ?? 0;
  const xOf = (i: number): number =>
    linearTime && last > first
      ? plot.left + (((times[i] as number) - first) / (last - first)) * plot.width
      : plot.left + band * (i + 0.5);
  const targets: Target[] = model.xValues.map((_, i) => ({ xIndex: i, x: round(xOf(i)) }));

  const maxTicks = Math.max(2, Math.floor(plot.width / X_TICK_SPACING));
  const xTicks: XTick[] = xTickIndexes(model.xAxis, count, maxTicks)
    .filter((i) => i < count)
    .map((i) => ({ x: (targets[i] as Target).x, xIndex: i, label: model.xAxis.labels[i] ?? null }));

  // Marks.
  const positiveBase = new Float64Array(count);
  const negativeBase = new Float64Array(count);
  const stackOf = (value: number, i: number): [number, number] => {
    if (!stacked) return [0, value];
    const bases = value >= 0 ? positiveBase : negativeBase;
    const base = bases[i] as number;
    bases[i] = base + value;
    return [base, base + value];
  };
  const inner = band * 0.8;
  const barWidth = stacked || shown.length === 0 ? inner : inner / shown.length;
  const series: SeriesGeometry[] = shown.map(({ series: one, index }, position) => {
    if (options.kind === 'bar') {
      const bars: Bar[] = [];
      one.values.forEach((value, i) => {
        if (value === null || i >= count) return;
        const [from, to] = stackOf(value, i);
        const y0 = yOf(from);
        const y1 = yOf(to);
        const x = plot.left + band * i + band * 0.1 + (stacked ? 0 : position * barWidth);
        bars.push({
          x: round(x),
          y: round(Math.min(y0, y1)),
          width: round(barWidth),
          height: round(Math.abs(y1 - y0)),
          xIndex: i,
          value,
        });
      });
      return { index, id: one.id, bars };
    }
    const points: (number | null)[] = [];
    const bases: (number | null)[] = [];
    for (let i = 0; i < count; i += 1) {
      const value = one.values[i] ?? null;
      if (value === null) {
        points.push(null);
        bases.push(null);
        continue;
      }
      const [from, to] = stackOf(value, i);
      points.push(round(yOf(to)));
      bases.push(round(yOf(from)));
    }
    const parts: string[] = [];
    let run: number[] = [];
    const flush = () => {
      if (run.length === 0) return;
      const top = run.map((i, n) => `${n === 0 ? 'M' : 'L'}${round(xOf(i))},${points[i]}`).join('');
      if (options.kind === 'area') {
        const bottom = [...run]
          .reverse()
          .map((i) => `L${round(xOf(i))},${bases[i]}`)
          .join('');
        parts.push(`${top}${bottom}Z`);
      } else {
        parts.push(run.length === 1 ? `${top}h0` : top);
      }
      run = [];
    };
    for (let i = 0; i < count; i += 1) {
      if (points[i] === null) flush();
      else run.push(i);
    }
    flush();
    return { index, id: one.id, path: parts.join('') };
  });

  return { plot, xTicks, yTicks, series, targets, baseline };
}
