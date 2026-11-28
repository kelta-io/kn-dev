/**
 * `kn.chart`'s layout (kn-dev spec p2/43 R16, R22): a pure function from the series model and a
 * size to marks, ticks and paths, which the web renderer draws as inline SVG (no chart library,
 * C8). A line or area series is one path string, so the DOM stays bounded at any point count.
 * No DOM, no React: text is never measured, the margins are fixed.
 */
import type { CalendarUnit } from '../date-range/model.ts';
import { type LocalTime, localTime } from '../date-range/zone.ts';
import { dateTimeFormat, formatValue, type ValueFormat } from '../format/value.ts';
import type { ChartKey, ChartKind, ChartModel } from './model.ts';

export interface ChartSize {
  readonly width: number;
  readonly height: number;
}

export interface ChartLayoutOptions {
  readonly kind: ChartKind;
  /** Bar and area only. */
  readonly stacked?: boolean | undefined;
  readonly timeZone: string;
  readonly locale: string;
  /** The source answer's `timeBucket` (R6), when it has one. */
  readonly bucket?: CalendarUnit | undefined;
  /** Series ids the legend hid (R19): not drawn, not in the y domain. */
  readonly hidden?: ReadonlySet<string> | undefined;
  /** The y tick format; default the first shown series' format, else `number`. */
  readonly yFormat?: ValueFormat | undefined;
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
  /** Null for the null key: the renderer shows `kn.chart.empty-key`. */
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
  /** The x value's raw key (`data-x`, drill-through). */
  readonly xKey: ChartKey;
  readonly value: number;
}

export interface SeriesLayout {
  /** The index in `model.series`. */
  readonly index: number;
  readonly id: string;
  /** Line and area: one SVG path `d`; a gap starts a new `M`. */
  readonly path?: string | undefined;
  /** Line and area: the y of each x value's point (its stacked top), null for a gap; for the focus cursor. */
  readonly points?: readonly (number | null)[] | undefined;
  /** Bar: one rectangle per drawn value; none for a null. */
  readonly bars?: readonly Bar[] | undefined;
}

export interface Target {
  readonly xIndex: number;
  readonly x: number;
}

export interface ChartLayout {
  readonly plot: Plot;
  readonly xTicks: readonly XTick[];
  readonly yTicks: readonly YTick[];
  readonly series: readonly SeriesLayout[];
  /** One per x value, for pointer and keyboard (R18, R20). */
  readonly targets: readonly Target[];
  /** The y of the value 0. */
  readonly baseline: number;
  /** The tick label unit used on a time axis; null on a category axis. */
  readonly bucket: CalendarUnit | null;
}

export const MARGIN = { top: 8, right: 12, bottom: 24, left: 48 } as const;
/** About one x tick per this many pixels. */
const X_TICK_SPACING = 72;
/** About one y tick per this many pixels. */
const Y_TICK_SPACING = 40;

const round = (value: number) => Math.round(value * 100) / 100;

/** The smallest gap between consecutive instants, as a bucket unit (R16, when the source names none). */
export function inferBucket(times: readonly number[]): CalendarUnit {
  let gap = Number.POSITIVE_INFINITY;
  for (let i = 1; i < times.length; i += 1) {
    const step = (times[i] as number) - (times[i - 1] as number);
    if (step > 0 && step < gap) gap = step;
  }
  const hour = 3_600_000;
  const day = 24 * hour;
  // Slack below each unit's shortest length, so a 23-hour DST day is still a day, a 28-day month a month.
  if (gap < 50 * 60_000) return 'minute';
  if (gap < 20 * hour) return 'hour';
  if (gap < 6 * day) return 'day';
  if (gap < 27 * day) return 'week';
  if (gap < 85 * day) return 'month';
  if (gap < 360 * day) return 'quarter';
  return gap === Number.POSITIVE_INFINITY ? 'day' : 'year';
}

const RANK: Readonly<Record<CalendarUnit, number>> = {
  minute: 0,
  hour: 1,
  day: 2,
  week: 3,
  month: 4,
  quarter: 5,
  year: 6,
};

interface Candidate {
  readonly unit: CalendarUnit;
  readonly starts: (local: LocalTime) => boolean;
}

const dayStart = (l: LocalTime) => l.hour === 0 && l.minute === 0 && l.second === 0;
const monthStart = (l: LocalTime) => l.day === 1 && dayStart(l);
/** Tick steps, finest first; each tick is a boundary of its step. */
const CANDIDATES: readonly Candidate[] = [
  ...[1, 5, 15, 30].map((k) => ({
    unit: 'minute' as const,
    starts: (l: LocalTime) => l.second === 0 && l.minute % k === 0,
  })),
  ...[1, 3, 6, 12].map((k) => ({
    unit: 'hour' as const,
    starts: (l: LocalTime) => l.second === 0 && l.minute === 0 && l.hour % k === 0,
  })),
  { unit: 'day', starts: dayStart },
  ...[1, 3, 6].map((k) => ({
    unit: 'month' as const,
    starts: (l: LocalTime) => monthStart(l) && (l.month - 1) % k === 0,
  })),
  ...[1, 5, 10, 50, 100].map((k) => ({
    unit: 'year' as const,
    starts: (l: LocalTime) => monthStart(l) && l.month === 1 && l.year % k === 0,
  })),
];

function timeLabel(time: number, local: LocalTime, unit: CalendarUnit, options: ChartLayoutOptions): string {
  const zone = { timeZone: options.timeZone };
  switch (unit) {
    case 'minute':
    case 'hour':
      return dateTimeFormat(
        options.locale,
        dayStart(local) ? { ...zone, month: 'short', day: 'numeric' } : { ...zone, hour: 'numeric', minute: '2-digit' },
      ).format(time);
    case 'day':
    case 'week':
      return dateTimeFormat(options.locale, { ...zone, month: 'short', day: 'numeric' }).format(time);
    case 'month':
    case 'quarter':
      return dateTimeFormat(options.locale, { ...zone, month: 'short', year: 'numeric' }).format(time);
    case 'year':
      return dateTimeFormat(options.locale, { ...zone, year: 'numeric' }).format(time);
  }
}

function strided(count: number, max: number): number[] {
  const step = Math.ceil(count / max);
  const indexes: number[] = [];
  for (let i = 0; i < count; i += step) indexes.push(i);
  return indexes;
}

/** Tick indexes on a time axis: every x value when they fit, else the finest step whose boundaries fit. */
function timeTickIndexes(locals: readonly LocalTime[], bucket: CalendarUnit, max: number): number[] {
  if (locals.length <= max) return locals.map((_, i) => i);
  for (const candidate of CANDIDATES) {
    // Week buckets start on days and quarters on months: ticks may be those boundaries.
    const floor = bucket === 'week' ? 'day' : bucket === 'quarter' ? 'month' : bucket;
    if (RANK[candidate.unit] < RANK[floor]) continue;
    const indexes: number[] = [];
    for (let i = 0; i < locals.length && indexes.length <= max; i += 1) {
      if (candidate.starts(locals[i] as LocalTime)) indexes.push(i);
    }
    if (indexes.length >= 2 && indexes.length <= max) return indexes;
  }
  return strided(locals.length, max);
}

function niceStep(span: number, count: number): number {
  const raw = span / Math.max(1, count);
  const power = 10 ** Math.floor(Math.log10(raw));
  const fraction = raw / power;
  return (fraction <= 1 ? 1 : fraction <= 2 ? 2 : fraction <= 5 ? 5 : 10) * power;
}

const clean = (value: number) => Number(value.toPrecision(12));

/** Marks, ticks and paths for `model` at `size` (R16, R22). */
export function chartLayout(model: ChartModel, size: ChartSize, options: ChartLayoutOptions): ChartLayout {
  const plot: Plot = {
    left: MARGIN.left,
    top: MARGIN.top,
    width: Math.max(0, size.width - MARGIN.left - MARGIN.right),
    height: Math.max(0, size.height - MARGIN.top - MARGIN.bottom),
  };
  const count = model.xValues.length;
  const shown = model.series
    .map((series, index) => ({ series, index }))
    .filter(({ series }) => !options.hidden?.has(series.id));
  const stacked = options.stacked === true && options.kind !== 'line';

  // The y domain: 0 always in it; stacked kinds by their positive and negative sums.
  let low = 0;
  let high = 0;
  const positive = new Float64Array(count);
  const negative = new Float64Array(count);
  for (const { series } of shown) {
    series.values.forEach((value, i) => {
      if (value === null) return;
      if (stacked) {
        if (value >= 0) positive[i] = (positive[i] as number) + value;
        else negative[i] = (negative[i] as number) + value;
      } else {
        if (value < low) low = value;
        if (value > high) high = value;
      }
    });
  }
  if (stacked) {
    for (let i = 0; i < count; i += 1) {
      low = Math.min(low, negative[i] as number);
      high = Math.max(high, positive[i] as number);
    }
  }
  if (high === low) high = low + 1;
  const step = niceStep(high - low, Math.max(2, Math.floor(plot.height / Y_TICK_SPACING)));
  const yMin = clean(Math.floor(low / step) * step);
  const yMax = clean(Math.ceil(high / step) * step);
  const yOf = (value: number) => plot.top + plot.height - ((value - yMin) / (yMax - yMin)) * plot.height;
  const baseline = round(yOf(0));
  const yFormat = options.yFormat ?? shown[0]?.series.format ?? { kind: 'number' as const };
  const context = { locale: options.locale, timeZone: options.timeZone };
  const yTicks: YTick[] = [];
  for (let k = Math.round(yMin / step); k <= Math.round(yMax / step); k += 1) {
    const value = clean(k * step);
    yTicks.push({ y: round(yOf(value)), value, label: formatValue(value, yFormat, context) });
  }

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

  // Ticks.
  const maxTicks = Math.max(2, Math.floor(plot.width / X_TICK_SPACING));
  let bucket: CalendarUnit | null = null;
  let xTicks: XTick[];
  if (count > 0 && times.every((time) => time !== null)) {
    const instants = times as number[];
    bucket = options.bucket ?? inferBucket(instants);
    const locals = instants.map((time) => localTime(time, options.timeZone));
    const unit = bucket;
    xTicks = timeTickIndexes(locals, unit, maxTicks).map((i) => ({
      x: (targets[i] as Target).x,
      xIndex: i,
      label: timeLabel(instants[i] as number, locals[i] as LocalTime, unit, options),
    }));
  } else {
    const indexes = count <= maxTicks ? model.xValues.map((_, i) => i) : strided(count, maxTicks);
    xTicks = indexes.map((i) => ({ x: (targets[i] as Target).x, xIndex: i, label: model.xValues[i]?.label ?? null }));
  }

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
  const series: SeriesLayout[] = shown.map(({ series: one, index }, position) => {
    if (options.kind === 'bar') {
      const bars: Bar[] = [];
      one.values.forEach((value, i) => {
        if (value === null) return;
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
          xKey: (model.xValues[i] as { key: ChartKey }).key,
          value,
        });
      });
      return { index, id: one.id, bars };
    }
    const points: (number | null)[] = [];
    const bases: (number | null)[] = [];
    one.values.forEach((value, i) => {
      if (value === null) {
        points.push(null);
        bases.push(null);
        return;
      }
      const [from, to] = stackOf(value, i);
      points.push(round(yOf(to)));
      bases.push(round(yOf(from)));
    });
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
    return { index, id: one.id, path: parts.join(''), points };
  });

  return { plot, xTicks, yTicks, series, targets, baseline, bucket };
}
