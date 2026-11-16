import { THEME_MODE_KEY, tokenVar } from '@kn/ui';
import { describe, expect, it } from 'vitest';
import { MemoryStorage } from '../testing/fakes.ts';
import { staticMedia } from '../testing/shell.tsx';
import { THEME } from '../testing/theme.ts';
import { storeTheme } from './apply.ts';
import { applyFirstPaint } from './firstPaint.ts';

function paint(pathname: string, setup: (storage: MemoryStorage) => void, dark = false) {
  const storage = new MemoryStorage();
  setup(storage);
  const root = document.createElement('html');
  applyFirstPaint({ storage, root, pathname, matchMedia: (query) => staticMedia(query, dark) });
  return root;
}

describe('theme/firstPaint', () => {
  it('the workspace’s last theme is painted in the cached mode before mount', () => {
    const light = paint('/acme-co/app/home', (storage) => storeTheme(storage, 'acme-co', THEME));
    expect(light.style.getPropertyValue(tokenVar('primary'))).toBe('#123456');
    const dark = paint('/acme-co/app/home', (storage) => {
      storeTheme(storage, 'acme-co', THEME);
      storage.setItem(THEME_MODE_KEY, 'dark');
    });
    expect(dark.dataset.theme).toBe('dark');
    expect(dark.style.getPropertyValue(tokenVar('primary'))).toBe('#abcdef');
    // System follows the browser.
    const system = paint('/acme-co/login', (storage) => storeTheme(storage, 'acme-co', THEME), true);
    expect(system.style.getPropertyValue(tokenVar('primary'))).toBe('#abcdef');
  });

  it('another workspace’s theme, a malformed one or no workspace paints the built-in tokens', () => {
    const other = paint('/other-co/app', (storage) => storeTheme(storage, 'acme-co', THEME));
    expect(other.style.getPropertyValue(tokenVar('primary'))).toBe('');
    const bad = paint('/acme-co/app', (storage) => storage.setItem('kelta_theme:acme-co', '{"tokens":1}'));
    expect(bad.style.getPropertyValue(tokenVar('primary'))).toBe('');
    const chooser = paint('/', (storage) => storage.setItem(THEME_MODE_KEY, 'dark'));
    expect(chooser.dataset.theme).toBe('dark');
    expect(chooser.getAttribute('style')).toBeNull();
    expect(paint('/Not_A_Slug', () => undefined).getAttribute('style')).toBeNull();
  });
});
