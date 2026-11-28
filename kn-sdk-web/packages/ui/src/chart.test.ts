/** The chart palette (kn-dev spec p2/43 R18, R34). */
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import { CHART_MIN_CONTRAST, CHART_VARIABLES, chartVariables, DEFAULT_CHART, toChartPalette } from './chart.ts';
import { applyThemeChart } from './theme.ts';
import { contrastRatio, DARK, LIGHT } from './tokens.ts';

const css = readFileSync(join(import.meta.dirname, 'styles', 'tokens.css'), 'utf8');

/** The `--kn-chart-*` declarations of the block starting at `selector`. */
function block(selector: string): Map<string, string> {
  const start = css.indexOf(selector);
  const body = css.slice(start, css.indexOf('}', start));
  return new Map(
    [...body.matchAll(/(--kn-chart-\d+):\s*(#[0-9a-f]{6});/g)].map((match) => [match[1] ?? '', match[2] ?? '']),
  );
}

const themeSchema = JSON.parse(
  readFileSync(join(import.meta.dirname, '../../sdk/src/schemas/ui-theme-tokens.v1.schema.json'), 'utf8'),
) as { 'x-kn-chart-contrast': { bg: string; min: number } };

describe('chart palette', () => {
  it("the minimum equals the schema's x-kn-chart-contrast, against surface", () => {
    expect(themeSchema['x-kn-chart-contrast']).toEqual({ bg: 'surface', min: CHART_MIN_CONTRAST });
  });

  it('the built-in palette reaches 3:1 on its surface in each mode', () => {
    for (const color of DEFAULT_CHART.light) {
      expect(contrastRatio(color, LIGHT.surface), color).toBeGreaterThanOrEqual(CHART_MIN_CONTRAST);
    }
    for (const color of DEFAULT_CHART.dark) {
      expect(contrastRatio(color, DARK.surface), color).toBeGreaterThanOrEqual(CHART_MIN_CONTRAST);
    }
  });

  it('tokens.css carries the built-in palette in every theme block', () => {
    expect(Object.fromEntries(block(':root,'))).toEqual(chartVariables(DEFAULT_CHART.light));
    expect(Object.fromEntries(block('[data-theme="dark"] {'))).toEqual(chartVariables(DEFAULT_CHART.dark));
    expect(Object.fromEntries(block(':root:not([data-theme="light"])'))).toEqual(chartVariables(DEFAULT_CHART.dark));
  });

  it('a palette is complete or nothing', () => {
    expect(toChartPalette(DEFAULT_CHART)).toEqual(DEFAULT_CHART);
    expect(toChartPalette({ light: DEFAULT_CHART.light })).toBeNull();
    expect(toChartPalette({ light: DEFAULT_CHART.light.slice(1), dark: DEFAULT_CHART.dark })).toBeNull();
    expect(
      toChartPalette({ light: ['#FFFFFF', ...DEFAULT_CHART.light.slice(1)], dark: DEFAULT_CHART.dark }),
    ).toBeNull();
  });

  it('applyThemeChart sets and removes the variables', () => {
    const root = document.createElement('div');
    applyThemeChart(DEFAULT_CHART.dark, root);
    expect(root.style.getPropertyValue('--kn-chart-1')).toBe(DEFAULT_CHART.dark[0]);
    applyThemeChart(null, root);
    expect(CHART_VARIABLES.map((name) => root.style.getPropertyValue(name))).toEqual(Array(8).fill(''));
  });
});
