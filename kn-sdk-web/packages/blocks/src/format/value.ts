/**
 * One pure value formatter (kn-dev spec p2/43 R33): `kn.stat`, `kn.chart` and `kn.data-table`
 * (p4/16 G2) format numbers, durations, bytes, money and instants through it, in the host's locale
 * and zone. No DOM, no React (ops/ui-portability R16). The output is plain text, never markup.
 */
import { formatDecimal } from '../decimal.ts';

export type ValueKind = 'number' | 'integer' | 'percent' | 'duration' | 'bytes' | 'currency' | 'datetime' | 'text';
export type DurationUnit = 'ms' | 's' | 'min' | 'h';

export interface ValueFormat {
  readonly kind: ValueKind;
  /** `duration` only: the unit the value is in (default `ms`). */
  readonly unit?: DurationUnit | undefined;
  /** `currency` only: an ISO 4217 code. */
  readonly currency?: string | undefined;
  /** 0–6 fractional digits: the maximum, and the minimum for `currency`. */
  readonly digits?: number | undefined;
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
  return Math.min(6, Math.max(0, Math.trunc(digits)));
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

function formatDateTime(value: unknown, context: FormatContext): string {
  if (typeof value === 'string' && DATE_ONLY.test(value)) {
    // A DATE has no zone (p2/28): show the calendar date as written.
    const time = Date.parse(`${value}T00:00:00Z`);
    if (!Number.isFinite(time)) return MISSING;
    return dateTimeFormat(context.locale, { dateStyle: 'medium', timeZone: 'UTC' }).format(time);
  }
  const time = instantMs(value);
  if (time === null) return MISSING;
  return dateTimeFormat(context.locale, { dateStyle: 'medium', timeStyle: 'short', timeZone: context.timeZone }).format(
    time,
  );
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
  switch (kind) {
    case 'text':
      return text(value);
    case 'datetime':
      return formatDateTime(value, context);
    case 'duration': {
      const number = numericInput(value);
      if (number === null) return MISSING;
      return formatDuration(Number(number) * DURATION_MS[format?.unit ?? 'ms'], context.locale);
    }
    case 'bytes': {
      const number = numericInput(value);
      if (number === null) return MISSING;
      return formatBytes(Number(number), context.locale, digits);
    }
    case 'currency': {
      const number = numericInput(value);
      if (number === null) return MISSING;
      const options: Intl.NumberFormatOptions =
        digits === undefined ? {} : { minimumFractionDigits: digits, maximumFractionDigits: digits };
      const currency = format?.currency;
      if (currency !== undefined && /^[A-Za-z]{3}$/.test(currency)) {
        try {
          return formatDecimal(
            numberFormat(context.locale, { ...options, style: 'currency', currency: currency.toUpperCase() }),
            number,
          );
        } catch {
          // An unknown code falls back to the plain number below.
        }
      }
      return formatDecimal(numberFormat(context.locale, digits === undefined ? {} : options), number);
    }
    case 'percent': {
      const number = numericInput(value);
      if (number === null) return MISSING;
      return formatDecimal(
        numberFormat(context.locale, { style: 'percent', maximumFractionDigits: digits ?? 1 }),
        number,
      );
    }
    case 'integer': {
      const number = numericInput(value);
      if (number === null) return MISSING;
      return formatDecimal(numberFormat(context.locale, { maximumFractionDigits: 0 }), number);
    }
    case 'number': {
      const number = numericInput(value);
      if (number === null) return MISSING;
      return formatDecimal(
        numberFormat(context.locale, digits === undefined ? {} : { maximumFractionDigits: digits }),
        number,
      );
    }
    default:
      return text(value);
  }
}
