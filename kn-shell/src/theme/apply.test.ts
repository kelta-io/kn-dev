import { COLOR_TOKENS, DARK, DEFAULT_SCALE, LIGHT, SCALE_VARIABLES, type ThemeScale, tokenVar } from '@kn/ui';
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
      scale: null,
      chart: null,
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
    // Kn-dev spec ops/ui-ledger R3: a theme stored before `info` is valid and draws the built-in info.
    const { info: _light, ...light } = LIGHT;
    const { info: _dark, ...dark } = DARK;
    const old = toTheme(row({ tokens: { light: { ...light, primary: '#123456' }, dark } }));
    expect(old?.tokens.light.info).toBe(LIGHT.info);
    expect(old?.tokens.dark.info).toBe(DARK.info);
    expect(old?.tokens.light.primary).toBe('#123456');
    expect(toTheme(row({ tokens: { light: { ...LIGHT, info: 'blue' }, dark: DARK } }))).toBeNull();
    expect(toTheme('theme')).toBeNull();
  });

  it('a bad logo is no logo; an unknown density or mode is the default', () => {
    expect(toTheme(row({ logo: { light: 'http://images.example.com/logo.png' } }))?.logo).toBeNull();
    expect(toTheme(row({ logo: { light: 'javascript:alert(1)' } }))?.logo).toBeNull();
    expect(toTheme(row({ logo: { light: 'not a url' } }))?.logo).toBeNull();
    expect(toTheme(row({ logo: { light: `https://a.example.com/${'x'.repeat(2048)}` } }))?.logo).toBeNull();
    expect(toTheme(row({ logo: null }))?.logo).toBeNull();
    const odd = toTheme(row({ density: 'roomy', defaultMode: 'sepia' }));
    expect(odd?.density).toBe('normal');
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

  // kn-dev spec ops/ui-portability R35, R36: a theme's scale is data the shell applies whole.
  const SCALE: ThemeScale = {
    ...DEFAULT_SCALE,
    typography: { ...DEFAULT_SCALE.typography, family: { body: 'serif', heading: 'serif', mono: 'mono' } },
    radius: { none: 0, sm: 3, md: 9, lg: 12 },
  };

  it("a row's scale is read whole; a malformed one is the built-in scale, the theme still applies", () => {
    const withScale = (scale: unknown) => row({ tokens: { light: LIGHT, dark: DARK, scale } });
    expect(toTheme(withScale(SCALE))?.scale).toEqual(SCALE);
    expect(toTheme(withScale({ ...SCALE, radius: { ...SCALE.radius, md: 33 } }))?.scale).toBeNull();
    expect(toTheme(withScale({ ...SCALE, extra: 1 }))?.scale).toBeNull();
    const { radius: _r, ...noRadius } = SCALE;
    const theme = toTheme(withScale(noRadius));
    expect(theme?.scale).toBeNull();
    expect(theme?.tokens.light).toEqual(LIGHT);
  });

  it('first paint draws the stored scale; no theme returns to the built-in scale', () => {
    const storage = new MemoryStorage();
    const themed = { ...THEME, scale: SCALE };
    storeTheme(storage, 'acme-co', themed);
    const stored = readStoredTheme(storage, 'acme-co');
    expect(stored).toEqual(themed);
    const root = document.createElement('html');
    applyThemeFor(stored, 'light', root);
    expect(root.style.getPropertyValue('--kn-radius-md')).toBe('9px');
    expect(root.style.getPropertyValue('--kn-font-sans')).toContain('serif');
    applyThemeFor(null, 'light', root);
    for (const name of SCALE_VARIABLES) {
      expect(root.style.getPropertyValue(name)).toBe('');
    }
  });
});

describe('theme/apply › the chart palette (kn-dev spec p2/43 R34)', () => {
  it('a complete tokens.chart is read and applied for the mode; anything else is the built-in palette', () => {
    const light = ['#4f46e5', '#0e7490', '#c2410c', '#15803d', '#be185d', '#7c3aed', '#a16207', '#475569'];
    const dark = ['#818cf8', '#22d3ee', '#fb923c', '#4ade80', '#f472b6', '#c4b5fd', '#facc15', '#94a3b8'];
    const row = (chart?: unknown) => ({
      name: 'brand',
      tokens: { light: { ...LIGHT }, dark: { ...DARK }, ...(chart === undefined ? {} : { chart }) },
      density: 'compact',
      defaultMode: 'system',
    });
    expect(toTheme(row())?.chart).toBeNull();
    const themed = toTheme(row({ light, dark }));
    expect(themed?.chart).toEqual({ light, dark });
    expect(toTheme(row({ light }))?.chart).toBeNull();
    const root = document.createElement('div');
    applyThemeFor(themed ?? null, 'dark', root);
    expect(root.style.getPropertyValue('--kn-chart-3')).toBe('#fb923c');
    applyThemeFor(null, 'dark', root);
    expect(root.style.getPropertyValue('--kn-chart-3')).toBe('');
  });
});
