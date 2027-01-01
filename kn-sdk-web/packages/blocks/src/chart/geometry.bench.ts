/**
 * R36's layout budget (kn-dev spec p2/43, p11/04 R32): a chart of 8 series × 500 points lays out in
 * under 16 ms on the CI runner, the model and the answer crossing the WASM boundary as JSON
 * included. Vitest 5 benchmarks are the `bench` fixture of a test in a `*.bench.ts` file, which the
 * unit run leaves out: `pnpm exec vitest bench --run packages/blocks/src/chart` (from `kn-sdk-web/`).
 */
import { expect, test } from 'vitest';
import { loadTestCore } from '../testing/testCore.ts';
import { wideModel } from './fixtures.ts';

const lines = wideModel(8, 500);
const bars = { ...wideModel(8, 500, 'category'), kind: 'bar' } as const;
const area = { ...lines, kind: 'area', stacked: true } as const;
const size = { width: 960, height: 320 };
const BUDGET_MS = 16;

for (const [name, model] of [
  ['line, 8 series × 500 points', lines],
  ['stacked area, 8 series × 500 points', area],
  ['bar, 500 x values × 8 series', bars],
] as const) {
  test(`${name}, lays out under 16 ms`, async ({ bench }) => {
    const core = await loadTestCore();
    const result = await bench(name, () => {
      core.chartGeometry(model, size);
    }).run();
    expect(result.latency.mean).toBeLessThan(BUDGET_MS);
  });
}
