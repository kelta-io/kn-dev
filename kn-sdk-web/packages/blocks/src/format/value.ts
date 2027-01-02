/**
 * One pure value formatter (kn-dev spec p2/43 R33): `kn.stat`, `kn.chart` and `kn.data-table`
 * (p4/16 G2) format numbers, durations, bytes, money and instants through it, in the host's locale
 * and zone. No DOM, no React (ops/ui-portability R16). The output is plain text, never markup.
 */
import { formatDecimal } from '../decimal.ts';

export type ValueKind =
  | 'number'
  | 'integer'
  | 'percent'
  | 'duration'
  | 'bytes'
  | 'currency'
  | 'unit'
  | 'datetime'
  | 'date'
  | 'text';
export type DurationUnit = 'ms' | 's' | 'min' | 'h';
export type DateForm = 'short' | 'medium' | 'long' | 'full' | 'time' | 'monthDay' | 'monthYear' | 'year' | 'weekday';

/**
 * kn-protocol `schemas/ui/value-format.v1` (kn-dev spec p2/43 R33, p8/14 R14). Each optional
 * member fits only some kinds; one that does not is ignored here (kn-core and the view checks
 * refuse it on write).
 */
export interface ValueFormat {
  readonly kind: ValueKind;
  /** `duration`: the unit the value is in (default `ms`). `unit`: an ECMA-402 simple unit. */
  readonly unit?: DurationUnit | string | undefined;
  /** `currency` only: an ISO 4217 code. */
  readonly currency?: string | undefined;
  /** 0–10 fractional digits: the maximum, and the minimum for `currency`. */
  readonly digits?: number | undefined;
  /** 0–10: at least this many fractional digits (number, currency, percent, unit). */
  readonly minDigits?: number | undefined;
  /** number, integer, currency: `compact` shows `1.2M`. */
  readonly notation?: 'standard' | 'compact' | undefined;
  /** number, integer, currency, percent, unit: group the thousands (default true). */
  readonly grouping?: boolean | undefined;
  readonly signDisplay?: 'auto' | 'always' | 'exceptZero' | 'negative' | undefined;
  /** currency only. */
  readonly currencyDisplay?: 'symbol' | 'narrowSymbol' | 'code' | 'name' | undefined;
  /** currency only: a negative amount in parentheses. */
  readonly accounting?: boolean | undefined;
  /** percent only: a fraction (default) or points (12.5 is 12.5%). */
  readonly scale?: 'fraction' | 'points' | undefined;
  /** unit only (default `short`). */
  readonly unitDisplay?: 'short' | 'narrow' | 'long' | undefined;
  /** datetime, date: the date's form (default medium; `time` is a datetime's). */
  readonly dateForm?: DateForm | undefined;
  /** datetime only: a `short`, `long`, `full` or `monthDay` form with hours and minutes (kn-dev spec p8/45 R17). */
  readonly time?: boolean | undefined;
  /** datetime, date: the relative age beside the value; a display concern, not this text's. */
  readonly age?: boolean | undefined;
}

export interface FormatContext {
  readonly locale: string;
  readonly timeZone: string;
}

/** What a missing or unreadable value shows. */
export const MISSING = '—';

const DECIMAL_TEXT = /^[+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?$/;

/** A JSON number or a decimal string, kept as given so Intl formats it exactly; null otherwise. */
export function numericInput(value: unknown): number | string | null {
  if (typeof value === 'number') return Number.isFinite(value) ? value : null;
  if (typeof value === 'string' && DECIMAL_TEXT.test(value)) return value;
  return null;
}

const numberFormats = new Map<string, Intl.NumberFormat>();
function numberFormat(locale: string | undefined, options: Intl.NumberFormatOptions): Intl.NumberFormat {
  const key = `${locale ?? ''}\u0000${JSON.stringify(options)}`;
  let format = numberFormats.get(key);
  if (format === undefined) {
    format = new Intl.NumberFormat(locale, options);
    numberFormats.set(key, format);
  }
  return format;
}

const dateFormats = new Map<string, Intl.DateTimeFormat>();
/** A cached `Intl.DateTimeFormat`; shared with the chart's tick labels. */
export function dateTimeFormat(locale: string, options: Intl.DateTimeFormatOptions): Intl.DateTimeFormat {
  const key = `${locale}\u0000${JSON.stringify(options)}`;
  let format = dateFormats.get(key);
  if (format === undefined) {
    format = new Intl.DateTimeFormat(locale, options);
    dateFormats.set(key, format);
  }
  return format;
}

function clampDigits(digits: number | undefined): number | undefined {
  if (digits === undefined || !Number.isFinite(digits)) return undefined;
  return Math.min(10, Math.max(0, Math.trunc(digits)));
}

/** Milliseconds as `850 ms`, `1.25 s`, `3 min 5 s`, `2 h 4 min`. */
export function formatDuration(ms: number, locale?: string): string {
  const number = (value: number, digits: number) =>
    numberFormat(locale, { maximumFractionDigits: digits }).format(value);
  const sign = ms < 0 ? '-' : '';
  const abs = Math.abs(ms);
  if (abs < 1000) {
    return `${sign}${number(abs, abs < 10 ? 2 : 0)} ms`;
  }
  if (abs < 60_000) {
    return `${sign}${number(abs / 1000, 2)} s`;
  }
  if (abs < 3_600_000) {
    const minutes = Math.floor(abs / 60_000);
    const seconds = Math.round((abs % 60_000) / 1000);
    return `${sign}${minutes} min${seconds === 0 ? '' : ` ${seconds} s`}`;
  }
  const hours = Math.floor(abs / 3_600_000);
  const minutes = Math.round((abs % 3_600_000) / 60_000);
  return `${sign}${hours} h${minutes === 0 ? '' : ` ${minutes} min`}`;
}

const BYTE_UNITS = ['B', 'KB', 'MB', 'GB', 'TB', 'PB'] as const;

/** Bytes in decimal (1000-based) units: `512 B`, `1.5 KB`, `2.25 GB`. */
export function formatBytes(bytes: number, locale?: string, digits?: number): string {
  let value = Math.abs(bytes);
  let unit = 0;
  while (value >= 1000 && unit < BYTE_UNITS.length - 1) {
    value /= 1000;
    unit += 1;
  }
  const shown = numberFormat(locale, { maximumFractionDigits: unit === 0 ? 0 : (digits ?? 2) }).format(value);
  return `${bytes < 0 ? '-' : ''}${shown} ${BYTE_UNITS[unit]}`;
}

const DURATION_MS: Readonly<Record<DurationUnit, number>> = { ms: 1, s: 1000, min: 60_000, h: 3_600_000 };
const DATE_ONLY = /^\d{4}-\d{2}-\d{2}$/;
const INSTANT = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}(?::\d{2}(?:\.\d+)?)?(?:Z|[+-]\d{2}:\d{2})$/i;

/** An RFC 3339 instant (or epoch milliseconds) as epoch milliseconds; null otherwise. */
export function instantMs(value: unknown): number | null {
  if (typeof value === 'number') return Number.isFinite(value) ? value : null;
  if (typeof value !== 'string' || !INSTANT.test(value)) return null;
  const time = Date.parse(value);
  return Number.isFinite(time) ? time : null;
}

/**
 * A date's (or, with `instant`, a datetime's) `Intl` options for a form; the default is medium,
 * which shows a datetime's time too. The other forms show it only with `time`.
 */
function dateOptions(form: DateForm | undefined, instant: boolean, time: boolean): Intl.DateTimeFormatOptions {
  switch (form) {
    case 'short':
    case 'long':
    case 'full':
      return instant && time ? { dateStyle: form, timeStyle: 'short' } : { dateStyle: form };
    case 'time':
      return instant ? { hour: 'numeric', minute: '2-digit' } : { dateStyle: 'medium' };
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

function formatDateTime(
  value: unknown,
  context: FormatContext,
  format: ValueFormat | undefined,
  dateOnly: boolean,
): string {
  const form = format?.dateForm;
  if (typeof value === 'string' && DATE_ONLY.test(value)) {
    // A DATE has no zone (p2/28): show the calendar date as written.
    const time = Date.parse(`${value}T00:00:00Z`);
    if (!Number.isFinite(time)) return MISSING;
    return dateTimeFormat(context.locale, { ...dateOptions(form, false, false), timeZone: 'UTC' }).format(time);
  }
  const time = instantMs(value);
  if (time === null) return MISSING;
  const options = dateOptions(form, !dateOnly, format?.time === true);
  return dateTimeFormat(context.locale, { ...options, timeZone: context.timeZone }).format(time);
}

/** The members every number-like kind shares: grouping and the sign. */
function shared(format: ValueFormat | undefined): Intl.NumberFormatOptions {
  const options: Intl.NumberFormatOptions = {};
  if (format?.grouping === false) options.useGrouping = false;
  if (format?.signDisplay !== undefined) options.signDisplay = format.signDisplay;
  return options;
}

/**
 * Fraction digits: at most `digits` (else `fallback`, none for undefined), at least `minDigits`.
 * With compact notation and no `digits`, the locale's compact rounding.
 */
function fraction(
  digits: number | undefined,
  minDigits: number | undefined,
  fallback: number | undefined,
  compact: boolean,
): Intl.NumberFormatOptions {
  const max = digits ?? (compact ? undefined : fallback);
  if (max === undefined) return minDigits === undefined ? {} : { minimumFractionDigits: minDigits };
  if (minDigits === undefined) return { maximumFractionDigits: max };
  const least = Math.min(minDigits, max);
  return { minimumFractionDigits: least, maximumFractionDigits: max };
}

/** Exact decimal text divided by 100 (a percent's points), never through a float. */
function fromPoints(number: number | string): number | string {
  if (typeof number === 'number') return number / 100;
  return `${number}e-2`;
}

function text(value: unknown): string {
  if (typeof value === 'string') return value;
  if (typeof value === 'number' || typeof value === 'boolean' || typeof value === 'bigint') return String(value);
  return JSON.stringify(value) ?? MISSING;
}

/**
 * `value` as display text. `null` and `undefined` are `—`; so is a value a numeric kind cannot
 * read. Decimal strings are formatted exactly (Intl's string input), never through a float, except
 * for `duration` and `bytes`, whose unit steps are approximate by nature. With no format, a JSON
 * number or a decimal string is a `number` and anything else is `text`.
 */
export function formatValue(value: unknown, format: ValueFormat | undefined, context: FormatContext): string {
  if (value === null || value === undefined) return MISSING;
  const kind: ValueKind = format?.kind ?? (numericInput(value) === null ? 'text' : 'number');
  const digits = clampDigits(format?.digits);
  const minDigits = clampDigits(format?.minDigits);
  const compact = format?.notation === 'compact';
  const notation: Intl.NumberFormatOptions = compact ? { notation: 'compact' } : {};
  switch (kind) {
    case 'text':
      return text(value);
    case 'datetime':
      return formatDateTime(value, context, format, false);
    case 'date':
      return formatDateTime(value, context, format, true);
    case 'duration': {
      const number = numericInput(value);
      if (number === null) return MISSING;
      const unit = format?.unit !== undefined && format.unit in DURATION_MS ? (format.unit as DurationUnit) : 'ms';
      return formatDuration(Number(number) * DURATION_MS[unit], context.locale);
    }
    case 'bytes': {
      const number = numericInput(value);
      if (number === null) return MISSING;
      return formatBytes(Number(number), context.locale, digits);
    }
    case 'currency': {
      const number = numericInput(value);
      if (number === null) return MISSING;
      const options: Intl.NumberFormatOptions = {
        ...notation,
        ...(digits === undefined
          ? minDigits === undefined
            ? {}
            : { minimumFractionDigits: minDigits }
          : { minimumFractionDigits: Math.min(minDigits ?? digits, digits), maximumFractionDigits: digits }),
        ...shared(format),
      };
      const currency = format?.currency;
      if (currency !== undefined && /^[A-Za-z]{3}$/.test(currency)) {
        try {
          return formatDecimal(
            numberFormat(context.locale, {
              ...options,
              style: 'currency',
              currency: currency.toUpperCase(),
              ...(format?.currencyDisplay === undefined ? {} : { currencyDisplay: format.currencyDisplay }),
              ...(format?.accounting === true ? { currencySign: 'accounting' } : {}),
            }),
            number,
          );
        } catch {
          // An unknown code falls back to the plain number below.
        }
      }
      return formatDecimal(numberFormat(context.locale, options), number);
    }
    case 'percent': {
      const number = numericInput(value);
      if (number === null) return MISSING;
      return formatDecimal(
        numberFormat(context.locale, { style: 'percent', ...fraction(digits, minDigits, 1, false), ...shared(format) }),
        format?.scale === 'points' ? fromPoints(number) : number,
      );
    }
    case 'unit': {
      const number = numericInput(value);
      if (number === null) return MISSING;
      const options = { ...fraction(digits, minDigits, undefined, false), ...shared(format) };
      try {
        return formatDecimal(
          numberFormat(context.locale, {
            ...options,
            style: 'unit',
            unit: format?.unit ?? '',
            unitDisplay: format?.unitDisplay ?? 'short',
          }),
          number,
        );
      } catch {
        // A unit this ICU does not know: the number alone.
        return formatDecimal(numberFormat(context.locale, options), number);
      }
    }
    case 'integer': {
      const number = numericInput(value);
      if (number === null) return MISSING;
      return formatDecimal(
        numberFormat(context.locale, {
          ...notation,
          ...(compact ? {} : { maximumFractionDigits: 0 }),
          ...shared(format),
        }),
        number,
      );
    }
    case 'number': {
      const number = numericInput(value);
      if (number === null) return MISSING;
      return formatDecimal(
        numberFormat(context.locale, {
          ...notation,
          ...fraction(digits, minDigits, undefined, compact),
          ...shared(format),
        }),
        number,
      );
    }
    default:
      return text(value);
  }
}
