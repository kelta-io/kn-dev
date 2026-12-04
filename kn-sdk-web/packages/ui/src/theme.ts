/**
 * The workspace's look (spec p1/11 → Theming → Mode; kn-dev spec p2/23 → Shell; kn-dev spec
 * ops/ui-portability R21). Resolution is pure: `resolveTheme` takes the user's values, the theme
 * and the platform's dark preference and answers the mode, density and tokens in p2/23's order.
 * A host draws the answer through its `Theme` port: on the web `webTheme`, whose `applyThemeMode`
 * and `applyDensity` are the only code that writes `<html>` (`data-theme`, `data-density`, the
 * token variables). The pre-sign-in cache of the mode is the web host's `ThemeCache`
 * (`localStorage` `kelta_theme_mode`); a native host keeps its own.
 */
import { CHART_VARIABLES, type ChartPalette, chartVariables } from './chart.ts';
import type { Density } from './density.ts';
import { applyDensity, DEFAULT_DENSITY, isDensity } from './density.ts';
import { SCALE_VARIABLES, scaleVariables, type ThemeScale } from './scale.ts';
import { applyTokens, COLOR_TOKENS, type TokenMap, tokenVar } from './tokens.ts';

export const THEME_MODE_KEY = 'kelta_theme_mode';
export const THEME_MODES = ['light', 'dark', 'system'] as const;
export type ThemeMode = (typeof THEME_MODES)[number];

/** The mode a token map is chosen by: `system` resolved with the platform's dark preference. */
export type ResolvedMode = 'light' | 'dark';

export function isThemeMode(value: unknown): value is ThemeMode {
  return typeof value === 'string' && (THEME_MODES as readonly string[]).includes(value);
}

/** What resolution reads of a `ui-themes` row (kn-protocol `ui-manifest.v1` → `$defs/theme`). */
export interface ThemeSource {
  readonly tokens: Readonly<Record<ResolvedMode, TokenMap>>;
  readonly density: Density;
  readonly defaultMode: ThemeMode;
  /** The row's `tokens.scale` (kn-dev spec ops/ui-portability R35); absent or null is the built-in one. */
  readonly scale?: ThemeScale | null;
  /** The row's `tokens.chart` (kn-dev spec p2/43 R34); absent or null is the built-in palette. */
  readonly chart?: ChartPalette | null;
}

export interface ThemeInputs {
  /** The caller's `ui.theme.mode` (or a choice made on this page); anything else is no value. */
  readonly mode: unknown;
  /** The caller's `ui.density`; anything else is no value. */
  readonly density: unknown;
  /** The workspace's theme; null is the built-in one. */
  readonly theme: ThemeSource | null;
  /** The platform prefers dark (`prefers-color-scheme` on the web). */
  readonly prefersDark: boolean;
}

/** The look to draw. Each field is one thing a renderer applies. */
export interface ResolvedTheme {
  readonly mode: ThemeMode;
  readonly resolved: ResolvedMode;
  readonly density: Density;
  /** The theme's tokens for `resolved`; null is the built-in tokens. */
  readonly tokens: TokenMap | null;
  /** The theme's type, spacing and radius scale; null is the built-in scale (R35, R36). */
  readonly scale: ThemeScale | null;
  /** The theme's chart colours for `resolved`; null is the built-in palette (kn-dev spec p2/43 R34). */
  readonly chart: readonly string[] | null;
}

/** The mode to show: the user value, else the theme's default, else system (p2/23 R1, R2). */
export function effectiveMode(setting: unknown, theme: Pick<ThemeSource, 'defaultMode'> | null): ThemeMode {
  return isThemeMode(setting) ? setting : (theme?.defaultMode ?? 'system');
}

/** The density to show: the user value, else the theme's, else `normal` (p2/23 R7; ui-ledger R20). */
export function effectiveDensity(setting: unknown, theme: Pick<ThemeSource, 'density'> | null): Density {
  return isDensity(setting) ? setting : (theme?.density ?? DEFAULT_DENSITY);
}

/** The token map a mode shows: `system` is the platform's preference. */
export function resolveMode(mode: ThemeMode, prefersDark: boolean): ResolvedMode {
  if (mode === 'system') {
    return prefersDark ? 'dark' : 'light';
  }
  return mode;
}

/** Pure: the look for `inputs`. Reads and writes nothing. */
export function resolveTheme(inputs: ThemeInputs): ResolvedTheme {
  const mode = effectiveMode(inputs.mode, inputs.theme);
  const resolved = resolveMode(mode, inputs.prefersDark);
  return {
    mode,
    resolved,
    density: effectiveDensity(inputs.density, inputs.theme),
    tokens: inputs.theme === null ? null : inputs.theme.tokens[resolved],
    scale: inputs.theme?.scale ?? null,
    chart: inputs.theme?.chart?.[resolved] ?? null,
  };
}

/** A host's way of drawing a resolved look (R21). */
export interface Theme {
  apply(theme: ResolvedTheme): void;
  /** Back to the built-in look: no theme tokens and no density. The mode stays. */
  reset(): void;
}

/** A host's cache of the mode, read before sign-in for the first paint. */
export interface ThemeCache {
  readMode(): ThemeMode;
  writeMode(mode: ThemeMode): void;
}

/** The stored mode, `system` when none or unreadable (a blocked storage never throws here). */
export function readThemeMode(storage: Pick<Storage, 'getItem'> | undefined = globalThis.localStorage): ThemeMode {
  try {
    const value = storage?.getItem(THEME_MODE_KEY);
    return isThemeMode(value) ? value : 'system';
  } catch {
    return 'system';
  }
}

export function writeThemeMode(
  mode: ThemeMode,
  storage: Pick<Storage, 'setItem'> | undefined = globalThis.localStorage,
): void {
  try {
    storage?.setItem(THEME_MODE_KEY, mode);
  } catch {
    // Storage blocked: the mode lasts for this page only.
  }
}

/** The web host's `ThemeCache`: `localStorage` `kelta_theme_mode`. */
export function storageThemeCache(storage: Storage | undefined = globalThis.localStorage): ThemeCache {
  return { readMode: () => readThemeMode(storage), writeMode: (mode) => writeThemeMode(mode, storage) };
}

export function applyThemeMode(mode: ThemeMode, root: HTMLElement = document.documentElement): void {
  if (mode === 'system') {
    delete root.dataset.theme;
  } else {
    root.dataset.theme = mode;
  }
}

/** Sets the theme's token variables on `root`; null removes them (the stylesheet's built-in tokens). */
export function applyThemeTokens(map: Partial<TokenMap> | null, root: HTMLElement = document.documentElement): void {
  for (const token of COLOR_TOKENS) {
    root.style.removeProperty(tokenVar(token));
  }
  if (map !== null) {
    applyTokens(map, root);
  }
}

/** Sets the scale's variables on `root` (CSSOM); null removes them (the stylesheet's built-in scale). */
export function applyThemeScale(scale: ThemeScale | null, root: HTMLElement = document.documentElement): void {
  for (const name of SCALE_VARIABLES) {
    root.style.removeProperty(name);
  }
  if (scale !== null) {
    for (const [name, value] of Object.entries(scaleVariables(scale))) {
      root.style.setProperty(name, value);
    }
  }
}

/** Sets the chart colours' variables on `root` (CSSOM); null removes them (the built-in palette). */
export function applyThemeChart(colors: readonly string[] | null, root: HTMLElement = document.documentElement): void {
  for (const name of CHART_VARIABLES) {
    root.style.removeProperty(name);
  }
  if (colors !== null) {
    for (const [name, value] of Object.entries(chartVariables(colors))) {
      root.style.setProperty(name, value);
    }
  }
}

/** The web host's `Theme`: `data-theme`, the token and scale variables (CSSOM) and `data-density` on `root`. */
export function webTheme(root: HTMLElement = document.documentElement): Theme {
  return {
    apply(theme) {
      applyThemeMode(theme.mode, root);
      applyThemeTokens(theme.tokens, root);
      applyThemeScale(theme.scale, root);
      applyThemeChart(theme.chart, root);
      applyDensity(theme.density, root);
    },
    reset() {
      applyThemeTokens(null, root);
      applyThemeScale(null, root);
      applyThemeChart(null, root);
      applyDensity(null, root);
    },
  };
}
