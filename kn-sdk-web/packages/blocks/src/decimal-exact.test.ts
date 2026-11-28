import { describe, expect, it } from 'vitest';
import {
  abs,
  compare,
  decimalText,
  divide,
  fixedText,
  multiply,
  parseDecimal,
  round,
  subtract,
} from './decimal-exact.ts';

function d(value: unknown) {
  const parsed = parseDecimal(value);
  if (parsed === null) throw new Error(`not a decimal: ${String(value)}`);
  return parsed;
}

describe('exact decimal', () => {
  it('parses JSON numbers and decimal strings exactly', () => {
    expect(decimalText(d(0.1))).toBe('0.1');
    expect(decimalText(d('0.10'))).toBe('0.1');
    expect(decimalText(d('-.5'))).toBe('-0.5');
    expect(decimalText(d('+3.'))).toBe('3');
    expect(decimalText(d('1.5e3'))).toBe('1500');
    expect(decimalText(d('15E-4'))).toBe('0.0015');
    expect(decimalText(d(1e21))).toBe('1000000000000000000000');
    expect(decimalText(d(1e-7))).toBe('0.0000001');
    expect(decimalText(d('-0'))).toBe('0');
    expect(decimalText(d('123456789012345678901234567890.123456789'))).toBe('123456789012345678901234567890.123456789');
  });

  it('refuses what is not a decimal', () => {
    for (const value of [
      '',
      ' 1',
      '1 ',
      'abc',
      '0x10',
      '1e',
      '.',
      'Infinity',
      '1e100000',
      null,
      true,
      {},
      Number.NaN,
    ]) {
      expect(parseDecimal(value)).toBeNull();
    }
  });

  it('subtracts, multiplies, compares and takes the magnitude exactly', () => {
    expect(decimalText(subtract(d('0.3'), d('0.1')))).toBe('0.2');
    expect(decimalText(subtract(d('0.1'), d('0.3')))).toBe('-0.2');
    expect(decimalText(multiply(d('1.5'), d('-0.2')))).toBe('-0.3');
    expect(decimalText(abs(d('-2.5')))).toBe('2.5');
    expect(compare(d('0.30'), d(0.3))).toBe(0);
    expect(compare(d('-1'), d('0.5'))).toBe(-1);
    expect(compare(d('10'), d('9.99'))).toBe(1);
  });

  it('divides and rounds half-even', () => {
    expect(divide(d(1), d(0), 2)).toBeNull();
    expect(decimalText(divide(d(1), d(3), 4) ?? d(0))).toBe('0.3333');
    expect(decimalText(divide(d(2), d(3), 4) ?? d(0))).toBe('0.6667');
    expect(decimalText(divide(d('0.125'), d(1), 2) ?? d(0))).toBe('0.12');
    expect(decimalText(divide(d('0.135'), d(1), 2) ?? d(0))).toBe('0.14');
    expect(decimalText(divide(d('-0.125'), d(1), 2) ?? d(0))).toBe('-0.12');
    expect(decimalText(divide(d(1), d(-4), 1) ?? d(0))).toBe('-0.2');
    expect(decimalText(divide(d(5), d('0.5'), 0) ?? d(0))).toBe('10');
    expect(decimalText(round(d('2.5'), 0))).toBe('2');
    expect(decimalText(round(d('3.5'), 0))).toBe('4');
    expect(() => divide(d(1), d(1), -1)).toThrow(RangeError);
  });

  it('fixed text keeps exactly the digits asked for', () => {
    expect(fixedText(d(50), 1)).toBe('50.0');
    expect(fixedText(d('-0.05'), 1)).toBe('0.0'); // no negative zero
    expect(fixedText(d('12.25'), 1)).toBe('12.2');
    expect(fixedText(d('0.007'), 3)).toBe('0.007');
  });
});
