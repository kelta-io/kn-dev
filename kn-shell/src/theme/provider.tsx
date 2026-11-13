// The workspace's look (kn-dev spec p2/23 → Shell): the manifest's theme, the effective mode and
// density, applied to `<html>` on boot and whenever any of them changes (a `system` mode follows
// `prefers-color-scheme` as it changes, R1). A choice in the user menu applies at once (R2) and
// is written as the caller's own value, which roams (R5, C6); a failed write reaches no one (R6).
import { useApi } from '@kn/sdk/react';
import { applyThemeMode, readThemeMode, type ThemeMode, writeThemeMode } from '@kn/ui';
import {
  createContext,
  type ReactNode,
  useCallback,
  useContext,
  useLayoutEffect,
  useMemo,
  useState,
  useSyncExternalStore,
} from 'react';
import { applyTheme, applyThemeFor, type Density, type ResolvedMode, storeTheme, type UiTheme } from './apply.ts';
import { applyDensity, clearDensity, DENSITY_SETTING, effectiveDensity } from './density.ts';
import { DARK_QUERY, effectiveMode, MODE_SETTING, prefersDark, resolveMode } from './mode.ts';
import { writeOwnSetting } from './settings.ts';

export interface ThemeValue {
  readonly theme: UiTheme | null;
  readonly mode: ThemeMode;
  readonly resolved: ResolvedMode;
  readonly density: Density;
  readonly chooseMode: (mode: ThemeMode) => void;
  readonly chooseDensity: (density: Density) => void;
}

export interface ThemeEnv {
  readonly storage: Storage;
  readonly root: HTMLElement;
  readonly matchMedia: ((query: string) => MediaQueryList) | undefined;
}

const browserEnv = (): ThemeEnv => ({
  storage: globalThis.localStorage,
  root: document.documentElement,
  matchMedia: globalThis.matchMedia?.bind(globalThis),
});

const ThemeContext = createContext<ThemeValue | null>(null);

/** `prefers-color-scheme: dark`, re-read when the browser's preference changes. */
function usePrefersDark(matchMedia: ThemeEnv['matchMedia']): boolean {
  const subscribe = useCallback(
    (notify: () => void) => {
      let query: MediaQueryList | undefined;
      try {
        query = matchMedia?.(DARK_QUERY);
      } catch {
        query = undefined;
      }
      query?.addEventListener('change', notify);
      return () => query?.removeEventListener('change', notify);
    },
    [matchMedia],
  );
  const snapshot = useCallback(() => prefersDark(matchMedia), [matchMedia]);
  return useSyncExternalStore(subscribe, snapshot, () => false);
}

export function ThemeProvider({
  slug,
  theme,
  settings,
  env,
  children,
}: {
  readonly slug: string;
  readonly theme: UiTheme | null;
  /** The effective client settings boot read: `ui.theme.mode` and `ui.density`. */
  readonly settings: Readonly<Record<string, unknown>>;
  readonly env?: ThemeEnv;
  readonly children: ReactNode;
}): ReactNode {
  const api = useApi();
  const { storage, root, matchMedia } = useMemo(() => env ?? browserEnv(), [env]);
  // A choice made in this page wins over the value boot read, which it has replaced on the server.
  const [modeChoice, setModeChoice] = useState<ThemeMode | null>(null);
  const [densityChoice, setDensityChoice] = useState<Density | null>(null);
  const dark = usePrefersDark(matchMedia);

  const mode = modeChoice ?? effectiveMode(settings[MODE_SETTING], theme);
  const density = densityChoice ?? effectiveDensity(settings[DENSITY_SETTING], theme);
  const resolved = resolveMode(mode, dark);

  useLayoutEffect(() => {
    applyThemeMode(mode, root);
    applyThemeFor(theme, resolved, root);
    applyDensity(density, root);
    // The server's value now decides; the caches only serve the next page's first paint. No
    // cache is written for a mode it already reads as (nothing cached is system).
    if (readThemeMode(storage) !== mode) {
      writeThemeMode(mode, storage);
    }
    storeTheme(storage, slug, theme);
  }, [mode, resolved, density, theme, root, storage, slug]);

  // Leaving the workspace returns to the built-in look; the cached mode stays on `<html>`.
  useLayoutEffect(
    () => () => {
      applyTheme(null, root);
      clearDensity(root);
    },
    [root],
  );

  const chooseMode = useCallback(
    (next: ThemeMode) => {
      setModeChoice(next);
      writeOwnSetting(api, MODE_SETTING, next).catch(() => undefined);
    },
    [api],
  );
  const chooseDensity = useCallback(
    (next: Density) => {
      setDensityChoice(next);
      writeOwnSetting(api, DENSITY_SETTING, next).catch(() => undefined);
    },
    [api],
  );

  const value = useMemo<ThemeValue>(
    () => ({ theme, mode, resolved, density, chooseMode, chooseDensity }),
    [theme, mode, resolved, density, chooseMode, chooseDensity],
  );
  return <ThemeContext.Provider value={value}>{children}</ThemeContext.Provider>;
}

export function useTheme(): ThemeValue {
  const value = useContext(ThemeContext);
  if (value === null) {
    throw new Error('useTheme: no ThemeProvider above this component');
  }
  return value;
}

/** The theme, or null outside a `ThemeProvider` (an isolated frame's `context`, kn-dev spec p4/14 C14). */
export function useOptionalTheme(): ThemeValue | null {
  return useContext(ThemeContext);
}
