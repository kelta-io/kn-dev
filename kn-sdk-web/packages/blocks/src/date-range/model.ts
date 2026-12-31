/**
 * `kn.date-range-input`'s model (kn-dev spec p2/43 R27–R30): the preset catalog and
 * `resolveRange`, a pure function of the preset, `now`, the zone and the week start. No DOM, no
 * React; kn-core's week buckets and the native renderers run the same vectors
 * (`kn-protocol/ui/conformance/date-range/`).
 *
 * - A rolling preset is an absolute duration ending now (days are 24 h).
 * - A calendar preset is a whole unit `offset` units back in the zone; with `toDate` it ends now.
 * - The previous range of a rolling preset or a custom range has the same length and ends where
 *   the current one starts. For a calendar preset it is one unit earlier by calendar arithmetic,
 *   the day of month clamped (so "this month to date" on 31 March compares with 1–28 February).
 * - Every `to` is exclusive.
 */
import catalog from './presets.json' with { type: 'json' };
import {
  dateText,
  daysInMonth,
  instantOf,
  instantOfWall,
  instantText,
  type LocalTime,
  localTime,
  wallMs,
  wallOf,
} from './zone.ts';

/** `half` is a preset's unit only, never a bucket's (kn-dev spec p11/01 R18). */
export type CalendarUnit = 'minute' | 'hour' | 'day' | 'week' | 'month' | 'quarter' | 'half' | 'year';
export const CALENDAR_UNITS: readonly CalendarUnit[] = [
  'minute',
  'hour',
  'day',
  'week',
  'month',
  'quarter',
  'half',
  'year',
];

export interface RollingPreset {
  readonly key: string;
  /** A `$message` key. */
  readonly label: string;
  /** An ISO 8601 duration of weeks, days, hours, minutes and seconds (`PT1H`, `P7D`). */
  readonly rolling: string;
}

export interface CalendarPreset {
  readonly key: string;
  readonly label: string;
  readonly calendar: CalendarUnit;
  /** 0 = the current unit, -1 = the one before, … */
  readonly offset: number;
  readonly toDate?: boolean | undefined;
}

export type Preset = RollingPreset | CalendarPreset;

export interface CustomRange {
  /** RFC 3339 instants, or `YYYY-MM-DD` local dates; `to` is exclusive. */
  readonly custom: { readonly from: string; readonly to: string };
}

export type Granularity = 'datetime' | 'date';

export interface ResolvedRange {
  readonly from: string;
  readonly to: string;
  readonly previousFrom: string;
  readonly previousTo: string;
}

/** The seeded catalog, `kn-protocol/ui/date-range-presets.json` (R29). */
export const PRESETS: readonly Preset[] = catalog.presets as readonly Preset[];

/** The default preset key (R29). */
export const DEFAULT_PRESET = '24h';

export function presetByKey(key: string): Preset | undefined {
  return PRESETS.find((preset) => preset.key === key);
}

export function isCalendarPreset(preset: Preset): preset is CalendarPreset {
  return 'calendar' in preset;
}

const DURATION = /^P(?:(\d+)W)?(?:(\d+)D)?(?:T(?:(\d+)H)?(?:(\d+)M)?(?:(\d+)S)?)?$/;

/** An ISO 8601 duration in ms, days as 24 h; years and months are refused (they have no fixed length). */
export function durationMs(text: string): number {
  const match = DURATION.exec(text);
  if (match === null || text === 'P' || text.endsWith('T')) throw new RangeError(`unsupported duration '${text}'`);
  const [, weeks, days, hours, minutes, seconds] = match.map((part) => Number(part ?? 0));
  return (
    ((((weeks ?? 0) * 7 + (days ?? 0)) * 24 + (hours ?? 0)) * 60 + (minutes ?? 0)) * 60_000 + (seconds ?? 0) * 1000
  );
}

const DATE_ONLY = /^(\d{4})-(\d{2})-(\d{2})$/;
const INSTANT = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:\d{2})$/i;

function parseInstant(text: string): number | null {
  if (!INSTANT.test(text)) return null;
  const ms = Date.parse(text);
  return Number.isFinite(ms) ? Math.floor(ms / 1000) * 1000 : null;
}

function parseDate(text: string): { year: number; month: number; day: number } | null {
  const match = DATE_ONLY.exec(text);
  if (match === null) return null;
  const year = Number(match[1]);
  const month = Number(match[2]);
  const day = Number(match[3]);
  if (month < 1 || month > 12 || day < 1 || day > daysInMonth(year, month)) return null;
  return { year, month, day };
}

/** A custom bound as an instant: an RFC 3339 instant, or a local date's first instant in the zone. */
function boundMs(text: string, timeZone: string): number | null {
  const date = parseDate(text);
  if (date !== null) return instantOf(timeZone, date.year, date.month, date.day);
  return parseInstant(text);
}

/** A hand-set range is valid when both bounds read and `from` is before `to` (R32). */
export function customRangeValid(from: string, to: string, timeZone = 'UTC'): boolean {
  const start = boundMs(from, timeZone);
  const end = boundMs(to, timeZone);
  return start !== null && end !== null && start < end;
}

/** The months of a calendar unit of months. */
const MONTHS: Partial<Record<CalendarUnit, number>> = { month: 1, quarter: 3, half: 6, year: 12 };

/** A wall time shifted by `count` calendar units, the day of month clamped. */
function shiftWall(wall: LocalTime, unit: CalendarUnit, count: number): number {
  switch (unit) {
    case 'minute':
    case 'hour':
      throw new RangeError('sub-day units shift by duration');
    case 'day':
      return wallMs(wall.year, wall.month, wall.day + count, wall.hour, wall.minute, wall.second);
    case 'week':
      return wallMs(wall.year, wall.month, wall.day + 7 * count, wall.hour, wall.minute, wall.second);
    default: {
      const months = (MONTHS[unit] ?? 1) * count;
      const index = wall.year * 12 + (wall.month - 1) + months;
      const year = Math.floor(index / 12);
      const month = index - year * 12 + 1;
      const day = Math.min(wall.day, daysInMonth(year, month));
      return wallMs(year, month, day, wall.hour, wall.minute, wall.second);
    }
  }
}

/** The local wall time of the start of `local`'s unit. */
function unitStart(local: LocalTime, unit: CalendarUnit, weekStart: number): LocalTime {
  switch (unit) {
    case 'minute':
      return wallOf(wallMs(local.year, local.month, local.day, local.hour, local.minute));
    case 'hour':
      return wallOf(wallMs(local.year, local.month, local.day, local.hour));
    case 'day':
      return wallOf(wallMs(local.year, local.month, local.day));
    case 'week':
      return wallOf(wallMs(local.year, local.month, local.day - ((local.weekday - weekStart + 7) % 7)));
    case 'month':
      return wallOf(wallMs(local.year, local.month, 1));
    case 'quarter':
      return wallOf(wallMs(local.year, Math.floor((local.month - 1) / 3) * 3 + 1, 1));
    case 'half':
      return wallOf(wallMs(local.year, Math.floor((local.month - 1) / 6) * 6 + 1, 1));
    case 'year':
      return wallOf(wallMs(local.year, 1, 1));
  }
}

const SUB_DAY_MS: Partial<Record<CalendarUnit, number>> = { minute: 60_000, hour: 3_600_000 };

/** The instant `count` units from the unit starting at `start` (a local wall time). */
function unitBoundary(start: LocalTime, unit: CalendarUnit, count: number, timeZone: string): number {
  const fixed = SUB_DAY_MS[unit];
  if (fixed !== undefined) {
    return (
      instantOfWall(wallMs(start.year, start.month, start.day, start.hour, start.minute), timeZone) + count * fixed
    );
  }
  return instantOfWall(shiftWall(start, unit, count), timeZone);
}

/** `instant` one unit earlier: by duration below a day, by local calendar arithmetic otherwise. */
function oneUnitBefore(instant: number, unit: CalendarUnit, timeZone: string): number {
  const fixed = SUB_DAY_MS[unit];
  if (fixed !== undefined) return instant - fixed;
  return instantOfWall(shiftWall(localTime(instant, timeZone), unit, -1), timeZone);
}

/** The local date of `instant`, rounded down (`from`) or, off a local midnight, up (`to`). */
function localDate(instant: number, timeZone: string, roundUp: boolean): string {
  const local = localTime(instant, timeZone);
  if (roundUp && instantOf(timeZone, local.year, local.month, local.day) !== instant) {
    const next = wallOf(wallMs(local.year, local.month, local.day + 1));
    return dateText(next.year, next.month, next.day);
  }
  return dateText(local.year, local.month, local.day);
}

interface Bounds {
  from: number;
  to: number;
  previousFrom: number;
  previousTo: number;
}

function customBounds(custom: CustomRange['custom'], timeZone: string): Bounds {
  const fromDate = parseDate(custom.from);
  const toDate = parseDate(custom.to);
  const from = boundMs(custom.from, timeZone);
  const to = boundMs(custom.to, timeZone);
  if (from === null || to === null || from >= to) throw new RangeError('a custom range needs from before to');
  if (fromDate !== null && toDate !== null) {
    // Whole local days: the previous range is as many days, so DST days do not shift it off midnight.
    const days = Math.round(
      (wallMs(toDate.year, toDate.month, toDate.day) - wallMs(fromDate.year, fromDate.month, fromDate.day)) /
        86_400_000,
    );
    return {
      from,
      to,
      previousFrom: instantOf(timeZone, fromDate.year, fromDate.month, fromDate.day - days),
      previousTo: from,
    };
  }
  return { from, to, previousFrom: from - (to - from), previousTo: from };
}

/**
 * The range a preset or a custom range stands for at `now` in `timeZone`, with its previous range
 * (R28, R30). `weekStart` is an ISO weekday 1–7 (`calendar.week-start`, R8). `now` is truncated to
 * the second. `datetime` answers RFC 3339 UTC instants, `date` local `YYYY-MM-DD` dates (`from`
 * rounded down, `to` rounded up off a local midnight).
 */
export function resolveRange(
  input: Preset | CustomRange,
  now: Date | string,
  timeZone: string,
  weekStart: number,
  granularity: Granularity = 'datetime',
): ResolvedRange {
  if (!Number.isInteger(weekStart) || weekStart < 1 || weekStart > 7) throw new RangeError('weekStart is 1–7');
  const nowMs = Math.floor((typeof now === 'string' ? Date.parse(now) : now.getTime()) / 1000) * 1000;
  if (!Number.isFinite(nowMs)) throw new RangeError('now is not an instant');
  let bounds: Bounds;
  if ('custom' in input) {
    bounds = customBounds(input.custom, timeZone);
  } else if (isCalendarPreset(input)) {
    if (!Number.isInteger(input.offset) || input.offset > 0) throw new RangeError('offset is an integer ≤ 0');
    const unit = input.calendar;
    const start = unitStart(localTime(nowMs, timeZone), unit, weekStart);
    bounds = {
      from: unitBoundary(start, unit, input.offset, timeZone),
      to: input.toDate === true ? nowMs : unitBoundary(start, unit, input.offset + 1, timeZone),
      previousFrom: unitBoundary(start, unit, input.offset - 1, timeZone),
      previousTo:
        input.toDate === true
          ? oneUnitBefore(nowMs, unit, timeZone)
          : unitBoundary(start, unit, input.offset, timeZone),
    };
  } else {
    const length = durationMs(input.rolling);
    bounds = { from: nowMs - length, to: nowMs, previousFrom: nowMs - 2 * length, previousTo: nowMs - length };
  }
  if (granularity === 'date') {
    return {
      from: localDate(bounds.from, timeZone, false),
      to: localDate(bounds.to, timeZone, true),
      previousFrom: localDate(bounds.previousFrom, timeZone, false),
      previousTo: localDate(bounds.previousTo, timeZone, true),
    };
  }
  return {
    from: instantText(bounds.from),
    to: instantText(bounds.to),
    previousFrom: instantText(bounds.previousFrom),
    previousTo: instantText(bounds.previousTo),
  };
}
