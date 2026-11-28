import { describe, expect, it } from 'vitest';
import vectors from '../date-range/conformance/view-time-zone.json' with { type: 'json' };
import { viewTimeZone, weekStartOf } from './clock.ts';

describe('the view clock (spec p2/43 Q1)', () => {
  for (const c of vectors.cases) {
    it(c.name, () => {
      expect(viewTimeZone(c.profile, c.device)).toBe(c.zone);
    });
  }

  it('reads calendar.week-start as an ISO weekday, else Monday (R8)', () => {
    expect(weekStartOf(7)).toBe(7);
    expect(weekStartOf(1)).toBe(1);
    expect(weekStartOf(0)).toBe(1);
    expect(weekStartOf('7')).toBe(1);
    expect(weekStartOf(undefined)).toBe(1);
  });
});
