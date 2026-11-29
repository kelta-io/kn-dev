/** `kn.chart`'s geometry (kn-dev spec p2/43 R16, R22): the core's model to pixels. */
import { describe, expect, it } from 'vitest';
import { wideModel } from './fixtures.ts';
import { chartGeometry, MARGIN, type ReadyChart, xTickIndexes, yScaleFor } from './layout.ts';

const SIZE = { width: 640, height: 240 };

function small(values: readonly (readonly (number | null)[])[], hidden: string[] = []): ReadyChart {
  const base = wideModel(values.length, values[0]?.length ?? 0, 'category');
  return {
    ...base,
    hidden,
    series: base.series.map((one, s) => ({ ...one, values: [...(values[s] ?? [])] })),
    yScales: [2, 3, 4, 5, 6, 7, 8].map((count) => ({
      count,
      min: -10,
      max: 10,
      ticks: [
        { value: -10, label: '-10' },
        { value: 0, label: '0' },
        { value: 10, label: '10' },
      ],
    })),
  };
}

describe('kn.chart geometry', () => {
  it('takes the y scale the plot height fits, one tick per 40 px, 2 to 8', () => {
    const scales = wideModel(1, 3).yScales;
    expect(yScaleFor(scales, 208)?.count).toBe(5);
    expect(yScaleFor(scales, 10)?.count).toBe(2);
    expect(yScaleFor(scales, 10_000)?.count).toBe(8);
  });

  it('takes the first x step that fits, else every n-th x value', () => {
    const axis = {
      bucket: null,
      labels: [],
      steps: [
        [0, 1, 2, 3, 4, 5],
        [0, 3],
      ],
    };
    expect(xTickIndexes(axis, 6, 6)).toEqual([0, 1, 2, 3, 4, 5]);
    expect(xTickIndexes(axis, 6, 2)).toEqual([0, 3]);
    expect(xTickIndexes({ ...axis, steps: [[0, 1, 2, 3, 4, 5]] }, 6, 2)).toEqual([0, 3]);
  });

  it('places the y ticks and the baseline from the core scale', () => {
    const layout = chartGeometry(small([[5, -5]]), SIZE, { kind: 'bar' });
    const height = SIZE.height - MARGIN.top - MARGIN.bottom;
    expect(layout.yTicks.map((tick) => tick.label)).toEqual(['-10', '0', '10']);
    expect(layout.baseline).toBe(MARGIN.top + height / 2);
    expect(layout.yTicks[2]?.y).toBe(MARGIN.top);
  });

  it('bars side by side, or stacked; a null draws nothing', () => {
    const model = small([
      [5, null],
      [2, 3],
    ]);
    const side = chartGeometry(model, SIZE, { kind: 'bar' });
    expect(side.series.map((one) => one.bars?.length)).toEqual([1, 2]);
    const [a, b] = [side.series[0]?.bars?.[0], side.series[1]?.bars?.[0]];
    expect((b?.x ?? 0) > (a?.x ?? 0)).toBe(true);
    const stacked = chartGeometry(model, SIZE, { kind: 'bar', stacked: true });
    const [c, d] = [stacked.series[0]?.bars?.[0], stacked.series[1]?.bars?.[0]];
    expect(c?.x).toBe(d?.x);
    expect(d?.y).toBeLessThan(c?.y ?? 0);
  });

  it('a hidden series is not drawn', () => {
    const layout = chartGeometry(small([[1], [2]], ['r0']), SIZE, { kind: 'bar' });
    expect(layout.series.map((one) => one.id)).toEqual(['r1']);
  });

  it('one path per line series; a gap starts a new M; an area closes', () => {
    const line = chartGeometry(small([[1, null, 3, 4]]), SIZE, { kind: 'line' });
    const d = line.series[0]?.path ?? '';
    expect(d.match(/M/g)).toHaveLength(2);
    expect(d).toContain('h0');
    const area = chartGeometry(small([[1, 2]]), SIZE, { kind: 'area' });
    expect(area.series[0]?.path?.endsWith('Z')).toBe(true);
  });

  it('a time axis is linear for lines; every x value has a target', () => {
    const model = wideModel(1, 4);
    const layout = chartGeometry(model, SIZE, { kind: 'line' });
    expect(layout.targets.map((target) => target.x)).toEqual(
      [
        MARGIN.left,
        MARGIN.left + (SIZE.width - MARGIN.left - MARGIN.right) / 3,
        MARGIN.left + ((SIZE.width - MARGIN.left - MARGIN.right) * 2) / 3,
        SIZE.width - MARGIN.right,
      ].map((x) => Math.round(x * 100) / 100),
    );
    expect(layout.xTicks.map((tick) => tick.label)).toEqual(['x0', 'x1', 'x2', 'x3']);
  });
});
