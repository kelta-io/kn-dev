/** Synthetic chart models for the layout tests and bench (not exported from the package). */
import { instantOf, instantText } from '../date-range/zone.ts';
import { type ChartModel, chartSeries } from './model.ts';

/** `seriesCount` series × `pointCount` x values, hourly from 2026-03-01T00:00:00Z. */
export function wideModel(seriesCount: number, pointCount: number, xType: 'time' | 'category' = 'time'): ChartModel {
  const rows = Array.from({ length: seriesCount }, (_, s) => ({
    name: `series ${s}`,
    points: Array.from({ length: pointCount }, (_, i) => ({
      t: xType === 'time' ? instantText(Date.UTC(2026, 2, 1) + i * 3_600_000) : `x${i}`,
      v: ((i * (s + 3)) % 97) + s,
    })),
  }));
  return chartSeries(
    { rows },
    {
      rows: ['rows'],
      points: ['points'],
      x: ['t'],
      xType,
      seriesLabel: ['name'],
      measures: [{ value: ['v'], label: 'V' }],
      maxSeries: 12,
      maxPoints: 1000,
    },
  );
}

/** Day buckets in `timeZone` from a local date, `days` long: what `_aggregate` answers with `timeBucket=day`. */
export function dayBuckets(timeZone: string, year: number, month: number, day: number, days: number): string[] {
  return Array.from({ length: days }, (_, i) => instantText(instantOf(timeZone, year, month, day + i)));
}
