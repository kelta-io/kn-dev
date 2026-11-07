// A theme is data (spec p1/11 → Theming; kn-dev spec p2/23 → Shell, C7): the manifest's
// `ui-themes` row, whose token map for the resolved mode is applied through CSSOM
// (`style.setProperty` on `<html>`, allowed by the CSP), never a style element. Null is the
// built-in theme, which `@kn/ui`'s stylesheet already holds. The last theme is kept per workspace
// in `localStorage` (`kelta_theme:<slug>`) so the entry module paints it before mount.
import { applyTokens, COLOR_TOKENS, type ColorToken, type ThemeMode, type TokenMap, tokenVar } from '@kn/ui';
import { readKey, removeKey, themeKey, writeKey } from '../auth/keys.ts';

export const DENSITIES = ['compact', 'normal', 'comfortable'] as const;
export type Density = (typeof DENSITIES)[number];

/** The mode a token map is chosen by: `system` resolved with `prefers-color-scheme`. */
export type ResolvedMode = 'light' | 'dark';

export interface ThemeLogo {
  /** `https://` URLs; `dark` is `light` when the row gave none. */
  readonly light: string;
  readonly dark: string;
}

/** The manifest's `ui-themes` resource (kn-protocol `ui-manifest.v1` → `$defs/theme`), checked. */
export interface UiTheme {
  readonly name: string;
  readonly tokens: Readonly<Record<ResolvedMode, TokenMap>>;
  readonly logo: ThemeLogo | null;
  readonly density: Density;
  readonly defaultMode: ThemeMode;
}

const HEX = /^#[0-9a-f]{6}$/;
const MODES: readonly ThemeMode[] = ['light', 'dark', 'system'];
const MAX_URL = 2048;

const record = (value: unknown): Record<string, unknown> | null =>
  typeof value === 'object' && value !== null && !Array.isArray(value) ? (value as Record<string, unknown>) : null;

/** A complete map of `COLOR_TOKENS`, each `#rrggbb` in lower case; anything else is null. */
function toTokenMap(value: unknown): TokenMap | null {
  const map = record(value);
  if (map === null) {
    return null;
  }
  const tokens: Partial<Record<ColorToken, string>> = {};
  for (const token of COLOR_TOKENS) {
    const color = map[token];
    if (typeof color !== 'string' || !HEX.test(color)) {
      return null;
    }
    tokens[token] = color;
  }
  return tokens as TokenMap;
}

const isHttpsUrl = (value: unknown): value is string => {
  if (typeof value !== 'string' || value.length > MAX_URL) {
    return false;
  }
  try {
    return new URL(value).protocol === 'https:';
  } catch {
    return false;
  }
};

function toLogo(value: unknown): ThemeLogo | null {
  const logo = record(value);
  if (logo === null || !isHttpsUrl(logo.light)) {
    return null;
  }
  return { light: logo.light, dark: isHttpsUrl(logo.dark) ? logo.dark : logo.light };
}

/**
 * A `ui-themes` row's attributes, or null when its name or either token map is malformed: a theme
 * the shell cannot apply whole is not applied at all. A bad logo is no logo; an unknown density
 * or mode is the default.
 */
export function toTheme(attributes: unknown): UiTheme | null {
  const a = record(attributes);
  const tokens = record(a?.tokens);
  const light = toTokenMap(tokens?.light);
  const dark = toTokenMap(tokens?.dark);
  if (a === null || typeof a.name !== 'string' || a.name === '' || light === null || dark === null) {
    return null;
  }
  const density = DENSITIES.find((value) => value === a.density) ?? 'compact';
  const defaultMode = MODES.find((value) => value === a.defaultMode) ?? 'system';
  return { name: a.name, tokens: { light, dark }, logo: toLogo(a.logo), density, defaultMode };
}

/** Applies `map` over the built-in tokens; `null` returns to them. */
export function applyTheme(map: Partial<TokenMap> | null, root: HTMLElement = document.documentElement): void {
  for (const token of COLOR_TOKENS) {
    root.style.removeProperty(tokenVar(token));
  }
  if (map !== null) {
    applyTokens(map, root);
  }
}

/** The theme's map for `resolved`, or the built-in tokens for no theme. */
export function applyThemeFor(
  theme: UiTheme | null,
  resolved: ResolvedMode,
  root: HTMLElement = document.documentElement,
): void {
  applyTheme(theme === null ? null : theme.tokens[resolved], root);
}

/** Keeps the theme for the next page's first paint; no theme removes the key. */
export function storeTheme(storage: Storage, slug: string, theme: UiTheme | null): void {
  if (theme === null) {
    removeKey(storage, themeKey(slug));
    return;
  }
  writeKey(storage, themeKey(slug), JSON.stringify(theme));
}

/** The stored theme, checked as a manifest row is: anything malformed reads as none. */
export function readStoredTheme(storage: Storage, slug: string): UiTheme | null {
  const raw = readKey(storage, themeKey(slug));
  if (raw === null) {
    return null;
  }
  try {
    return toTheme(JSON.parse(raw));
  } catch {
    return null;
  }
}
