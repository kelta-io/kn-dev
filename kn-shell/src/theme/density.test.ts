import { describe, expect, it } from 'vitest';
import { THEME } from '../testing/theme.ts';
import { applyDensity, clearDensity, effectiveDensity, isDensity } from './density.ts';

describe('theme/density', () => {
  it('the user value, else the theme density, else compact', () => {
    expect(effectiveDensity('comfortable', { ...THEME, density: 'normal' })).toBe('comfortable');
    expect(effectiveDensity(null, { ...THEME, density: 'normal' })).toBe('normal');
    expect(effectiveDensity(undefined, null)).toBe('compact');
    expect(effectiveDensity('roomy', null)).toBe('compact');
    expect(isDensity('normal')).toBe(true);
    expect(isDensity(1)).toBe(false);
  });

  it('is data-density on the root', () => {
    const root = document.createElement('html');
    applyDensity('comfortable', root);
    expect(root.dataset.density).toBe('comfortable');
    clearDensity(root);
    expect(root.dataset.density).toBeUndefined();
  });
});
