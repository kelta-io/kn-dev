/**
 * The web's `Locale` (kn-dev spec p2/46 R11, R33): the two synchronous host functions the core
 * calls mid-render, drawn with `Intl`. The core has already chosen the kind, rounded `value`
 * exactly (decimal text, which `Intl.NumberFormat` reads without a float) and decided nulls,
 * durations and byte units; this only draws the locale's glyphs. kn-protocol
 * `ui/conformance/format/specs.json` fixes what it draws, for every host.
 */

/**
 * The core's format spec (R33), with kn-dev spec p8/14 R15's members: each is sent only when the
 * value format says so. A percent's `scale` is the core's (it divides points by 100 first).
 */
export interface FormatSpec {
  readonly kind: 'number' | 'integer' | 'percent' | 'currency' | 'unit' | 'datetime' | 'date';
  readonly value: string;
  readonly digits?: number;
  readonly style?: string;
  readonly currency?: string;
  readonly timeZone?: string;
  /** At least this many fraction digits (number, percent, currency, unit). */
  readonly minDigits?: number;
  /** `compact` (number, integer, currency); with no `digits`, the locale's compact rounding. */
  readonly notation?: 'standard' | 'compact';
  /** Sent only as `false`. */
  readonly grouping?: boolean;
  readonly signDisplay?: 'auto' | 'always' | 'exceptZero' | 'negative';
  readonly currencyDisplay?: 'symbol' | 'narrowSymbol' | 'code' | 'name';
  /** A negative currency in the locale's accounting form. */
  readonly accounting?: boolean;
  /** The kind `unit`'s ECMA-402 simple unit. */
  readonly unit?: string;
  readonly unitDisplay?: 'short' | 'narrow' | 'long';
  /** A datetime's `short`, `long`, `full` or `monthDay` with hours and minutes (kn-dev spec p8/45 R17). */
  readonly time?: boolean;
}

/** What the WASM's constructor takes: JSON spec text in, display text out. */
export interface CoreLocale {
  format(spec: string): string;
  plural(n: string): string;
}

const numberFormats = new Map<string, Intl.NumberFormat>();
const dateFormats = new Map<string, Intl.DateTimeFormat>();

function numberFormat(tag: string, options: Intl.NumberFormatOptions): Intl.NumberFormat {
  const key = `${tag}\u0000${JSON.stringify(options)}`;
  let format = numberFormats.get(key);
  if (format === undefined) {
    format = new Intl.NumberFormat(tag, options);
    numberFormats.set(key, format);
  }
  return format;
}

function dateFormat(tag: string, options: Intl.DateTimeFormatOptions): Intl.DateTimeFormat {
  const key = `${tag}\u0000${JSON.stringify(options)}`;
  let format = dateFormats.get(key);
  if (format === undefined) {
    format = new Intl.DateTimeFormat(tag, options);
    dateFormats.set(key, format);
  }
  return format;
}

/**
 * A date's (or, with `instant`, a datetime's) `Intl` options for a style; the default is medium,
 * which shows a datetime's time too. The other styles show it only with `time`.
 */
function dateOptions(style: string | undefined, instant: boolean, time: boolean): Intl.DateTimeFormatOptions {
  switch (style) {
    case 'short':
    case 'long':
    case 'full':
      return instant && time ? { dateStyle: style, timeStyle: 'short' } : { dateStyle: style };
    case 'time':
      return { hour: 'numeric', minute: '2-digit' };
    case 'monthDay':
      return instant && time
        ? { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' }
        : { month: 'short', day: 'numeric' };
    case 'monthYear':
      return { month: 'long', year: 'numeric' };
    case 'year':
      return { year: 'numeric' };
    case 'weekday':
      return { weekday: 'short' };
    default:
      return instant ? { dateStyle: 'medium', timeStyle: 'short' } : { dateStyle: 'medium' };
  }
}

/** `Intl.NumberFormat.format` takes a decimal string exactly (ES2023); the types say number. */
const decimal = (format: Intl.NumberFormat, value: string): string => format.format(value as unknown as number);

function digitsOf(spec: FormatSpec, fallback: number): number {
  return typeof spec.digits === 'number' && Number.isInteger(spec.digits) ? spec.digits : fallback;
}

const hasDigits = (spec: FormatSpec): boolean => typeof spec.digits === 'number' && Number.isInteger(spec.digits);
const minDigitsOf = (spec: FormatSpec): number | undefined =>
  typeof spec.minDigits === 'number' && Number.isInteger(spec.minDigits) ? spec.minDigits : undefined;
const compact = (spec: FormatSpec): boolean => spec.notation === 'compact';

/** The members every number-like kind shares: grouping and the sign. */
function shared(spec: FormatSpec): Intl.NumberFormatOptions {
  const options: Intl.NumberFormatOptions = {};
  if (spec.grouping === false) options.useGrouping = false;
  if (spec.signDisplay !== undefined) options.signDisplay = spec.signDisplay;
  return options;
}

/**
 * Fraction digits: at most `digits` (else `fallback`), at least `minDigits` (else `floor`). With
 * compact notation and no `digits`, nothing: the locale's compact rounding (`1.2M`).
 */
function fraction(spec: FormatSpec, fallback: number, floor: number): Intl.NumberFormatOptions {
  const min = minDigitsOf(spec);
  if (compact(spec) && !hasDigits(spec)) return min === undefined ? {} : { minimumFractionDigits: min };
  const max = digitsOf(spec, fallback);
  const least = min ?? floor;
  return { maximumFractionDigits: Math.max(max, least), minimumFractionDigits: Math.min(least, Math.max(max, least)) };
}

/** One spec's display text in `tag`. */
export function formatSpec(tag: string, spec: FormatSpec): string {
  const notation: Intl.NumberFormatOptions = compact(spec) ? { notation: 'compact' } : {};
  switch (spec.kind) {
    case 'number': {
      const fixed = spec.style === 'fixed';
      return decimal(
        numberFormat(tag, {
          ...notation,
          ...fraction(spec, 3, fixed ? digitsOf(spec, 3) : 0),
          ...shared(spec),
        }),
        spec.value,
      );
    }
    case 'integer':
      return decimal(
        numberFormat(tag, { ...notation, ...(compact(spec) ? {} : { maximumFractionDigits: 0 }), ...shared(spec) }),
        spec.value,
      );
    case 'percent':
      return decimal(numberFormat(tag, { style: 'percent', ...fraction(spec, 1, 0), ...shared(spec) }), spec.value);
    case 'unit': {
      try {
        return decimal(
          numberFormat(tag, {
            style: 'unit',
            unit: spec.unit ?? '',
            unitDisplay: spec.unitDisplay ?? 'short',
            ...fraction(spec, 3, 0),
            ...shared(spec),
          }),
          spec.value,
        );
      } catch {
        // A unit this ICU does not know: the number alone.
        return decimal(numberFormat(tag, { ...fraction(spec, 3, 0), ...shared(spec) }), spec.value);
      }
    }
    case 'currency': {
      const min = minDigitsOf(spec);
      const digits: Intl.NumberFormatOptions =
        typeof spec.digits === 'number'
          ? { minimumFractionDigits: Math.min(min ?? spec.digits, spec.digits), maximumFractionDigits: spec.digits }
          : min === undefined
            ? {}
            : { minimumFractionDigits: min };
      const members: Intl.NumberFormatOptions = {
        ...notation,
        ...digits,
        ...shared(spec),
        ...(spec.currencyDisplay === undefined ? {} : { currencyDisplay: spec.currencyDisplay }),
        ...(spec.accounting === true ? { currencySign: 'accounting' } : {}),
      };
      try {
        return decimal(
          numberFormat(tag, { ...members, style: 'currency', currency: spec.currency ?? 'XXX' }),
          spec.value,
        );
      } catch {
        // A code this ICU does not know: the number alone.
        return decimal(numberFormat(tag, { ...notation, ...digits, ...shared(spec) }), spec.value);
      }
    }
    case 'datetime': {
      const time = Date.parse(spec.value);
      if (Number.isNaN(time)) return '—';
      const options = dateOptions(spec.style, true, spec.time === true);
      return dateFormat(tag, { ...options, timeZone: spec.timeZone ?? 'UTC' }).format(time);
    }
    case 'date': {
      // A calendar date: drawn at its UTC midnight in UTC, so no zone moves it.
      const time = Date.parse(`${spec.value}T00:00:00Z`);
      if (Number.isNaN(time)) return '—';
      return dateFormat(tag, { ...dateOptions(spec.style, false, false), timeZone: 'UTC' }).format(time);
    }
    default:
      return String((spec as { value?: unknown }).value ?? '');
  }
}

/** The CLDR plural category of `n` (decimal text) in `tag`. */
export function pluralOf(tag: string, n: string): string {
  const number = Number(n);
  if (!Number.isFinite(number)) return 'other';
  // The decimal text's own fraction digits matter ("1.0" is "other" in English).
  const fraction = n.includes('.') ? (n.split('.')[1] ?? '').length : 0;
  return new Intl.PluralRules(tag, { minimumFractionDigits: fraction }).select(number);
}

/** The web's `Locale` for the WASM: a BCP 47 tag drawn with `Intl`. */
export function intlLocale(tag: string): CoreLocale {
  return {
    format: (spec) => {
      try {
        return formatSpec(tag, JSON.parse(spec) as FormatSpec);
      } catch {
        return '—';
      }
    },
    plural: (n) => pluralOf(tag, n),
  };
}
