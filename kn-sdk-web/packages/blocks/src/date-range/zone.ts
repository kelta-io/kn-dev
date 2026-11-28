/**
 * Local wall time in an IANA zone through `Intl.DateTimeFormat` only (no library, no Temporal):
 * the date range model (kn-dev spec p2/43 R28, R30) and the chart's time ticks (R16) share it.
 * Second precision. A local time that does not exist (a DST gap) maps to the first instant after
 * it; a repeated one to its first occurrence (R2).
 */

export interface LocalTime {
  readonly year: number;
  /** 1–12. */
  readonly month: number;
  readonly day: number;
  readonly hour: number;
  readonly minute: number;
  readonly second: number;
  /** ISO weekday, 1 = Monday … 7 = Sunday. */
  readonly weekday: number;
}

const formats = new Map<string, Intl.DateTimeFormat>();
function format(timeZone: string): Intl.DateTimeFormat {
  let found = formats.get(timeZone);
  if (found === undefined) {
    found = new Intl.DateTimeFormat('en-US', {
      timeZone,
      hourCycle: 'h23',
      era: 'short',
      year: 'numeric',
      month: 'numeric',
      day: 'numeric',
      hour: 'numeric',
      minute: 'numeric',
      second: 'numeric',
    });
    formats.set(timeZone, found);
  }
  return found;
}

/** True when `timeZone` is a zone this engine knows. */
export function isTimeZone(timeZone: string): boolean {
  try {
    format(timeZone);
    return true;
  } catch {
    return false;
  }
}

const SECOND = 1000;
const DAY = 86_400_000;

/** Epoch milliseconds of a wall time read as UTC (normalizes out-of-range fields). */
export function wallMs(year: number, month: number, day: number, hour = 0, minute = 0, second = 0): number {
  const date = new Date(0);
  date.setUTCFullYear(year, month - 1, day);
  date.setUTCHours(hour, minute, second, 0);
  return date.getTime();
}

/** The wall time of a UTC-read epoch (the inverse of `wallMs`). */
export function wallOf(ms: number): LocalTime {
  const date = new Date(ms);
  const weekday = date.getUTCDay();
  return {
    year: date.getUTCFullYear(),
    month: date.getUTCMonth() + 1,
    day: date.getUTCDate(),
    hour: date.getUTCHours(),
    minute: date.getUTCMinutes(),
    second: date.getUTCSeconds(),
    weekday: weekday === 0 ? 7 : weekday,
  };
}

/** The local wall time of `instant` (epoch ms) in `timeZone`, to the second. */
export function localTime(instant: number, timeZone: string): LocalTime {
  return wallOf(localWallMs(instant, timeZone));
}

/** The local wall time of `instant`, as epoch ms read as UTC. */
function localWallMs(instant: number, timeZone: string): number {
  const seconds = Math.floor(instant / SECOND) * SECOND;
  let year = 0;
  let month = 1;
  let day = 1;
  let hour = 0;
  let minute = 0;
  let second = 0;
  let bc = false;
  for (const part of format(timeZone).formatToParts(seconds)) {
    switch (part.type) {
      case 'year':
        year = Number(part.value);
        break;
      case 'month':
        month = Number(part.value);
        break;
      case 'day':
        day = Number(part.value);
        break;
      case 'hour':
        hour = Number(part.value);
        break;
      case 'minute':
        minute = Number(part.value);
        break;
      case 'second':
        second = Number(part.value);
        break;
      case 'era':
        bc = part.value.startsWith('B');
        break;
      default:
        break;
    }
  }
  return wallMs(bc ? 1 - year : year, month, day, hour, minute, second);
}

/** The zone's offset at `instant`, in ms (local − UTC). */
export function offsetAt(instant: number, timeZone: string): number {
  const seconds = Math.floor(instant / SECOND) * SECOND;
  return localWallMs(seconds, timeZone) - seconds;
}

/**
 * The instant of a local wall time (given as `wallMs`) in `timeZone`: its first occurrence when it
 * repeats, the first instant after it when it does not exist.
 */
export function instantOfWall(wall: number, timeZone: string): number {
  const offsets = new Set([offsetAt(wall - DAY, timeZone), offsetAt(wall, timeZone), offsetAt(wall + DAY, timeZone)]);
  let best: number | null = null;
  for (const offset of offsets) {
    const candidate = wall - offset;
    if (localWallMs(candidate, timeZone) === wall && (best === null || candidate < best)) best = candidate;
  }
  if (best !== null) return best;
  // A gap: between the instant read with the later offset and with the earlier one, the local
  // time jumps over `wall`. Find the first second whose local time is at or past it.
  const candidates = [...offsets].map((offset) => wall - offset);
  let low = Math.min(...candidates);
  let high = Math.max(...candidates);
  if (localWallMs(high, timeZone) < wall) return high;
  while (high - low > SECOND) {
    const middle = Math.floor((low + high) / 2 / SECOND) * SECOND;
    if (localWallMs(middle, timeZone) >= wall) high = middle;
    else low = middle;
  }
  return high;
}

/** The instant of local `year-month-day hour:minute:second` in `timeZone` (see `instantOfWall`). */
export function instantOf(
  timeZone: string,
  year: number,
  month: number,
  day: number,
  hour = 0,
  minute = 0,
  second = 0,
): number {
  return instantOfWall(wallMs(year, month, day, hour, minute, second), timeZone);
}

export function daysInMonth(year: number, month: number): number {
  return new Date(wallMs(year, month + 1, 0)).getUTCDate();
}

/** `YYYY-MM-DD`. */
export function dateText(year: number, month: number, day: number): string {
  const y = year < 0 ? `-${String(-year).padStart(6, '0')}` : String(year).padStart(4, '0');
  return `${y}-${String(month).padStart(2, '0')}-${String(day).padStart(2, '0')}`;
}

/** RFC 3339 UTC with second precision: `2026-03-10T12:34:56Z`. */
export function instantText(instant: number): string {
  return `${new Date(Math.floor(instant / SECOND) * SECOND).toISOString().slice(0, 19)}Z`;
}
