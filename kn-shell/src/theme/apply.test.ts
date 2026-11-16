import { COLOR_TOKENS, DARK, LIGHT, tokenVar } from '@kn/ui';
import { describe, expect, it } from 'vitest';
import { MemoryStorage } from '../testing/fakes.ts';
import { THEME } from '../testing/theme.ts';
import { applyTheme, applyThemeFor, readStoredTheme, storeTheme, toTheme } from './apply.ts';

describe('theme/apply', () => {
  it('a token map is applied through CSSOM', () => {
    const root = document.createElement('html');
    applyTheme({ primary: DARK.primary, bg: DARK.bg }, root);
    expect(root.style.getPropertyValue(tokenVar('primary'))).toBe(DARK.primary);
    expect(root.style.getPropertyValue(tokenVar('bg'))).toBe(DARK.bg);
    // Another map replaces the first; tokens it leaves out return to the built-in ones.
    applyTheme({ primary: LIGHT.primary }, root);
    expect(root.style.getPropertyValue(tokenVar('primary'))).toBe(LIGHT.primary);
    expect(root.style.getPropertyValue(tokenVar('bg'))).toBe('');
    applyTheme(null, root);
    for (const token of COLOR_TOKENS) {
      expect(root.style.getPropertyValue(tokenVar(token))).toBe('');
    }
  });

  it('no style element is inserted', () => {
    const before = document.querySelectorAll('style, link[rel="stylesheet"]').length;
    applyTheme(DARK, document.documentElement);
    expect(document.querySelectorAll('style, link[rel="stylesheet"]').length).toBe(before);
    expect(document.documentElement.getAttribute('style')).toContain(tokenVar('primary'));
    applyTheme(null, document.documentElement);
  });
});

describe('theme/apply › the manifest theme', () => {
  const row = (overrides: Record<string, unknown> = {}) => ({
    name: 'brand',
    tokens: { light: { ...LIGHT }, dark: { ...DARK } },
    logo: { light: 'https://images.example.com/logo.png' },
    density: 'comfortable',
    defaultMode: 'dark',
    ...overrides,
  });

  it('a well-formed row is read whole; dark logo defaults to light', () => {
    expect(toTheme(row())).toEqual({
      name: 'brand',
      tokens: { light: LIGHT, dark: DARK },
      logo: { light: 'https://images.example.com/logo.png', dark: 'https://images.example.com/logo.png' },
      density: 'comfortable',
      defaultMode: 'dark',
    });
    const both = toTheme(row({ logo: { light: 'https://a.example.com/l.png', dark: 'https://a.example.com/d.png' } }));
    expect(both?.logo).toEqual({ light: 'https://a.example.com/l.png', dark: 'https://a.example.com/d.png' });
  });

  it('a token map that is partial or not #rrggbb is no theme', () => {
    const { primary: _dropped, ...partial } = LIGHT;
    expect(toTheme(row({ tokens: { light: partial, dark: DARK } }))).toBeNull();
    expect(toTheme(row({ tokens: { light: { ...LIGHT, bg: 'red' }, dark: DARK } }))).toBeNull();
    expect(toTheme(row({ tokens: { light: { ...LIGHT, bg: '#FFFFFF' }, dark: DARK } }))).toBeNull();
    expect(toTheme(row({ tokens: { light: { ...LIGHT, bg: '#fff;color:red' }, dark: DARK } }))).toBeNull();
    expect(toTheme(row({ tokens: { light: LIGHT } }))).toBeNull();
    expect(toTheme(row({ name: '' }))).toBeNull();
    expect(toTheme(null)).toBeNull();
    expect(toTheme('theme')).toBeNull();
  });

  it('a bad logo is no logo; an unknown density or mode is the default', () => {
    expect(toTheme(row({ logo: { light: 'http://images.example.com/logo.png' } }))?.logo).toBeNull();
    expect(toTheme(row({ logo: { light: 'javascript:alert(1)' } }))?.logo).toBeNull();
    expect(toTheme(row({ logo: { light: 'not a url' } }))?.logo).toBeNull();
    expect(toTheme(row({ logo: { light: `https://a.example.com/${'x'.repeat(2048)}` } }))?.logo).toBeNull();
    expect(toTheme(row({ logo: null }))?.logo).toBeNull();
    const odd = toTheme(row({ density: 'roomy', defaultMode: 'sepia' }));
    expect(odd?.density).toBe('compact');
    expect(odd?.defaultMode).toBe('system');
  });

  it('the map of the resolved mode is applied; no theme is the built-in tokens', () => {
    const root = document.createElement('html');
    applyThemeFor(THEME, 'dark', root);
    expect(root.style.getPropertyValue(tokenVar('primary'))).toBe('#abcdef');
    applyThemeFor(THEME, 'light', root);
    expect(root.style.getPropertyValue(tokenVar('primary'))).toBe('#123456');
    applyThemeFor(null, 'light', root);
    expect(root.style.getPropertyValue(tokenVar('primary'))).toBe('');
  });

  it('the theme is kept per workspace and read back only when well formed', () => {
    const storage = new MemoryStorage();
    storeTheme(storage, 'acme-co', THEME);
    expect(storage.getItem('kelta_theme:acme-co')).not.toBeNull();
    expect(readStoredTheme(storage, 'acme-co')).toEqual(THEME);
    expect(readStoredTheme(storage, 'other-co')).toBeNull();
    storage.setItem('kelta_theme:other-co', '{not json');
    expect(readStoredTheme(storage, 'other-co')).toBeNull();
    storage.setItem(
      'kelta_theme:other-co',
      JSON.stringify({ ...THEME, tokens: { light: { bg: 'url(x)' }, dark: DARK } }),
    );
    expect(readStoredTheme(storage, 'other-co')).toBeNull();
    storeTheme(storage, 'acme-co', null);
    expect(storage.getItem('kelta_theme:acme-co')).toBeNull();
  });
});
