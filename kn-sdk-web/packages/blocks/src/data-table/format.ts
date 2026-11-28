/** How `kn.data-table` shows a cell (kn-dev spec p4/16 G2): plain text, never markup. */

export type CellFormat = 'text' | 'number' | 'duration' | 'datetime' | 'bytes' | 'status';

export const CELL_FORMATS: readonly CellFormat[] = ['text', 'number', 'duration', 'datetime', 'bytes', 'status'];

/** A path into a row, as a source binding's: object keys and list indexes. */
export type RowPath = readonly (string | number)[];

/** The value at `path` in `row`, own properties only; undefined when any step is missing. */
export function valueAt(row: unknown, path: RowPath): unknown {
  let current = row;
  for (const segment of path) {
    if (Array.isArray(current) && typeof segment === 'number') {
      current = current[segment];
    } else if (
      typeof current === 'object' &&
      current !== null &&
      !Array.isArray(current) &&
      typeof segment === 'string'
    ) {
      current = Object.hasOwn(current, segment) ? (current as Record<string, unknown>)[segment] : undefined;
    } else {
      return undefined;
    }
    if (current === undefined) {
      return undefined;
    }
  }
  return current;
}

function finite(value: unknown): number | null {
  if (typeof value === 'number' && Number.isFinite(value)) {
    return value;
  }
  if (typeof value === 'string' && value.trim() !== '' && Number.isFinite(Number(value))) {
    return Number(value);
  }
  return null;
}

/** Milliseconds as `850 ms`, `1.25 s`, `3 min 5 s`, `2 h 4 min`. */
export function formatDuration(ms: number, locale?: string): string {
  const number = (value: number, digits: number) =>
    new Intl.NumberFormat(locale, { maximumFractionDigits: digits }).format(value);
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

const UNITS = ['B', 'KB', 'MB', 'GB', 'TB'] as const;

/** Bytes in decimal units: `512 B`, `1.5 KB`, `2.25 GB`. */
export function formatBytes(bytes: number, locale?: string): string {
  let value = Math.abs(bytes);
  let unit = 0;
  while (value >= 1000 && unit < UNITS.length - 1) {
    value /= 1000;
    unit += 1;
  }
  const shown = new Intl.NumberFormat(locale, { maximumFractionDigits: unit === 0 ? 0 : 2 }).format(value);
  return `${bytes < 0 ? '-' : ''}${shown} ${UNITS[unit]}`;
}

/**
 * A cell's text. `null` and a missing value are empty; a value the format cannot read is shown as
 * text, so a skewed answer stays visible. Objects and lists are JSON.
 */
export function formatCell(value: unknown, format: CellFormat, locale?: string): string {
  if (value === null || value === undefined) {
    return '';
  }
  switch (format) {
    case 'number': {
      const number = finite(value);
      if (number !== null) {
        return new Intl.NumberFormat(locale).format(number);
      }
      break;
    }
    case 'duration': {
      const number = finite(value);
      if (number !== null) {
        return formatDuration(number, locale);
      }
      break;
    }
    case 'bytes': {
      const number = finite(value);
      if (number !== null) {
        return formatBytes(number, locale);
      }
      break;
    }
    case 'datetime': {
      const time = typeof value === 'string' || typeof value === 'number' ? new Date(value).getTime() : Number.NaN;
      if (Number.isFinite(time)) {
        return new Intl.DateTimeFormat(locale, { dateStyle: 'medium', timeStyle: 'medium' }).format(time);
      }
      break;
    }
    default:
      break;
  }
  if (typeof value === 'string' || typeof value === 'number' || typeof value === 'boolean') {
    return String(value);
  }
  return JSON.stringify(value);
}

/** A status badge's tone, from the text: generic words only, else neutral. */
export function statusTone(text: string): 'neutral' | 'success' | 'warning' | 'danger' | 'primary' {
  const word = text.trim().toLowerCase();
  if (/^(ok|ready|active|done|stored|succeeded|success|healthy|complete|completed|passed)$/.test(word)) {
    return 'success';
  }
  if (/^(error|failed|failure|denied|rejected|unhealthy|dead|expired)$/.test(word)) {
    return 'danger';
  }
  if (/^(pending|warning|degraded|queued|waiting|retrying|stale)$/.test(word)) {
    return 'warning';
  }
  if (/^(running|in[-_ ]progress|started|uploading)$/.test(word)) {
    return 'primary';
  }
  return 'neutral';
}
