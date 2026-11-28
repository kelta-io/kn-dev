/**
 * Exact decimal arithmetic for display logic (kn-dev spec p2/43 R24): a value is `coefficient ×
 * 10^-scale` in a BigInt, so `0.3 − 0.1` is `0.2`, never `0.19999999999999998`. Values arrive as
 * JSON numbers (read through their shortest round-trip text) or decimal strings (p2/03 measures).
 */

export interface Decimal {
  readonly coefficient: bigint;
  /** Digits after the point; never negative. */
  readonly scale: number;
}

const DECIMAL_TEXT = /^([+-]?)(\d+(?:\.\d*)?|\.\d+)(?:[eE]([+-]?\d+))?$/;
/** Exponents past this are refused, so a hostile `1e999999999` cannot allocate a huge BigInt. */
const MAX_EXPONENT = 1000;

/** A JSON number or a decimal string read exactly; `null` for anything else (NaN, ±Infinity included). */
export function parseDecimal(value: unknown): Decimal | null {
  let text: string;
  if (typeof value === 'number') {
    if (!Number.isFinite(value)) return null;
    text = String(value);
  } else if (typeof value === 'string') {
    text = value;
  } else {
    return null;
  }
  const match = DECIMAL_TEXT.exec(text);
  if (match === null) return null;
  const [, sign = '', body = '', exponentText] = match;
  const exponent = exponentText === undefined ? 0 : Number(exponentText);
  if (!Number.isSafeInteger(exponent) || Math.abs(exponent) > MAX_EXPONENT) return null;
  const [whole = '', fraction = ''] = body.split('.');
  let digits = `${whole}${fraction}`;
  let scale = fraction.length - exponent;
  if (scale < 0) {
    digits += '0'.repeat(-scale);
    scale = 0;
  }
  const magnitude = BigInt(digits === '' ? '0' : digits);
  return normalize({ coefficient: sign === '-' ? -magnitude : magnitude, scale });
}

/** Trailing fractional zeros dropped, so equal values have equal parts. */
function normalize(value: Decimal): Decimal {
  let { coefficient, scale } = value;
  while (scale > 0 && coefficient % 10n === 0n) {
    coefficient /= 10n;
    scale -= 1;
  }
  return { coefficient: coefficient === 0n ? 0n : coefficient, scale: coefficient === 0n ? 0 : scale };
}

function rescale(value: Decimal, scale: number): bigint {
  return value.coefficient * 10n ** BigInt(scale - value.scale);
}

export function subtract(a: Decimal, b: Decimal): Decimal {
  const scale = Math.max(a.scale, b.scale);
  return normalize({ coefficient: rescale(a, scale) - rescale(b, scale), scale });
}

export function multiply(a: Decimal, b: Decimal): Decimal {
  return normalize({ coefficient: a.coefficient * b.coefficient, scale: a.scale + b.scale });
}

export function abs(value: Decimal): Decimal {
  return value.coefficient < 0n ? { coefficient: -value.coefficient, scale: value.scale } : value;
}

/** -1, 0 or 1. */
export function compare(a: Decimal, b: Decimal): -1 | 0 | 1 {
  const scale = Math.max(a.scale, b.scale);
  const left = rescale(a, scale);
  const right = rescale(b, scale);
  return left < right ? -1 : left > right ? 1 : 0;
}

export function isZero(value: Decimal): boolean {
  return value.coefficient === 0n;
}

/** `numerator / denominator` rounded half-even to `digits` fractional digits; null for a zero denominator. */
export function divide(numerator: Decimal, denominator: Decimal, digits: number): Decimal | null {
  if (denominator.coefficient === 0n) return null;
  if (!Number.isInteger(digits) || digits < 0) throw new RangeError('digits must be a non-negative integer');
  // n / d = (cn / 10^sn) / (cd / 10^sd); scaled by 10^digits: cn * 10^(digits + sd - sn) / cd.
  let top = numerator.coefficient;
  let bottom = denominator.coefficient;
  const shift = digits + denominator.scale - numerator.scale;
  if (shift >= 0) {
    top *= 10n ** BigInt(shift);
  } else {
    bottom *= 10n ** BigInt(-shift);
  }
  if (bottom < 0n) {
    top = -top;
    bottom = -bottom;
  }
  return normalize({ coefficient: roundHalfEven(top, bottom), scale: digits });
}

/** `value` rounded half-even to `digits` fractional digits. */
export function round(value: Decimal, digits: number): Decimal {
  if (value.scale <= digits) return value;
  return normalize({
    coefficient: roundHalfEven(value.coefficient, 10n ** BigInt(value.scale - digits)),
    scale: digits,
  });
}

/** `top / bottom` (bottom > 0) to an integer, ties to even. */
function roundHalfEven(top: bigint, bottom: bigint): bigint {
  const negative = top < 0n;
  const magnitude = negative ? -top : top;
  let quotient = magnitude / bottom;
  const twice = (magnitude % bottom) * 2n;
  if (twice > bottom || (twice === bottom && quotient % 2n === 1n)) quotient += 1n;
  return negative ? -quotient : quotient;
}

/** Plain decimal text, no exponent: `-0.2`, `1`, `12.345`. */
export function decimalText(value: Decimal): string {
  const negative = value.coefficient < 0n;
  const digits = (negative ? -value.coefficient : value.coefficient).toString();
  if (value.scale === 0) return `${negative ? '-' : ''}${digits}`;
  const padded = digits.padStart(value.scale + 1, '0');
  const point = padded.length - value.scale;
  return `${negative ? '-' : ''}${padded.slice(0, point)}.${padded.slice(point)}`;
}

/** Decimal text with exactly `digits` fractional digits (rounded half-even): `50.0`, `-12.3`. */
export function fixedText(value: Decimal, digits: number): string {
  const rounded = round(value, digits);
  const coefficient = rescale(rounded, digits);
  return decimalText({ coefficient, scale: digits });
}
