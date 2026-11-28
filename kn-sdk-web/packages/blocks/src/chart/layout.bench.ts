/**
 * R36's layout budget: a line chart of 8 series × 500 points lays out in under 16 ms on the CI
 * runner. Vitest 5 benchmarks are the `bench` fixture of a test in a `*.bench.ts` file, which the
 * unit run leaves out: `pnpm exec vitest bench --run packages/blocks/src/chart` (from `kn-sdk-web/`).
 */
import { expect, test } from 'vitest';
import { wideModel } from './fixtures.ts';
import { chartLayout } from './layout.ts';

const lines = wideModel(8, 500);
const bars = wideModel(8, 500, 'category');
const size = { width: 960, height: 320 };
const BUDGET_MS = 16;

test('line, 8 series × 500 points, lays out under 16 ms', async ({ bench }) => {
  const result = await bench('line 8×500', () => {
    chartLayout(lines, size, { kind: 'line', timeZone: 'Europe/Berlin', locale: 'en-US' });
  }).run();
  expect(result.latency.mean).toBeLessThan(BUDGET_MS);
});

test('stacked area, 8 series × 500 points, lays out under 16 ms', async ({ bench }) => {
  const result = await bench('area 8×500', () => {
    chartLayout(lines, size, { kind: 'area', stacked: true, timeZone: 'Europe/Berlin', locale: 'en-US' });
  }).run();
  expect(result.latency.mean).toBeLessThan(BUDGET_MS);
});

test('bar, 500 x values × 8 series, lays out under 16 ms', async ({ bench }) => {
  const result = await bench('bar 500×8', () => {
    chartLayout(bars, size, { kind: 'bar', timeZone: 'UTC', locale: 'en-US' });
  }).run();
  expect(result.latency.mean).toBeLessThan(BUDGET_MS);
});
