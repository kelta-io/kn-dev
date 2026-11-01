// Theme mode (spec p1/11 → Theming → Mode; R31): light, dark or system, chosen in the user menu,
// kept in `localStorage` `kelta_theme_mode` and applied as `data-theme` on `<html>`. The entry
// module applies the stored mode as its first statement; this hook is the menu's choice.
import { applyThemeMode, readThemeMode, type ThemeMode, writeThemeMode } from '@kn/ui';
import { useCallback, useState } from 'react';

export interface ThemeModeDeps {
  readonly storage: Storage | undefined;
  readonly root: HTMLElement;
}

const browserDeps = (): ThemeModeDeps => ({ storage: globalThis.localStorage, root: document.documentElement });

/** Applies the stored mode (system when none). The entry module calls it first. */
export function applyStoredThemeMode(deps: ThemeModeDeps = browserDeps()): ThemeMode {
  const mode = readThemeMode(deps.storage);
  applyThemeMode(mode, deps.root);
  return mode;
}

export function useThemeMode(deps: () => ThemeModeDeps = browserDeps): [ThemeMode, (mode: ThemeMode) => void] {
  const [mode, setMode] = useState<ThemeMode>(() => readThemeMode(deps().storage));
  const choose = useCallback(
    (next: ThemeMode) => {
      const { storage, root } = deps();
      writeThemeMode(next, storage);
      applyThemeMode(next, root);
      setMode(next);
    },
    [deps],
  );
  return [mode, choose];
}
