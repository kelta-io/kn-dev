/** kn-protocol's format vectors (`ui/conformance/format/value.json`, kn-dev spec p2/43 R33) against `formatValue`. */
import { describe, expect, it } from 'vitest';
import vectors from './conformance/value.json' with { type: 'json' };
import { formatBytes, formatDuration, formatValue, MISSING, type ValueFormat } from './value.ts';

/** ICU versions differ in which space they put before a day period or a currency sign. */
const spaces = (text: string) => text.replace(/[\u00a0\u202f]/g, ' ');

interface Case {
  readonly name: string;
  readonly value: unknown;
  readonly format: ValueFormat | null;
  readonly locale: string;
  readonly timeZone: string;
  readonly expected: string;
}

describe('formatValue', () => {
  for (const vector of vectors.cases as readonly Case[]) {
    it(vector.name, () => {
      const text = formatValue(vector.value, vector.format ?? undefined, {
        locale: vector.locale,
        timeZone: vector.timeZone,
      });
      expect(spaces(text)).toBe(spaces(vector.expected));
    });
  }

  it('undefined and non-finite numbers are a dash', () => {
    const context = { locale: 'en-US', timeZone: 'UTC' };
    expect(formatValue(undefined, undefined, context)).toBe(MISSING);
    expect(formatValue(Number.NaN, { kind: 'number' }, context)).toBe(MISSING);
    expect(formatValue({ a: 1 }, { kind: 'text' }, context)).toBe('{"a":1}');
  });

  it('the data table shares duration and bytes', () => {
    expect(formatDuration(7_440_000, 'en')).toBe('2 h 4 min');
    expect(formatBytes(-2048, 'en')).toBe('-2.05 KB');
  });
});
