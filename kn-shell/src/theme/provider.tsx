// The workspace's look (kn-dev spec p2/23 → Shell): the manifest's theme, the effective mode and
// density, applied to `<html>` on boot and whenever any of them changes (a `system` mode follows
// `prefers-color-scheme` as it changes, R1). A choice in the user menu applies at once (R2) and
// is written as the caller's own value, which roams (R5, C6); a failed write reaches no one (R6).
// Resolution is `@kn/ui`'s pure `resolveTheme`; the web host draws it with `webTheme` and caches
// the mode in its `ThemeCache` (kn-dev spec ops/ui-portability R21).
import { useApi } from '@kn/sdk/react';
import { resolveTheme, storageThemeCache, type ThemeMode, webTheme } from '@kn/ui';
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
import { type Density, type ResolvedMode, storeTheme, type UiTheme } from './apply.ts';
import { DENSITY_SETTING } from './density.ts';
import { DARK_QUERY, MODE_SETTING, prefersDark } from './mode.ts';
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
  /** Where the look is drawn; `<html>` (`@kn/ui`'s web theme) when absent. */
  readonly root?: HTMLElement | undefined;
  readonly matchMedia: ((query: string) => MediaQueryList) | undefined;
}

const browserEnv = (): ThemeEnv => ({
  storage: globalThis.localStorage,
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
  const host = useMemo(() => webTheme(root), [root]);
  const cache = useMemo(() => storageThemeCache(storage), [storage]);
  // A choice made in this page wins over the value boot read, which it has replaced on the server.
  const [modeChoice, setModeChoice] = useState<ThemeMode | null>(null);
  const [densityChoice, setDensityChoice] = useState<Density | null>(null);
  const dark = usePrefersDark(matchMedia);

  const modeValue = modeChoice ?? settings[MODE_SETTING];
  const densityValue = densityChoice ?? settings[DENSITY_SETTING];
  const look = useMemo(
    () => resolveTheme({ mode: modeValue, density: densityValue, theme, prefersDark: dark }),
    [modeValue, densityValue, theme, dark],
  );
  const { mode, resolved, density } = look;

  useLayoutEffect(() => {
    host.apply(look);
    // The server's value now decides; the caches only serve the next page's first paint. No
    // cache is written for a mode it already reads as (nothing cached is system).
    if (cache.readMode() !== mode) {
      cache.writeMode(mode);
    }
    storeTheme(storage, slug, theme);
  }, [look, mode, theme, host, cache, storage, slug]);

  // Leaving the workspace returns to the built-in look; the cached mode stays on `<html>`.
  useLayoutEffect(() => () => host.reset(), [host]);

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
