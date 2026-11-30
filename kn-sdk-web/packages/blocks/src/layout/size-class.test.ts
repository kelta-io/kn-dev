/** kn-protocol `ui/conformance/size-class/boundaries.json` (kn-dev spec p2/44 R2). */
import { describe, expect, it } from 'vitest';
import boundaries from './conformance/boundaries.json' with { type: 'json' };
import { sizeClass } from './size-class.ts';

describe('sizeClass', () => {
  for (const vector of boundaries.cases) {
    it(vector.name, () => {
      expect(sizeClass(vector.width)).toBe(vector.expect);
    });
  }
});
