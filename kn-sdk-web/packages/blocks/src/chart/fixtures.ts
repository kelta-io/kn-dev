/** Synthetic chart models for the bench (not exported from the package). */
import type { ReadyChart } from './model.ts';

const HOUR = 3_600_000;
const START = Date.UTC(2026, 2, 1);

/** A ready model of `seriesCount` series × `pointCount` x values, hourly on a time axis or `x<i>` categories. */
export function wideModel(seriesCount: number, pointCount: number, xType: 'time' | 'category' = 'time'): ReadyChart {
  const time = xType === 'time';
  const xValues = Array.from({ length: pointCount }, (_, i) => ({
    key: time ? new Date(START + i * HOUR).toISOString() : `x${i}`,
    label: time ? null : `x${i}`,
    empty: false,
    time: time ? START + i * HOUR : null,
    text: `x${i}`,
  }));
  const series = Array.from({ length: seriesCount }, (_, s) => {
    const values = Array.from({ length: pointCount }, (_, i) => ((i * (s + 3)) % 97) + s);
    return {
      id: `r${s}`,
      label: `series ${s}`,
      empty: false,
      measure: 0,
      values,
      raw: values,
      texts: values.map(String),
    };
  });
  const all = Array.from({ length: pointCount }, (_, i) => i);
  return {
    data: 'ready',
    kind: 'line',
    stacked: false,
    series,
    xValues,
    truncated: null,
    empty: pointCount === 0,
    summary: {
      kind: 'line',
      series: series.map((one) => one.label),
      pointCount,
      first: xValues[0],
      last: xValues.at(-1),
    },
    hidden: [],
    xAxis: {
      bucket: time ? 'hour' : null,
      labels: xValues.map((x) => x.text),
      steps: [all, all.filter((i) => i % 6 === 0), all.filter((i) => i % 24 === 0)],
    },
    yScales: [2, 3, 4, 5, 6, 7, 8].map((count) => {
      const step = Math.ceil(100 / count / 10) * 10;
      const ticks = Array.from({ length: Math.ceil(110 / step) + 1 }, (_, k) => ({
        value: k * step,
        label: String(k * step),
      }));
      return { count, min: 0, max: (ticks.length - 1) * step, ticks };
    }),
  };
}
