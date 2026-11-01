import { COLOR_TOKENS, DARK, LIGHT, tokenVar } from '@kn/ui';
import { describe, expect, it } from 'vitest';
import { applyTheme } from './apply.ts';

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
