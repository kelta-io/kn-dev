import { THEME_MODE_KEY } from '@kn/ui';
import { describe, expect, it } from 'vitest';
import { MemoryStorage } from '../testing/fakes.ts';
import { THEME } from '../testing/theme.ts';
import { applyStoredThemeMode, effectiveMode, prefersDark, resolveMode, type ThemeModeDeps } from './mode.ts';

function deps(stored?: string): ThemeModeDeps & { readonly root: HTMLElement } {
  const storage = new MemoryStorage();
  if (stored !== undefined) {
    storage.setItem(THEME_MODE_KEY, stored);
  }
  return { storage, root: document.createElement('html') };
}

describe('theme/mode', () => {
  it('the cached mode is applied first: system, light or dark', () => {
    // Nothing stored: system, which leaves the choice to prefers-color-scheme.
    const system = deps();
    expect(applyStoredThemeMode(system)).toBe('system');
    expect(system.root.dataset.theme).toBeUndefined();

    const light = deps('light');
    expect(applyStoredThemeMode(light)).toBe('light');
    expect(light.root.dataset.theme).toBe('light');

    const dark = deps('dark');
    expect(applyStoredThemeMode(dark)).toBe('dark');
    expect(dark.root.dataset.theme).toBe('dark');
  });

  it('an unknown stored value is system', () => {
    const page = deps('sepia');
    expect(applyStoredThemeMode(page)).toBe('system');
    expect(page.root.dataset.theme).toBeUndefined();
  });

  it('the effective mode is the user value, else the theme default, else system', () => {
    expect(effectiveMode('dark', { ...THEME, defaultMode: 'light' })).toBe('dark');
    expect(effectiveMode(null, { ...THEME, defaultMode: 'light' })).toBe('light');
    expect(effectiveMode(undefined, null)).toBe('system');
    // A value outside the schema is no value.
    expect(effectiveMode('sepia', { ...THEME, defaultMode: 'dark' })).toBe('dark');
  });

  it('system resolves by prefers-color-scheme', () => {
    expect(resolveMode('system', true)).toBe('dark');
    expect(resolveMode('system', false)).toBe('light');
    expect(resolveMode('light', true)).toBe('light');
    expect(resolveMode('dark', false)).toBe('dark');
    const media = (matches: boolean) => (query: string) => ({ matches, media: query }) as MediaQueryList;
    expect(prefersDark(media(true))).toBe(true);
    expect(prefersDark(media(false))).toBe(false);
    expect(prefersDark(undefined)).toBe(false);
    expect(
      prefersDark(() => {
        throw new Error('no media');
      }),
    ).toBe(false);
  });
});
