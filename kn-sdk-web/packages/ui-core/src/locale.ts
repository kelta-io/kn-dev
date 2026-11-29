/**
 * The web's `Locale` (kn-dev spec p2/46 R11, R33): the two synchronous host functions the core
 * calls mid-render, drawn with `Intl`. The core has already chosen the kind, rounded `value`
 * exactly (decimal text, which `Intl.NumberFormat` reads without a float) and decided nulls,
 * durations and byte units; this only draws the locale's glyphs. kn-protocol
 * `ui/conformance/format/specs.json` fixes what it draws, for every host.
 */

/** The core's format spec (R33). */
export interface FormatSpec {
  readonly kind: 'number' | 'integer' | 'percent' | 'currency' | 'datetime' | 'date';
  readonly value: string;
  readonly digits?: number;
  readonly style?: string;
  readonly currency?: string;
  readonly timeZone?: string;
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

/** A date's (or a datetime's) `Intl` options for a style; the default is medium. */
function dateOptions(style: string | undefined, withTime: boolean): Intl.DateTimeFormatOptions {
  switch (style) {
    case 'time':
      return { hour: 'numeric', minute: '2-digit' };
    case 'monthDay':
      return { month: 'short', day: 'numeric' };
    case 'monthYear':
      return { month: 'long', year: 'numeric' };
    case 'year':
      return { year: 'numeric' };
    case 'weekday':
      return { weekday: 'short' };
    case 'full':
      return { dateStyle: 'full' };
    default:
      return withTime ? { dateStyle: 'medium', timeStyle: 'short' } : { dateStyle: 'medium' };
  }
}

/** `Intl.NumberFormat.format` takes a decimal string exactly (ES2023); the types say number. */
const decimal = (format: Intl.NumberFormat, value: string): string => format.format(value as unknown as number);

function digitsOf(spec: FormatSpec, fallback: number): number {
  return typeof spec.digits === 'number' && Number.isInteger(spec.digits) ? spec.digits : fallback;
}

/** One spec's display text in `tag`. */
export function formatSpec(tag: string, spec: FormatSpec): string {
  switch (spec.kind) {
    case 'number': {
      const digits = digitsOf(spec, 3);
      const fixed = spec.style === 'fixed';
      return decimal(
        numberFormat(tag, { maximumFractionDigits: digits, minimumFractionDigits: fixed ? digits : 0 }),
        spec.value,
      );
    }
    case 'integer':
      return decimal(numberFormat(tag, { maximumFractionDigits: 0 }), spec.value);
    case 'percent':
      return decimal(numberFormat(tag, { style: 'percent', maximumFractionDigits: digitsOf(spec, 1) }), spec.value);
    case 'currency': {
      const digits =
        typeof spec.digits === 'number'
          ? { minimumFractionDigits: spec.digits, maximumFractionDigits: spec.digits }
          : {};
      try {
        return decimal(
          numberFormat(tag, { ...digits, style: 'currency', currency: spec.currency ?? 'XXX' }),
          spec.value,
        );
      } catch {
        // A code this ICU does not know: the number alone.
        return decimal(numberFormat(tag, digits), spec.value);
      }
    }
    case 'datetime': {
      const time = Date.parse(spec.value);
      if (Number.isNaN(time)) return '—';
      return dateFormat(tag, { ...dateOptions(spec.style, true), timeZone: spec.timeZone ?? 'UTC' }).format(time);
    }
    case 'date': {
      // A calendar date: drawn at its UTC midnight in UTC, so no zone moves it.
      const time = Date.parse(`${spec.value}T00:00:00Z`);
      if (Number.isNaN(time)) return '—';
      return dateFormat(tag, { ...dateOptions(spec.style, false), timeZone: 'UTC' }).format(time);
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
