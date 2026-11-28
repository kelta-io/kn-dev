import { describe, expect, it } from 'vitest';
import {
  applyThemeMode,
  readThemeMode,
  resolveTheme,
  storageThemeCache,
  THEME_MODE_KEY,
  type ThemeSource,
  webTheme,
  writeThemeMode,
} from './theme.ts';
import { DARK, LIGHT, tokenVar } from './tokens.ts';

describe('theme mode', () => {
  it("uses today's key and defaults to system", () => {
    expect(THEME_MODE_KEY).toBe('kelta_theme_mode');
    localStorage.removeItem(THEME_MODE_KEY);
    expect(readThemeMode()).toBe('system');
    localStorage.setItem(THEME_MODE_KEY, 'purple');
    expect(readThemeMode()).toBe('system');
  });

  it('round-trips a mode and survives blocked storage', () => {
    writeThemeMode('dark');
    expect(readThemeMode()).toBe('dark');
    const blocked = {
      getItem: () => {
        throw new Error('blocked');
      },
      setItem: () => {
        throw new Error('blocked');
      },
    };
    expect(readThemeMode(blocked)).toBe('system');
    expect(() => writeThemeMode('light', blocked)).not.toThrow();
  });

  it('applies the mode as data-theme, and system removes it', () => {
    const root = document.createElement('html');
    applyThemeMode('dark', root);
    expect(root.dataset.theme).toBe('dark');
    applyThemeMode('system', root);
    expect(root.dataset.theme).toBeUndefined();
  });
});

describe('theme resolution (kn-dev spec ops/ui-portability R21)', () => {
  const THEME: ThemeSource = {
    tokens: { light: LIGHT, dark: { ...DARK, primary: '#abcdef' } },
    density: 'normal',
    defaultMode: 'dark',
  };

  it('resolve is pure and apply is the only DOM write', () => {
    const html = document.documentElement;
    const before = { theme: html.dataset.theme, density: html.dataset.density, style: html.getAttribute('style') };
    // p2/23's order: the user's value, else the theme's, else the built-in default.
    expect(resolveTheme({ mode: null, density: undefined, theme: THEME, prefersDark: false })).toEqual({
      mode: 'dark',
      resolved: 'dark',
      density: 'normal',
      tokens: THEME.tokens.dark,
    });
    expect(resolveTheme({ mode: 'system', density: 'comfortable', theme: THEME, prefersDark: false })).toMatchObject({
      mode: 'system',
      resolved: 'light',
      density: 'comfortable',
      tokens: LIGHT,
    });
    expect(resolveTheme({ mode: 'sepia', density: 'roomy', theme: null, prefersDark: true })).toEqual({
      mode: 'system',
      resolved: 'dark',
      density: 'compact',
      tokens: null,
    });
    // Resolving wrote nothing.
    expect({ theme: html.dataset.theme, density: html.dataset.density, style: html.getAttribute('style') }).toEqual(
      before,
    );

    // The web host's Theme draws it on the root it holds, and reset returns to the built-in look.
    const root = document.createElement('html');
    const host = webTheme(root);
    host.apply(resolveTheme({ mode: null, density: null, theme: THEME, prefersDark: false }));
    expect(root.dataset.theme).toBe('dark');
    expect(root.dataset.density).toBe('normal');
    expect(root.style.getPropertyValue(tokenVar('primary'))).toBe('#abcdef');
    host.reset();
    expect(root.style.getPropertyValue(tokenVar('primary'))).toBe('');
    expect(root.dataset.density).toBeUndefined();
    expect(root.dataset.theme).toBe('dark');
  });

  it('the web ThemeCache is kelta_theme_mode', () => {
    const cache = storageThemeCache(localStorage);
    cache.writeMode('light');
    expect(localStorage.getItem(THEME_MODE_KEY)).toBe('light');
    expect(cache.readMode()).toBe('light');
    expect(storageThemeCache({ getItem: () => null } as unknown as Storage).readMode()).toBe('system');
  });
});
