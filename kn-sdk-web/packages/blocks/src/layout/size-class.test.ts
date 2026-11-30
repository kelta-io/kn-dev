import { describe, expect, it } from 'vitest';
import { sizeClass } from './size-class.ts';

describe('sizeClass (kn-dev spec p2/44 R2)', () => {
  it.each([
    [0, 'compact'],
    [599.9, 'compact'],
    [600, 'medium'],
    [839, 'medium'],
    [840, 'expanded'],
    [Number.NaN, 'compact'],
  ] as const)('%s points is %s', (width, expected) => {
    expect(sizeClass(width)).toBe(expected);
  });
});
