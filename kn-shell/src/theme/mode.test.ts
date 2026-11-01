import { THEME_MODE_KEY } from '@kn/ui';
import { act, renderHook } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { MemoryStorage } from '../testing/fakes.ts';
import { applyStoredThemeMode, type ThemeModeDeps, useThemeMode } from './mode.ts';

function deps(stored?: string): ThemeModeDeps {
  const storage = new MemoryStorage();
  if (stored !== undefined) {
    storage.setItem(THEME_MODE_KEY, stored);
  }
  return { storage, root: document.createElement('html') };
}

describe('theme/mode', () => {
  it('system, light and dark; choice kept', () => {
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

    // A choice is applied at once and kept for the next page.
    const page = deps();
    const { result } = renderHook(() => useThemeMode(() => page));
    expect(result.current[0]).toBe('system');
    act(() => result.current[1]('dark'));
    expect(result.current[0]).toBe('dark');
    expect(page.root.dataset.theme).toBe('dark');
    expect(page.storage?.getItem(THEME_MODE_KEY)).toBe('dark');
    act(() => result.current[1]('system'));
    expect(page.root.dataset.theme).toBeUndefined();

    const next = { ...page, root: document.createElement('html') };
    expect(applyStoredThemeMode(next)).toBe('system');
  });

  it('an unknown stored value is system', () => {
    const page = deps('sepia');
    expect(applyStoredThemeMode(page)).toBe('system');
    expect(page.root.dataset.theme).toBeUndefined();
  });
});
