// Theme mode (spec p1/11 → Theming → Mode, R31; kn-dev spec p2/23 → Shell, R1, R2, C6): light,
// dark or system, applied as `data-theme` on `<html>`. After boot the effective mode is the
// caller's `ui.theme.mode`, else the theme's `defaultMode`, else system: `@kn/ui`'s pure
// resolution (kn-dev spec ops/ui-portability R21), which this module re-exports. `localStorage`
// `kelta_theme_mode` is only a warm cache (the web host's `ThemeCache`): the entry module applies it
// first, and the shell rewrites it with the effective mode once boot has read the server's. A
// cached mode with no server value is never pushed up.
import { applyThemeMode, readThemeMode, type ThemeMode } from '@kn/ui';

export { effectiveMode, isThemeMode, resolveMode } from '@kn/ui';

export const MODE_SETTING = 'ui.theme.mode';

/** The media query `system` follows (R1). */
export const DARK_QUERY = '(prefers-color-scheme: dark)';

/** Where the cached mode is read and drawn; the browser's `localStorage` and `<html>` when absent. */
export interface ThemeModeDeps {
  readonly storage?: Storage | undefined;
  readonly root?: HTMLElement | undefined;
}

/** Applies the cached mode (system when none). The entry module calls it first. */
export function applyStoredThemeMode(deps: ThemeModeDeps = {}): ThemeMode {
  const mode = readThemeMode(deps.storage);
  applyThemeMode(mode, deps.root);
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
