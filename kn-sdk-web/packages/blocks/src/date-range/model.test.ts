/**
 * kn-protocol's date range vectors (`ui/conformance/date-range/resolve.json`, kn-dev spec p2/43
 * R27–R30) against the pure model; kn-core's week buckets run the same file.
 */
import { describe, expect, it } from 'vitest';
import resolve from './conformance/resolve.json' with { type: 'json' };
import {
  type CustomRange,
  customRangeValid,
  durationMs,
  type Granularity,
  PRESETS,
  type Preset,
  presetByKey,
  resolveRange,
} from './model.ts';
import { instantOf, instantText } from './zone.ts';

interface Case {
  readonly name: string;
  readonly preset?: Preset;
  readonly custom?: CustomRange['custom'];
  readonly now: string;
  readonly timeZone: string;
  readonly weekStart: number;
  readonly granularity: string;
  readonly expected: unknown;
}

describe('resolveRange', () => {
  for (const vector of resolve.cases as readonly Case[]) {
    it(vector.name, () => {
      const input: Preset | CustomRange =
        vector.custom !== undefined ? { custom: vector.custom } : (vector.preset as Preset);
      expect(
        resolveRange(input, vector.now, vector.timeZone, vector.weekStart, vector.granularity as Granularity),
      ).toEqual(vector.expected);
    });
  }

  it('every vector preset is the catalog entry of its key', () => {
    for (const vector of resolve.cases as readonly Case[]) {
      if (vector.preset !== undefined) expect(presetByKey(vector.preset.key)).toEqual(vector.preset);
    }
  });

  it('truncates now to the second and accepts a Date', () => {
    const preset = presetByKey('1h') as Preset;
    expect(resolveRange(preset, new Date('2026-03-10T12:00:00.999Z'), 'UTC', 1).to).toBe('2026-03-10T12:00:00Z');
  });

  it('a custom range of local dates compares with as many days before it', () => {
    expect(
      resolveRange(
        { custom: { from: '2026-03-29', to: '2026-03-31' } },
        '2026-04-01T00:00:00Z',
        'Europe/Berlin',
        1,
        'date',
      ),
    ).toEqual({ from: '2026-03-29', to: '2026-03-31', previousFrom: '2026-03-27', previousTo: '2026-03-29' });
  });

  it('refuses a bad week start, a positive offset and an unordered custom range', () => {
    const preset = presetByKey('this-week') as Preset;
    expect(() => resolveRange(preset, '2026-03-10T00:00:00Z', 'UTC', 0)).toThrow(RangeError);
    expect(() =>
      resolveRange({ key: 'x', label: 'x', calendar: 'day', offset: 1 }, '2026-03-10T00:00:00Z', 'UTC', 1),
    ).toThrow(RangeError);
    expect(() =>
      resolveRange(
        { custom: { from: '2026-03-02T00:00:00Z', to: '2026-03-01T00:00:00Z' } },
        '2026-03-10T00:00:00Z',
        'UTC',
        1,
      ),
    ).toThrow(RangeError);
  });
});

describe('presets', () => {
  it('the catalog has the seeded keys and every rolling duration reads', () => {
    expect(PRESETS.map((preset) => preset.key)).toEqual([
      '1h',
      '6h',
      '24h',
      '7d',
      '30d',
      '90d',
      'today',
      'yesterday',
      'this-week',
      'last-week',
      'this-month',
      'last-month',
      'this-quarter',
      'last-quarter',
      'this-half',
      'last-half',
      'this-year',
      'last-year',
    ]);
    for (const preset of PRESETS) if ('rolling' in preset) expect(durationMs(preset.rolling)).toBeGreaterThan(0);
    expect(presetByKey('nope')).toBeUndefined();
  });

  it('durations: weeks, days and time; months and years are refused', () => {
    expect(durationMs('P1W')).toBe(7 * 86_400_000);
    expect(durationMs('PT1H30M15S')).toBe(5_415_000);
    expect(() => durationMs('P1M')).toThrow(RangeError);
    expect(() => durationMs('P')).toThrow(RangeError);
    expect(() => durationMs('P1DT')).toThrow(RangeError);
  });
});

describe('customRangeValid', () => {
  it('needs both bounds and from before to', () => {
    expect(customRangeValid('2026-03-01T00:00:00Z', '2026-03-02T00:00:00Z')).toBe(true);
    expect(customRangeValid('2026-03-02', '2026-03-02')).toBe(false);
    expect(customRangeValid('2026-03-02T00:00:00Z', '2026-03-01T00:00:00Z')).toBe(false);
    expect(customRangeValid('soon', '2026-03-01T00:00:00Z')).toBe(false);
    expect(customRangeValid('2026-02-30', '2026-03-01')).toBe(false);
  });
});

describe('zone', () => {
  it('a repeated local time is its first occurrence', () => {
    // 2026-10-25 02:30 happens twice in Berlin: first at +02:00.
    expect(instantText(instantOf('Europe/Berlin', 2026, 10, 25, 2, 30))).toBe('2026-10-25T00:30:00Z');
  });

  it('a missing local time is the first instant after it', () => {
    // 2026-03-29 02:30 does not exist in Berlin; 03:00 +02:00 is the first instant after it.
    expect(instantText(instantOf('Europe/Berlin', 2026, 3, 29, 2, 30))).toBe('2026-03-29T01:00:00Z');
  });
});
