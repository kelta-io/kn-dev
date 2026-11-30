import { describe, expect, it } from 'vitest';
import { rovingIndex } from './keys.ts';

describe('rovingIndex', () => {
  it('moves and wraps along its axis', () => {
    expect(rovingIndex('ArrowRight', 0, 3, 'horizontal')).toBe(1);
    expect(rovingIndex('ArrowRight', 2, 3, 'horizontal')).toBe(0);
    expect(rovingIndex('ArrowLeft', 0, 3, 'horizontal')).toBe(2);
    expect(rovingIndex('ArrowDown', 1, 3, 'vertical')).toBe(2);
    expect(rovingIndex('ArrowDown', 1, 3, 'horizontal')).toBeNull();
    expect(rovingIndex('Home', 2, 3, 'vertical')).toBe(0);
    expect(rovingIndex('End', 0, 3, 'vertical')).toBe(2);
  });

  it('mirrors left and right in right-to-left text', () => {
    expect(rovingIndex('ArrowLeft', 0, 3, 'horizontal', true)).toBe(1);
    expect(rovingIndex('ArrowRight', 0, 3, 'horizontal', true)).toBe(2);
  });
});
