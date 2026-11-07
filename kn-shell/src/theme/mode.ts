// Theme mode (spec p1/11 → Theming → Mode, R31; kn-dev spec p2/23 → Shell, R1, R2, C6): light,
// dark or system, applied as `data-theme` on `<html>`. After boot the effective mode is the
// caller's `ui.theme.mode`, else the theme's `defaultMode`, else system. `localStorage`
// `kelta_theme_mode` is only a warm cache: the entry module applies it first, and the shell
// rewrites it with the effective mode once boot has read the server's. A cached mode with no
// server value is never pushed up.
import { applyThemeMode, readThemeMode, THEME_MODES, type ThemeMode } from '@kn/ui';
import type { ResolvedMode, UiTheme } from './apply.ts';

export const MODE_SETTING = 'ui.theme.mode';

/** The media query `system` follows (R1). */
export const DARK_QUERY = '(prefers-color-scheme: dark)';

export interface ThemeModeDeps {
  readonly storage: Storage | undefined;
  readonly root: HTMLElement;
}

const browserDeps = (): ThemeModeDeps => ({ storage: globalThis.localStorage, root: document.documentElement });

export const isThemeMode = (value: unknown): value is ThemeMode => THEME_MODES.some((mode) => mode === value);

/** Applies the cached mode (system when none). The entry module calls it first. */
export function applyStoredThemeMode(deps: ThemeModeDeps = browserDeps()): ThemeMode {
  const mode = readThemeMode(deps.storage);
  applyThemeMode(mode, deps.root);
  return mode;
}

/** The mode to show: the user value, else the theme's default, else system. */
export function effectiveMode(setting: unknown, theme: UiTheme | null): ThemeMode {
  if (isThemeMode(setting)) {
    return setting;
  }
  return theme?.defaultMode ?? 'system';
}

/** The token map a mode shows: `system` is the browser's `prefers-color-scheme`. */
export function resolveMode(mode: ThemeMode, prefersDark: boolean): ResolvedMode {
  if (mode === 'system') {
    return prefersDark ? 'dark' : 'light';
  }
  return mode;
}

/** Whether the browser prefers dark; false when it cannot tell. */
export function prefersDark(matchMedia: ((query: string) => MediaQueryList) | undefined): boolean {
  try {
    return matchMedia?.(DARK_QUERY).matches === true;
  } catch {
    return false;
  }
}
