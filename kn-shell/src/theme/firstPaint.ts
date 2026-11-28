// First paint (kn-dev spec p2/23 → Shell → First paint): before React mounts, the entry module
// applies the cached mode and the workspace's last theme, so a themed tenant does not flash the
// built-in tokens on reload. The workspace is the path's first segment, as boot reads it.
import { parseLocation } from '../boot/tenant.ts';
import { applyThemeFor, readStoredTheme } from './apply.ts';
import { applyStoredThemeMode, prefersDark, resolveMode } from './mode.ts';

export interface FirstPaintDeps {
  readonly storage: Storage;
  /** Where the look is drawn; `<html>` (`@kn/ui`'s web theme) when absent. */
  readonly root?: HTMLElement | undefined;
  readonly pathname: string;
  readonly matchMedia: ((query: string) => MediaQueryList) | undefined;
}

const browserDeps = (): FirstPaintDeps => ({
  storage: globalThis.localStorage,
  pathname: globalThis.location.pathname,
  matchMedia: globalThis.matchMedia?.bind(globalThis),
});

/** Applies the cached mode, then the stored theme of the path's workspace, if any. */
export function applyFirstPaint(deps: FirstPaintDeps = browserDeps()): void {
  const mode = applyStoredThemeMode(deps);
  const where = parseLocation(deps.pathname);
  if (where.kind === 'chooser' || where.kind === 'not-a-workspace') {
    return;
  }
  const theme = readStoredTheme(deps.storage, where.slug);
  if (theme !== null) {
    applyThemeFor(theme, resolveMode(mode, prefersDark(deps.matchMedia)), deps.root);
  }
}
