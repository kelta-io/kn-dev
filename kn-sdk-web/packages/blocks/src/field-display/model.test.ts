import { describe, expect, it } from 'vitest';
import { valueFormatProblem } from '../view-runtime/values.ts';
import { membersFor, withKind, withMember } from './model.ts';

describe('a date and time in a form of its date (kn-dev spec p8/45 R17)', () => {
  it('takes `time` with the forms that say a day, and on a datetime only', () => {
    for (const dateForm of ['short', 'medium', 'long', 'full', 'monthDay']) {
      expect(valueFormatProblem({ kind: 'datetime', dateForm, time: true }), dateForm).toBeNull();
    }
    expect(valueFormatProblem({ kind: 'datetime', time: true })).toBeNull();
    for (const dateForm of ['time', 'monthYear', 'year', 'weekday']) {
      expect(valueFormatProblem({ kind: 'datetime', dateForm, time: true }), dateForm).toBe('/time');
      expect(valueFormatProblem({ kind: 'datetime', dateForm, time: false }), dateForm).toBeNull();
    }
    expect(valueFormatProblem({ kind: 'date', dateForm: 'short', time: true })).toBe('/time');
  });

  it('offers `time` where it changes the text, and drops it with the form that took it', () => {
    expect(membersFor({ kind: 'datetime' })).not.toContain('time');
    expect(membersFor({ kind: 'datetime', dateForm: 'short' })).toContain('time');
    expect(membersFor({ kind: 'date', dateForm: 'short' })).not.toContain('time');
    const timed = { kind: 'datetime', dateForm: 'long', time: true } as const;
    expect(withMember(timed, 'dateForm', 'full')).toEqual({ ...timed, dateForm: 'full' });
    expect(withMember(timed, 'dateForm', 'year')).toEqual({ kind: 'datetime', dateForm: 'year' });
    expect(withKind(timed, 'date')).toEqual({ kind: 'date', dateForm: 'long' });
  });
});
