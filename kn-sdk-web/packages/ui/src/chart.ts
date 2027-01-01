/**
 * The chart palette of a theme (kn-dev spec p2/43 R18, R34): eight series colours per mode.
 * kn-protocol's `ui/theme-scale-defaults.json` `chart` is the built-in palette, which
 * `styles/tokens.css` holds (`chart.test.ts` checks); a theme's `tokens.chart` replaces it whole.
 * Pure, like `scale.ts`: a host sets the variables `chartVariables` names.
 */
import defaults from './theme-scale-defaults.json' with { type: 'json' };

/** Series colours per mode. */
export const CHART_SLOTS = 8;

export interface ChartPalette {
  readonly light: readonly string[];
  readonly dark: readonly string[];
}

/** The built-in palette. */
export const DEFAULT_CHART: ChartPalette = { light: defaults.chart.light, dark: defaults.chart.dark };

/** A square tile drawn over a slot's colour: strokes of `width` along `path`. */
export interface ChartPattern {
  readonly size: number;
  readonly width: number;
  /** Empty: the slot is plain. */
  readonly path: string;
}

/**
 * The pattern of each slot (kn-dev spec p11/04 R30), for forced colours and print, where two
 * colours may look alike. Paper uses the same list.
 */
export const CHART_PATTERNS: readonly ChartPattern[] = defaults.chart.patterns;

/** The contrast each colour reaches against its mode's `surface` (WCAG 1.4.11; kn-core checks a theme's). */
export const CHART_MIN_CONTRAST = 3;

const HEX = /^#[0-9a-f]{6}$/;

/** The CSS custom property of series slot `index` (0-based): `--kn-chart-1` … `--kn-chart-8`. */
export function chartVar(index: number): string {
  return `--kn-chart-${index + 1}`;
}

/** Every slot's variable. */
export const CHART_VARIABLES: readonly string[] = Array.from({ length: CHART_SLOTS }, (_, index) => chartVar(index));

/** A complete palette (eight lower-case `#rrggbb` per mode), or null for anything else. */
export function toChartPalette(value: unknown): ChartPalette | null {
  if (typeof value !== 'object' || value === null) {
    return null;
  }
  const { light, dark } = value as { light?: unknown; dark?: unknown };
  const list = (colors: unknown): string[] | null =>
    Array.isArray(colors) &&
    colors.length === CHART_SLOTS &&
    colors.every((color) => typeof color === 'string' && HEX.test(color))
      ? (colors as string[])
      : null;
  const lights = list(light);
  const darks = list(dark);
  return lights === null || darks === null ? null : { light: lights, dark: darks };
}

/** The variables one mode's colours set. */
export function chartVariables(colors: readonly string[]): Readonly<Record<string, string>> {
  return Object.fromEntries(colors.slice(0, CHART_SLOTS).map((color, index) => [chartVar(index), color]));
}
