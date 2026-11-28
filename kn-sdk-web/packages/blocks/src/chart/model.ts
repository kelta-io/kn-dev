/**
 * `kn.chart`'s series model (kn-dev spec p2/43 R13–R15): paths into one source's normalized result
 * become series aligned on one list of x values. Pure: no DOM, no React, no formula per point; the
 * native renderers run the same vectors (`kn-protocol/ui/conformance/chart/`).
 */
import { type RowPath, valueAt } from '../data-table/format.ts';
import type { ValueFormat } from '../format/value.ts';
import { instantMs, numericInput } from '../format/value.ts';

export type ChartKind = 'bar' | 'line' | 'area';
export type XType = 'time' | 'category';
export type NullMode = 'gap' | 'zero';

export interface ChartMeasure {
  /** The path, within a row (or a point), to the value. */
  readonly value: RowPath;
  /** Display text, already resolved from `$message`. */
  readonly label: string;
  readonly format?: ValueFormat | undefined;
}

export interface ChartProps {
  /** The path, from the result root, to the rows array. */
  readonly rows: RowPath;
  /** The path, within a row (or a point), to its x value. */
  readonly x: RowPath;
  readonly xLabel?: RowPath | undefined;
  readonly xType?: XType | undefined;
  /** 1–8 measures. */
  readonly measures: readonly ChartMeasure[];
  /** With exactly one measure: one series per distinct key at this path within a row. */
  readonly seriesBy?: RowPath | undefined;
  /** The series' display text, within a row. */
  readonly seriesLabel?: RowPath | undefined;
  /** When set, each row is one series and its points are at this path. */
  readonly points?: RowPath | undefined;
  readonly kind?: ChartKind | undefined;
  readonly stacked?: boolean | undefined;
  readonly nulls?: NullMode | undefined;
  readonly maxSeries?: number | undefined;
  readonly maxPoints?: number | undefined;
}

/** A key as the source answers it. */
export type ChartKey = string | number | boolean | null;

export interface XValue {
  /** The raw key: what drill-through writes (R20). */
  readonly key: ChartKey;
  /** Display text; null for the null key, which the renderer shows as `kn.chart.empty-key`. */
  readonly label: string | null;
  readonly empty: boolean;
  /** Epoch ms on a time axis; null on a category axis. */
  readonly time: number | null;
}

export interface Series {
  /** Stable within one model: `m<measure>`, `s<n>` (seriesBy) or `r<row>` / `r<row>m<measure>` (points). */
  readonly id: string;
  /** Display text; null when the series key is null (show `kn.chart.empty-key`). */
  readonly label: string | null;
  readonly empty: boolean;
  /** The index of its measure in `props.measures`. */
  readonly measure: number;
  readonly format?: ValueFormat | undefined;
  /** The `seriesBy` key, when split by one. */
  readonly key?: ChartKey | undefined;
  /** Plotted values, aligned with `xValues`: null is a gap (with `nulls: 'zero'`, 0 instead). */
  readonly values: readonly (number | null)[];
  /** The value as the source gave it (number or decimal string), aligned with `xValues`; null when missing or not a number. */
  readonly raw: readonly (number | string | null)[];
}

export interface Truncation {
  readonly series: { readonly shown: number; readonly total: number };
  readonly points: { readonly shown: number; readonly total: number };
}

export interface ChartModel {
  readonly series: readonly Series[];
  readonly xValues: readonly XValue[];
  /** Null when everything is drawn; otherwise the caption `kn.chart.truncated`'s counts. */
  readonly truncated: Truncation | null;
}

export const DEFAULT_MAX_SERIES = 8;
export const LIMIT_MAX_SERIES = 12;
export const DEFAULT_MAX_POINTS = 500;
export const LIMIT_MAX_POINTS = 1000;

function limit(value: number | undefined, fallback: number, max: number): number {
  if (value === undefined || !Number.isFinite(value)) return fallback;
  return Math.min(max, Math.max(1, Math.trunc(value)));
}

function asKey(value: unknown): ChartKey | undefined {
  if (value === undefined || value === null) return null;
  if (typeof value === 'string' || typeof value === 'boolean') return value;
  if (typeof value === 'number') return Number.isFinite(value) ? value : undefined;
  return undefined;
}

/** A key's identity, so `1` and `"1"` stay apart. */
function identity(key: ChartKey): string {
  return key === null ? 'null' : `${typeof key}:${String(key)}`;
}

function labelOf(item: unknown, path: RowPath | undefined, key: ChartKey): string | null {
  if (path !== undefined) {
    const label = valueAt(item, path);
    if (typeof label === 'string' || typeof label === 'number' || typeof label === 'boolean') return String(label);
  }
  return key === null ? null : String(key);
}

interface XEntry {
  key: ChartKey;
  label: string | null;
  time: number | null;
  order: number;
}

interface SeriesEntry {
  id: string;
  label: string | null;
  measure: number;
  key?: ChartKey;
  cells: Map<string, number | string | null>;
}

/** One observation: an x value of a series. */
function observe(
  xs: Map<string, XEntry>,
  series: SeriesEntry,
  item: unknown,
  props: ChartProps,
  time: boolean,
  measure: ChartMeasure,
): void {
  const key = asKey(valueAt(item, props.x));
  if (key === undefined) return;
  let instant: number | null = null;
  let id: string;
  if (time) {
    instant = key === null ? null : instantMs(key);
    if (instant === null) return; // A time axis places only instants.
    id = `t:${instant}`;
  } else {
    id = identity(key);
  }
  if (!xs.has(id)) xs.set(id, { key, label: labelOf(item, props.xLabel, key), time: instant, order: xs.size });
  if (!series.cells.has(id)) series.cells.set(id, numericInput(valueAt(item, measure.value)));
}

/**
 * The series of `result` under `props` (R15): series in first-appearance order, x values in source
 * order on a category axis and ascending on a time axis, at most `maxSeries` series and `maxPoints`
 * x values (the first ones). A row whose x is not a key (an object, a list) is skipped, and so is,
 * on a time axis, one whose x is not an RFC 3339 instant. The first value of a series at an x wins.
 */
export function chartSeries(result: unknown, props: ChartProps): ChartModel {
  const rowsValue = valueAt(result, props.rows);
  const rows: readonly unknown[] = Array.isArray(rowsValue) ? rowsValue : [];
  const time = props.xType === 'time';
  const measures = props.measures;
  const xs = new Map<string, XEntry>();
  const all: SeriesEntry[] = [];

  if (props.points !== undefined) {
    const pointsPath = props.points;
    rows.forEach((row, index) => {
      const points = valueAt(row, pointsPath);
      const rowLabel =
        props.seriesLabel === undefined ? undefined : (labelOf(row, props.seriesLabel, null) ?? undefined);
      measures.forEach((measure, m) => {
        const label =
          rowLabel === undefined ? measure.label : measures.length > 1 ? `${rowLabel} · ${measure.label}` : rowLabel;
        const entry: SeriesEntry = {
          id: measures.length > 1 ? `r${index}m${m}` : `r${index}`,
          label,
          measure: m,
          cells: new Map(),
        };
        all.push(entry);
        if (Array.isArray(points)) for (const point of points) observe(xs, entry, point, props, time, measure);
      });
    });
  } else if (props.seriesBy !== undefined && measures.length === 1) {
    const measure = measures[0] as ChartMeasure;
    const byKey = new Map<string, SeriesEntry>();
    for (const row of rows) {
      const key = asKey(valueAt(row, props.seriesBy));
      if (key === undefined) continue;
      const id = identity(key);
      let entry = byKey.get(id);
      if (entry === undefined) {
        entry = {
          id: `s${byKey.size}`,
          label: labelOf(row, props.seriesLabel, key),
          measure: 0,
          key,
          cells: new Map(),
        };
        byKey.set(id, entry);
        all.push(entry);
      }
      observe(xs, entry, row, props, time, measure);
    }
  } else {
    const entries = measures.map(
      (measure, m): SeriesEntry => ({ id: `m${m}`, label: measure.label, measure: m, cells: new Map() }),
    );
    all.push(...entries);
    for (const row of rows) {
      measures.forEach((measure, m) => {
        observe(xs, entries[m] as SeriesEntry, row, props, time, measure);
      });
    }
  }

  const ordered = [...xs.entries()];
  if (time) ordered.sort((a, b) => (a[1].time ?? 0) - (b[1].time ?? 0) || a[1].order - b[1].order);
  const maxSeries = limit(props.maxSeries, DEFAULT_MAX_SERIES, LIMIT_MAX_SERIES);
  const maxPoints = limit(props.maxPoints, DEFAULT_MAX_POINTS, LIMIT_MAX_POINTS);
  const shownX = ordered.slice(0, maxPoints);
  const shownSeries = all.slice(0, maxSeries);
  const zero = props.nulls === 'zero';

  const xValues: XValue[] = shownX.map(([, entry]) => ({
    key: entry.key,
    label: entry.label,
    empty: entry.key === null,
    time: entry.time,
  }));
  const series: Series[] = shownSeries.map((entry) => {
    const raw = shownX.map(([id]) => entry.cells.get(id) ?? null);
    const measure = measures[entry.measure];
    return {
      id: entry.id,
      label: entry.label,
      empty: entry.label === null,
      measure: entry.measure,
      ...(measure?.format === undefined ? {} : { format: measure.format }),
      ...(entry.key === undefined ? {} : { key: entry.key }),
      values: raw.map((value) => (value === null ? (zero ? 0 : null) : Number(value))),
      raw,
    };
  });
  const truncated =
    all.length > maxSeries || ordered.length > maxPoints
      ? {
          series: { shown: shownSeries.length, total: all.length },
          points: { shown: shownX.length, total: ordered.length },
        }
      : null;
  return { series, xValues, truncated };
}

/** R17: no x values, or no value that is a number (before `nulls: 'zero'`), shows the empty state. */
export function chartIsEmpty(model: ChartModel): boolean {
  return model.xValues.length === 0 || model.series.every((series) => series.raw.every((value) => value === null));
}

export interface ChartSummary {
  readonly kind: ChartKind;
  /** Series display texts in order; null for a null series key. */
  readonly series: readonly (string | null)[];
  readonly pointCount: number;
  readonly first: XValue | null;
  readonly last: XValue | null;
}

/** The data the accessible name (`kn.chart.summary`, R18) is built from; the renderer formats it. */
export function chartSummary(model: ChartModel, kind: ChartKind): ChartSummary {
  return {
    kind,
    series: model.series.map((series) => series.label),
    pointCount: model.xValues.length,
    first: model.xValues[0] ?? null,
    last: model.xValues[model.xValues.length - 1] ?? null,
  };
}
