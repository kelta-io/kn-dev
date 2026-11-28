/**
 * The type, spacing and radius scale of a theme (kn-dev spec ops/ui-portability R35, R36, C6).
 * kn-protocol's `ui/theme-scale-defaults.json` is the built-in scale, which every renderer reads;
 * a theme without `scale` uses it. Sizes are logical points: CSS px on the web. `scaleVariables`
 * is pure: it names the CSS custom properties a scale sets, which `styles/tokens.css` holds for
 * the defaults (`tokens.test.ts` checks) and a host sets for a tenant theme's scale.
 */
import defaults from './theme-scale-defaults.json' with { type: 'json' };

export type FontFamily = 'system' | 'serif' | 'mono';

export interface ThemeScale {
  readonly typography: {
    readonly family: Readonly<Record<'body' | 'heading' | 'mono', FontFamily>>;
    readonly size: Readonly<Record<'xs' | 'sm' | 'base' | 'lg' | 'xl' | '2xl', number>>;
    readonly weight: Readonly<Record<'regular' | 'medium' | 'semibold' | 'bold', number>>;
    readonly lineHeight: number;
  };
  readonly spacing: { readonly unit: number };
  readonly radius: Readonly<Record<'none' | 'sm' | 'md' | 'lg', number>>;
}

/** The built-in scale: today's look (13px working text, spec ops/ui-refresh). */
// The file also holds the built-in chart palette (`chart.ts`, kn-dev spec p2/43 R34): not a scale member.
export const DEFAULT_SCALE: ThemeScale = {
  typography: defaults.typography,
  spacing: defaults.spacing,
  radius: defaults.radius,
} as ThemeScale;

/** The platform stack of each family: no web font is loaded, so no `font-src` (spec p2/23). */
export const FONT_STACKS: Readonly<Record<FontFamily, string>> = {
  system: 'ui-sans-serif, system-ui, -apple-system, "Segoe UI", Roboto, "Helvetica Neue", Arial, sans-serif',
  serif: 'ui-serif, Georgia, Cambria, "Times New Roman", Times, serif',
  mono: 'ui-monospace, SFMono-Regular, Menlo, Consolas, "Liberation Mono", monospace',
};

const FAMILIES: readonly FontFamily[] = ['system', 'serif', 'mono'];
const WEIGHTS: readonly number[] = [100, 200, 300, 400, 500, 600, 700, 800, 900];

type Plain = Record<string, unknown>;
const plain = (value: unknown): Plain | null =>
  typeof value === 'object' && value !== null && !Array.isArray(value) ? (value as Plain) : null;

/** The object's members, exactly `keys` (no more, none missing), each passing `check`. */
function exactly<K extends string, V>(
  value: unknown,
  keys: readonly K[],
  check: (v: unknown) => v is V,
): Record<K, V> | null {
  const object = plain(value);
  if (object === null || Object.keys(object).length !== keys.length) {
    return null;
  }
  const out = {} as Record<K, V>;
  for (const key of keys) {
    const member = object[key];
    if (!check(member)) {
      return null;
    }
    out[key] = member;
  }
  return out;
}

const integerIn =
  (min: number, max: number) =>
  (value: unknown): value is number =>
    Number.isInteger(value) && (value as number) >= min && (value as number) <= max;
const isFamily = (value: unknown): value is FontFamily => FAMILIES.includes(value as FontFamily);
const isWeight = (value: unknown): value is number => WEIGHTS.includes(value as number);
const isLineHeight = (value: unknown): value is number =>
  typeof value === 'number' && Number.isFinite(value) && value >= 1 && value <= 2;

/**
 * A theme's `tokens.scale`, checked as kn-protocol's `ui-theme-tokens.v1` `$defs/scale` does
 * (complete, closed, in range); anything else is null, the built-in scale. Pure, so every host
 * reads a stored or served theme the same way.
 */
export function toScale(value: unknown): ThemeScale | null {
  const scale = plain(value);
  const typography = plain(scale?.typography);
  if (
    scale === null ||
    typography === null ||
    Object.keys(scale).length !== 3 ||
    Object.keys(typography).length !== 4
  ) {
    return null;
  }
  const family = exactly(typography.family, ['body', 'heading', 'mono'], isFamily);
  const size = exactly(typography.size, ['xs', 'sm', 'base', 'lg', 'xl', '2xl'], integerIn(10, 40));
  const weight = exactly(typography.weight, ['regular', 'medium', 'semibold', 'bold'], isWeight);
  const spacing = exactly(scale.spacing, ['unit'], integerIn(2, 8));
  const radius = exactly(scale.radius, ['none', 'sm', 'md', 'lg'], integerIn(0, 32));
  if (family === null || size === null || weight === null || spacing === null || radius === null) {
    return null;
  }
  if (!isLineHeight(typography.lineHeight)) {
    return null;
  }
  return { typography: { family, size, weight, lineHeight: typography.lineHeight }, spacing, radius };
}

const px = (points: number): string => `${points}px`;

/** The CSS custom properties of `scale`, by name. */
export function scaleVariables(scale: ThemeScale): Readonly<Record<string, string>> {
  const { typography, spacing, radius } = scale;
  return {
    '--kn-font-sans': FONT_STACKS[typography.family.body],
    '--kn-font-heading': FONT_STACKS[typography.family.heading],
    '--kn-font-mono': FONT_STACKS[typography.family.mono],
    '--kn-font-size-xs': px(typography.size.xs),
    '--kn-font-size-body': px(typography.size.sm),
    '--kn-font-size-base': px(typography.size.base),
    '--kn-font-size-lg': px(typography.size.lg),
    '--kn-font-size-xl': px(typography.size.xl),
    '--kn-font-size-2xl': px(typography.size['2xl']),
    '--kn-font-weight-regular': String(typography.weight.regular),
    '--kn-font-weight-medium': String(typography.weight.medium),
    '--kn-font-weight-semibold': String(typography.weight.semibold),
    '--kn-font-weight-bold': String(typography.weight.bold),
    '--kn-line-height': String(typography.lineHeight),
    '--kn-spacing': px(spacing.unit),
    '--kn-radius-none': px(radius.none),
    '--kn-radius-sm': px(radius.sm),
    '--kn-radius-md': px(radius.md),
    '--kn-radius-lg': px(radius.lg),
  };
}

/** Every variable a scale sets: what a host removes to return to the stylesheet's defaults. */
export const SCALE_VARIABLES: readonly string[] = Object.keys(scaleVariables(DEFAULT_SCALE));
