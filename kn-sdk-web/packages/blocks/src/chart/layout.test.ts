import { describe, expect, it } from 'vitest';
import { localTime } from '../date-range/zone.ts';
import { dayBuckets, wideModel } from './fixtures.ts';
import { chartLayout, inferBucket } from './layout.ts';
import { type ChartProps, chartSeries } from './model.ts';

const BERLIN = { timeZone: 'Europe/Berlin', locale: 'en-US' } as const;
const size = { width: 600, height: 240 };

function bucketed(buckets: readonly string[], series: number, gapAt?: number) {
  const groups = buckets.flatMap((day, i) =>
    Array.from({ length: series }, (_, s) => ({ key: { day, s: `s${s}` }, count: i === gapAt ? null : i + s })),
  );
  const props: ChartProps = {
    rows: ['groups'],
    x: ['key', 'day'],
    xType: 'time',
    seriesBy: ['key', 's'],
    measures: [{ value: ['count'], label: 'Count' }],
  };
  return chartSeries({ groups }, props);
}

describe('chartLayout', () => {
  it('ticks on bucket boundaries in the zone; one path per series', () => {
    // 75 day buckets across the March DST switch, as kn-core answers them in Berlin.
    const buckets = dayBuckets('Europe/Berlin', 2026, 2, 20, 75);
    const model = bucketed(buckets, 3);
    const layout = chartLayout(model, size, { kind: 'line', ...BERLIN, bucket: 'day' });
    expect(layout.bucket).toBe('day');
    expect(layout.xTicks.length).toBeGreaterThanOrEqual(2);
    expect(layout.xTicks.length).toBeLessThanOrEqual(Math.floor(layout.plot.width / 72));
    for (const tick of layout.xTicks) {
      const time = model.xValues[tick.xIndex]?.time as number;
      expect(buckets).toContain(new Date(time).toISOString().replace('.000', ''));
      const local = localTime(time, 'Europe/Berlin');
      // Too many days for one tick each: the ticks are month starts, local midnight in the zone.
      expect([local.day, local.hour, local.minute]).toEqual([1, 0, 0]);
      expect(tick.x).toBe(layout.targets[tick.xIndex]?.x);
    }
    expect(layout.xTicks.map((tick) => tick.label)).toEqual(['Mar 1', 'Apr 1', 'May 1']);
    expect(layout.series).toHaveLength(3);
    for (const series of layout.series) {
      expect(series.path?.match(/M/g)).toHaveLength(1);
      expect(series.points).toHaveLength(75);
    }
    expect(layout.targets).toHaveLength(75);
  });

  it('every x value is a tick when they fit; labels follow the bucket in the zone', () => {
    const buckets = dayBuckets('Europe/Berlin', 2026, 3, 28, 4);
    const layout = chartLayout(bucketed(buckets, 1), size, { kind: 'bar', ...BERLIN });
    expect(layout.bucket).toBe('day');
    expect(layout.xTicks.map((tick) => tick.label)).toEqual(['Mar 28', 'Mar 29', 'Mar 30', 'Mar 31']);
    const months = chartLayout(bucketed(['2026-01-01T00:00:00Z', '2026-02-01T00:00:00Z'], 1), size, {
      kind: 'bar',
      timeZone: 'UTC',
      locale: 'en-US',
      bucket: 'month',
    });
    expect(months.xTicks.map((tick) => tick.label)).toEqual(['Jan 2026', 'Feb 2026']);
  });

  it('hour buckets label the time, and a local midnight by its date', () => {
    const hours = Array.from({ length: 4 }, (_, i) => new Date(Date.UTC(2026, 2, 9, 22 + i)).toISOString());
    const layout = chartLayout(bucketed(hours, 1), size, { kind: 'line', ...BERLIN });
    expect(layout.bucket).toBe('hour');
    expect(layout.xTicks.map((tick) => tick.label)).toEqual(['11:00 PM', 'Mar 10', '1:00 AM', '2:00 AM']);
  });

  it('a null breaks a line into two subpaths and draws no bar', () => {
    const buckets = dayBuckets('UTC', 2026, 3, 1, 6);
    const model = bucketed(buckets, 1, 2);
    const line = chartLayout(model, size, { kind: 'line', timeZone: 'UTC', locale: 'en-US' });
    expect(line.series[0]?.path?.match(/M/g)).toHaveLength(2);
    expect(line.series[0]?.points?.[2]).toBeNull();
    const area = chartLayout(model, size, { kind: 'area', timeZone: 'UTC', locale: 'en-US' });
    expect(area.series[0]?.path?.match(/Z/g)).toHaveLength(2);
    const bars = chartLayout(model, size, { kind: 'bar', timeZone: 'UTC', locale: 'en-US' });
    expect(bars.series[0]?.bars?.map((bar) => bar.xIndex)).toEqual([0, 1, 3, 4, 5]);
  });

  it('the y axis starts at 0 unless a value is negative; stacked bars sum', () => {
    const props: ChartProps = {
      rows: ['rows'],
      x: ['k'],
      measures: [
        { value: ['a'], label: 'A' },
        { value: ['b'], label: 'B' },
      ],
    };
    const model = chartSeries(
      {
        rows: [
          { k: 'x', a: 3, b: 4 },
          { k: 'y', a: 5, b: 1 },
        ],
      },
      props,
    );
    const plain = chartLayout(model, size, { kind: 'bar', timeZone: 'UTC', locale: 'en-US' });
    expect(plain.yTicks[0]?.value).toBe(0);
    expect(plain.baseline).toBe(plain.plot.top + plain.plot.height);
    expect(plain.yTicks.at(-1)?.value).toBeGreaterThanOrEqual(5);
    const stacked = chartLayout(model, size, { kind: 'bar', stacked: true, timeZone: 'UTC', locale: 'en-US' });
    expect(stacked.yTicks.at(-1)?.value).toBeGreaterThanOrEqual(7);
    const [a, b] = stacked.series;
    // B sits on A at x: A's top is B's bottom.
    expect(b?.bars?.[0]?.y as number).toBeLessThan(a?.bars?.[0]?.y as number);
    expect(round((b?.bars?.[0]?.y as number) + (b?.bars?.[0]?.height as number))).toBe(a?.bars?.[0]?.y);
    expect(b?.bars?.[0]?.width).toBe(a?.bars?.[0]?.width);

    const negative = chartSeries({ rows: [{ k: 'x', a: -2, b: 3 }] }, props);
    const layout = chartLayout(negative, size, { kind: 'bar', timeZone: 'UTC', locale: 'en-US' });
    expect(layout.yTicks[0]?.value).toBeLessThan(0);
    expect(layout.baseline).toBeLessThan(layout.plot.top + layout.plot.height);
  });

  it('hidden series are not drawn and leave the domain', () => {
    const model = chartSeries(
      { rows: [{ k: 'x', a: 1, b: 100 }] },
      {
        rows: ['rows'],
        x: ['k'],
        measures: [
          { value: ['a'], label: 'A' },
          { value: ['b'], label: 'B' },
        ],
      },
    );
    const layout = chartLayout(model, size, { kind: 'bar', timeZone: 'UTC', locale: 'en-US', hidden: new Set(['m1']) });
    expect(layout.series.map((series) => series.id)).toEqual(['m0']);
    expect(layout.yTicks.at(-1)?.value).toBeLessThan(100);
  });

  it('formats y ticks with the series format and handles an empty model', () => {
    const model = chartSeries(
      { rows: [{ k: 'x', v: 0.4 }] },
      { rows: ['rows'], x: ['k'], measures: [{ value: ['v'], label: 'V', format: { kind: 'percent' } }] },
    );
    const layout = chartLayout(model, size, { kind: 'bar', timeZone: 'UTC', locale: 'en-US' });
    expect(layout.yTicks.map((tick) => tick.label)).toContain('40%');
    const empty = chartLayout(
      chartSeries({}, { rows: ['r'], x: ['k'], measures: [{ value: ['v'], label: 'V' }] }),
      size,
      {
        kind: 'line',
        timeZone: 'UTC',
        locale: 'en-US',
      },
    );
    expect(empty.targets).toEqual([]);
    expect(empty.xTicks).toEqual([]);
    expect(empty.series[0]?.path).toBe('');
  });

  it('a category axis keeps labels and null keys for the renderer', () => {
    const model = chartSeries(
      {
        rows: [
          { k: 'a', v: 1 },
          { k: null, v: 2 },
        ],
      },
      { rows: ['rows'], x: ['k'], measures: [{ value: ['v'], label: 'V' }] },
    );
    const layout = chartLayout(model, size, { kind: 'bar', timeZone: 'UTC', locale: 'en-US' });
    expect(layout.bucket).toBeNull();
    expect(layout.xTicks.map((tick) => tick.label)).toEqual(['a', null]);
    expect(layout.series[0]?.bars?.map((bar) => bar.xKey)).toEqual(['a', null]);
  });

  it('infers the bucket from the smallest gap', () => {
    const hour = 3_600_000;
    expect(inferBucket([0, 60_000])).toBe('minute');
    expect(inferBucket([0, hour, 3 * hour])).toBe('hour');
    expect(inferBucket([0, 24 * hour])).toBe('day');
    expect(inferBucket([0, 7 * 24 * hour])).toBe('week');
    expect(inferBucket([0, 31 * 24 * hour])).toBe('month');
    expect(inferBucket([0, 92 * 24 * hour])).toBe('quarter');
    expect(inferBucket([0, 366 * 24 * hour])).toBe('year');
  });
});

describe('performance budget (R36)', () => {
  it('8 series × 500 points lay out quickly as exactly 8 paths', () => {
    const model = wideModel(8, 500);
    const options = { kind: 'line', timeZone: 'Europe/Berlin', locale: 'en-US' } as const;
    chartLayout(model, { width: 960, height: 320 }, options); // warm the Intl caches
    const start = performance.now();
    const layout = chartLayout(model, { width: 960, height: 320 }, options);
    // Generous for a shared CI runner; layout.bench.ts measures the 16 ms budget.
    expect(performance.now() - start).toBeLessThan(250);
    expect(layout.series.filter((series) => series.path !== undefined)).toHaveLength(8);
    expect(layout.series.every((series) => series.path?.match(/M/g)?.length === 1)).toBe(true);
  });

  it('a bar chart of 500 x values × 8 series draws at most 4,000 bars', () => {
    const layout = chartLayout(
      wideModel(8, 500, 'category'),
      { width: 960, height: 320 },
      {
        kind: 'bar',
        timeZone: 'UTC',
        locale: 'en-US',
      },
    );
    const bars = layout.series.reduce((sum, series) => sum + (series.bars?.length ?? 0), 0);
    expect(bars).toBeLessThanOrEqual(4000);
    expect(bars).toBe(4000);
  });
});

function round(value: number): number {
  return Math.round(value * 100) / 100;
}
