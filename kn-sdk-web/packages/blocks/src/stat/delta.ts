/**
 * `kn.stat`'s delta (kn-dev spec p2/43 R24), exact in decimal: `absolute = value − compare`,
 * `ratio = absolute / |compare|`, the percent with one fractional digit rounded half-even. Pure: no
 * DOM, no React; the native renderers run the same vectors (`kn-protocol/ui/conformance/stat/`).
 */
import {
  abs,
  compare as compareDecimal,
  decimalText,
  divide,
  fixedText,
  isZero,
  parseDecimal,
  subtract,
} from '../decimal-exact.ts';

export type DeltaMode = 'percent' | 'absolute';
export type GoodDirection = 'up' | 'down' | 'none';
export type Trend = 'up' | 'down' | 'flat';
export type Tone = 'positive' | 'negative' | 'neutral';

export interface StatDelta {
  /** `value − compare`, exact decimal text (`-0.2`, `1`). */
  readonly absolute: string;
  /** `absolute / |compare|` as decimal text, at most `RATIO_DIGITS` fractional digits rounded half-even; null when `compare` is 0. */
  readonly ratio: string | null;
  /** What the tile shows: `percent` unless the mode is `absolute` or there is no ratio. */
  readonly shown: DeltaMode;
  /** The ratio × 100 with exactly one fractional digit, rounded half-even once from the exact quotient (`50.0`, `-12.3`); null with no ratio. */
  readonly percentText: string | null;
  readonly trend: Trend;
  readonly tone: Tone;
}

/** Fractional digits kept in `ratio` (a quotient like 1/3 does not terminate). */
export const RATIO_DIGITS = 12;

const HUNDRED = { coefficient: 100n, scale: 0 } as const;

/** The delta of `value` against `compare`; null when either is null, missing or not a number or decimal string. */
export function statDelta(
  value: unknown,
  compare: unknown,
  mode: DeltaMode = 'percent',
  goodDirection: GoodDirection = 'up',
): StatDelta | null {
  const current = parseDecimal(value);
  const previous = parseDecimal(compare);
  if (current === null || previous === null) return null;
  const difference = subtract(current, previous);
  const sign = compareDecimal(difference, { coefficient: 0n, scale: 0 });
  const trend: Trend = sign > 0 ? 'up' : sign < 0 ? 'down' : 'flat';
  const tone: Tone =
    trend === 'flat' || goodDirection === 'none' ? 'neutral' : trend === goodDirection ? 'positive' : 'negative';
  if (isZero(previous)) {
    return { absolute: decimalText(difference), ratio: null, shown: 'absolute', percentText: null, trend, tone };
  }
  const magnitude = abs(previous);
  const ratio = divide(difference, magnitude, RATIO_DIGITS);
  // Percent from the exact numerator (×100), so it is rounded once, not after the ratio's rounding.
  const percent = divide(
    { coefficient: difference.coefficient * HUNDRED.coefficient, scale: difference.scale },
    magnitude,
    1,
  );
  return {
    absolute: decimalText(difference),
    ratio: ratio === null ? null : decimalText(ratio),
    shown: mode,
    percentText: percent === null ? null : fixedText(percent, 1),
    trend,
    tone,
  };
}
