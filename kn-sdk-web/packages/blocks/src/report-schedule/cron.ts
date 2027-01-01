// When a schedule runs (kn-dev spec p11/06 R27): the few choices of the form, kept as a cron, and any
// cron in words. Pure, as every `.ts` file of this folder.
import type { Translate } from '@kn/ui';

export interface Time {
  readonly hour: number;
  readonly minute: number;
}

export type Every = 'hour' | 'day' | 'weekday' | 'week' | 'month' | 'quarter';

/** What the form offers; `other` is a cron written elsewhere, kept as it is. */
export type When =
  | {
      readonly every: Every;
      readonly time: Time;
      /** Of a week: 0 (Sunday) to 6. */
      readonly weekdays: readonly number[];
      /** Of a month or a quarter's first month: 1 to 28, or its last day. */
      readonly day: number | 'L';
    }
  | { readonly every: 'other'; readonly cron: string };

export type Chosen = Exclude<When, { readonly every: 'other' }>;

/** A new schedule: Mondays at 8:00. */
export const START: Chosen = { every: 'week', time: { hour: 8, minute: 0 }, weekdays: [1], day: 1 };

export const LAST_DAY = 28;
/** Monday first. */
export const WEEK: readonly number[] = [1, 2, 3, 4, 5, 6, 0];

const MACROS: Readonly<Record<string, string>> = {
  '@hourly': '0 * * * *',
  '@daily': '0 0 * * *',
  '@weekly': '0 0 * * 0',
  '@monthly': '0 0 1 * *',
  '@yearly': '0 0 1 1 *',
};
const DAYS = ['sun', 'mon', 'tue', 'wed', 'thu', 'fri', 'sat'];
const MONTHS = ['jan', 'feb', 'mar', 'apr', 'may', 'jun', 'jul', 'aug', 'sep', 'oct', 'nov', 'dec'];
const QUARTERS = '1,4,7,10';

export function cronOf(when: When): string {
  if (when.every === 'other') return when.cron;
  const { time, weekdays, day } = when;
  const at = `${time.minute} ${time.hour}`;
  switch (when.every) {
    case 'hour':
      return `${time.minute} * * * *`;
    case 'day':
      return `${at} * * *`;
    case 'weekday':
      return `${at} * * 1-5`;
    case 'week':
      return `${at} * * ${[...weekdays].sort((a, b) => a - b).join(',')}`;
    case 'month':
      return `${at} ${day} * *`;
    case 'quarter':
      return `${at} ${day} ${QUARTERS} *`;
  }
}

interface Fields {
  readonly minutes: readonly number[];
  readonly hours: readonly number[] | null;
  /** `null` is every one. */
  readonly days: readonly (number | 'L')[] | null;
  readonly months: readonly number[] | null;
  readonly weekdays: readonly number[] | null;
  /** The last, or the nth, such weekday of a month. */
  readonly nth: readonly { readonly weekday: number; readonly n: number | 'L' }[];
}

/** The numbers a field names, in order; `undefined` when it is not one. */
function numbers(field: string, from: number, to: number, names: readonly string[] = []): number[] | undefined {
  const one = (text: string): number => {
    const named = names.indexOf(text.toLowerCase());
    if (named >= 0) return named + (names === MONTHS ? 1 : 0);
    return /^\d+$/.test(text) ? Number(text) : Number.NaN;
  };
  const all = new Set<number>();
  for (const part of field.split(',')) {
    const [range = '', step] = part.split('/');
    const by = step === undefined ? 1 : Number(step);
    const [first = '', last] = range.split('-');
    const low = range === '*' ? from : one(first);
    const high = range === '*' || (last === undefined && step !== undefined) ? to : one(last ?? first);
    if (!Number.isInteger(by) || by < 1 || !(low >= from && high <= to && low <= high)) return undefined;
    for (let at = low; at <= high; at += by) all.add(at);
  }
  return [...all].sort((a, b) => a - b);
}

function parse(cron: string): Fields | undefined {
  const text = cron.trim();
  const parts = (MACROS[text.toLowerCase()] ?? text).split(/\s+/);
  if (parts.length !== 5) return undefined;
  const [minute = '', hour = '', day = '', month = '', weekday = ''] = parts;
  const minutes = numbers(minute, 0, 59);
  const hours = hour === '*' ? null : numbers(hour, 0, 23);
  const months = month === '*' ? null : numbers(month, 1, 12, MONTHS);
  let days: (number | 'L')[] | null = null;
  if (day !== '*') {
    const last = day.split(',').filter((part) => part.toUpperCase() === 'L');
    const rest = day.split(',').filter((part) => part.toUpperCase() !== 'L');
    const named = rest.length === 0 ? [] : numbers(rest.join(','), 1, 31);
    if (named === undefined) return undefined;
    days = [...named, ...(last.length > 0 ? (['L'] as const) : [])];
  }
  let weekdays: number[] | null = null;
  const nth: { weekday: number; n: number | 'L' }[] = [];
  if (weekday !== '*') {
    const plain: string[] = [];
    for (const part of weekday.split(',')) {
      const special = /^(\w+?)(?:#([1-5])|(L))$/i.exec(part);
      if (special === null) {
        plain.push(part);
        continue;
      }
      const [named] = numbers(special[1] ?? '', 0, 7, DAYS) ?? [];
      if (named === undefined) return undefined;
      nth.push({ weekday: named % 7, n: special[2] === undefined ? 'L' : Number(special[2]) });
    }
    const named = plain.length === 0 ? [] : numbers(plain.join(','), 0, 7, DAYS);
    if (named === undefined) return undefined;
    weekdays = [...new Set(named.map((each) => each % 7))].sort((a, b) => a - b);
  }
  if (minutes === undefined || hours === undefined || months === undefined) return undefined;
  return { minutes, hours, days, months, weekdays, nth };
}

/** The choice of the form that `cron` is, or `other`. */
export function whenOf(cron: string): When {
  const other: When = { every: 'other', cron };
  const fields = parse(cron);
  const [minute] = fields?.minutes ?? [];
  if (fields === undefined || minute === undefined || fields.minutes.length !== 1 || fields.nth.length > 0)
    return other;
  const { hours, days, months, weekdays } = fields;
  if (hours === null) {
    return days === null && months === null && weekdays === null
      ? { ...START, every: 'hour', time: { hour: START.time.hour, minute } }
      : other;
  }
  const [hour] = hours;
  if (hour === undefined || hours.length !== 1) return other;
  const time = { hour, minute };
  if (days === null && months === null) {
    if (weekdays === null) return { ...START, every: 'day', time };
    return weekdays.join() === '1,2,3,4,5'
      ? { ...START, every: 'weekday', time }
      : { ...START, every: 'week', time, weekdays };
  }
  const [day] = days ?? [];
  if (weekdays !== null || day === undefined || days?.length !== 1 || (day !== 'L' && day > LAST_DAY)) return other;
  if (months === null) return { ...START, every: 'month', time, day };
  return months.join() === QUARTERS ? { ...START, every: 'quarter', time, day } : other;
}

/** Whether it runs more than once on a day: a condition then says so once (R7). */
export function manyADay(cron: string): boolean {
  const fields = parse(cron);
  return fields === undefined || fields.hours === null || fields.hours.length * fields.minutes.length > 1;
}

export const weekdayName = (locale: string | undefined, day: number, width: 'long' | 'short' = 'long'): string =>
  // 2023-01-01 was a Sunday.
  new Intl.DateTimeFormat(locale, { weekday: width, timeZone: 'UTC' }).format(new Date(Date.UTC(2023, 0, 1 + day)));

const monthName = (locale: string | undefined, month: number): string =>
  new Intl.DateTimeFormat(locale, { month: 'long', timeZone: 'UTC' }).format(new Date(Date.UTC(2023, month - 1, 1)));

export const timeText = (locale: string | undefined, { hour, minute }: Time): string =>
  new Intl.DateTimeFormat(locale, { hour: 'numeric', minute: '2-digit', timeZone: 'UTC' }).format(
    new Date(Date.UTC(2023, 0, 1, hour, minute)),
  );

const TIMES_SHOWN = 4;

/** A cron in words, in `locale`; one that cannot be read is shown as written. */
export function cronWords(cron: string, t: Translate, locale: string | undefined): string {
  const fields = parse(cron);
  if (fields === undefined) return t('blocks.reportSchedule.words.other', { cron });
  const { minutes, hours, days, months, weekdays, nth } = fields;
  const list = (items: readonly string[]): string =>
    new Intl.ListFormat(locale, { type: 'conjunction' }).format([...items]);
  let times: string;
  if (hours === null) {
    times =
      minutes.length === 1
        ? t('blocks.reportSchedule.words.hourly', { minute: String(minutes[0]).padStart(2, '0') })
        : t('blocks.reportSchedule.words.perHour', { count: minutes.length });
  } else if (hours.length * minutes.length <= TIMES_SHOWN) {
    const all = hours.flatMap((hour) => minutes.map((minute) => timeText(locale, { hour, minute })));
    times = t('blocks.reportSchedule.words.at', { times: list(all) });
  } else {
    times = t('blocks.reportSchedule.words.perDay', { count: hours.length * minutes.length });
  }
  const on: string[] = [];
  if (weekdays !== null && weekdays.length > 0) {
    on.push(
      weekdays.join() === '1,2,3,4,5'
        ? t('blocks.reportSchedule.words.weekdays')
        : t('blocks.reportSchedule.words.every', {
            days: list(WEEK.filter((day) => weekdays.includes(day)).map((day) => weekdayName(locale, day))),
          }),
    );
  }
  for (const { weekday, n } of nth) {
    on.push(t(`blocks.reportSchedule.words.nth.${n === 'L' ? 'last' : n}`, { day: weekdayName(locale, weekday) }));
  }
  if (days !== null) {
    const named = days.filter((day) => day !== 'L').map(String);
    const quarterly = months?.join() === QUARTERS;
    const of = quarterly ? 'quarter' : 'month';
    if (named.length > 0) {
      on.push(t(`blocks.reportSchedule.words.${of}Day`, { count: named.length, days: list(named) }));
    }
    if (days.includes('L')) on.push(t(`blocks.reportSchedule.words.${of}End`));
  }
  const day =
    on.length === 0 ? t('blocks.reportSchedule.words.everyDay') : on.join(t('blocks.reportSchedule.words.or'));
  const said = t('blocks.reportSchedule.words.line', { days: day, times });
  return months === null || (days !== null && months.join() === QUARTERS)
    ? said
    : t('blocks.reportSchedule.words.months', {
        when: said,
        months: list(months.map((month) => monthName(locale, month))),
      });
}
