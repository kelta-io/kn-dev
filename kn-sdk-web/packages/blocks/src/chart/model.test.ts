/** kn-protocol's chart vectors (`ui/conformance/chart/series.json`, kn-dev spec p2/43 R13–R15) against `chartSeries`. */
import { describe, expect, it } from 'vitest';
import vectors from './conformance/series.json' with { type: 'json' };
import { type ChartProps, chartIsEmpty, chartSeries, chartSummary } from './model.ts';

interface Case {
  readonly name: string;
  readonly result: unknown;
  readonly props: unknown;
  readonly expected: unknown;
}

describe('chartSeries', () => {
  for (const vector of vectors.cases as readonly Case[]) {
    it(vector.name, () => {
      expect(chartSeries(vector.result, vector.props as ChartProps)).toEqual(vector.expected);
    });
  }

  it('caps maxSeries at 12 and maxPoints at 1000', () => {
    const rows = Array.from({ length: 1200 }, (_, i) => ({ k: i, s: i % 20, v: i }));
    const model = chartSeries(
      { rows },
      {
        rows: ['rows'],
        x: ['k'],
        seriesBy: ['s'],
        measures: [{ value: ['v'], label: 'V' }],
        maxSeries: 50,
        maxPoints: 5000,
      },
    );
    expect(model.series).toHaveLength(12);
    expect(model.xValues).toHaveLength(1000);
    expect(model.truncated).toEqual({ series: { shown: 12, total: 20 }, points: { shown: 1000, total: 1200 } });
  });
});

describe('chartIsEmpty and chartSummary', () => {
  const props: ChartProps = { rows: ['rows'], x: ['k'], measures: [{ value: ['v'], label: 'V' }] };

  it('no rows, or every value null, is empty (zero-filled nulls too)', () => {
    expect(chartIsEmpty(chartSeries({ rows: [] }, props))).toBe(true);
    expect(chartIsEmpty(chartSeries({ rows: [{ k: 'a', v: null }] }, { ...props, nulls: 'zero' }))).toBe(true);
    expect(chartIsEmpty(chartSeries({ rows: [{ k: 'a', v: 0 }] }, props))).toBe(false);
  });

  it('summarizes kind, series, count and the x range', () => {
    const model = chartSeries(
      {
        rows: [
          { k: 'a', v: 1 },
          { k: null, v: 2 },
        ],
      },
      props,
    );
    expect(chartSummary(model, 'bar')).toEqual({
      kind: 'bar',
      series: ['V'],
      pointCount: 2,
      first: { key: 'a', label: 'a', empty: false, time: null },
      last: { key: null, label: null, empty: true, time: null },
    });
    expect(chartSummary(chartSeries({}, props), 'line')).toMatchObject({ pointCount: 0, first: null, last: null });
  });
});
