/**
 * Relative values in stored filters (kn-dev spec p8/18 R10, R11, R15; kn-protocol
 * `schemas/ui/relative-value.v1`): `{"$user": "id"}`, `{"$user": "orgNode"}` (kn-dev spec p9/13 R5),
 * `{"$today": "<duration>"}` and `{"$now": "<duration>"}`. The grammar mirrors core-views `relative`, the binder kn-ui-core
 * `relative`; kn-protocol `ui/conformance/relative-value/tokens.json` and `binding.json` run on
 * all three. Pure: the zone arithmetic is `date-range/zone.ts`'s, through `Intl` only.
 */
import { dateText, instantText, isTimeZone, localTime, offsetAt, wallMs, wallOf } from './date-range/zone.ts';

/** `{"$user": "id"}`: the signed-in user's id; `{"$user": "orgNode"}`: the caller's binding node. */
export interface UserToken {
  readonly $user: 'id' | 'orgNode';
}
/** `{"$today": "<duration>"}`: today in the user's zone, moved by years, months, weeks and days. */
export interface TodayToken {
  readonly $today: string;
}
/** `{"$now": "<duration>"}`: the current instant, moved. */
export interface NowToken {
  readonly $now: string;
}
export type RelativeValue = UserToken | TodayToken | NowToken;

/**
 * What a filter's field is, as far as the tokens care (R11; kn-dev spec p9/13 R5): `orgNode` a
 * LOOKUP to `org-nodes`, `orgNodeId` the field `id` of `org-nodes`, `id` the field `id` of any other
 * collection.
 */
export type FieldKind = 'date' | 'datetime' | 'user' | 'orgNode' | 'orgNodeId' | 'id' | 'other';

/** A signed duration of calendar and clock units, as ISO 8601 writes one. */
export interface Duration {
  readonly negative: boolean;
  readonly years: number;
  readonly months: number;
  readonly weeks: number;
  readonly days: number;
  readonly hours: number;
  readonly minutes: number;
  readonly seconds: number;
}

export type Token =
  | { readonly kind: 'user' }
  | { readonly kind: 'orgNode' }
  | { readonly kind: 'today'; readonly duration: Duration }
  | { readonly kind: 'now'; readonly duration: Duration };

const TAGS = ['$user', '$today', '$now'] as const;

/** At most 100 years, in seconds (a year of 365.2425 days). */
const MAX_SECONDS = 100 * 31_556_952;

function onlyMember(value: unknown): readonly [string, unknown] | null {
  if (value === null || typeof value !== 'object' || Array.isArray(value)) {
    return null;
  }
  const entries = Object.entries(value);
  return entries.length === 1 ? (entries[0] ?? null) : null;
}

/**
 * Whether `value` has a token's shape: one member, `$user` (holding `"id"`), `$today` or `$now`
 * (holding a string). In a prop such a value is a literal the prop's schema judges, never a
 * binding (spec p3/12 D4, kn-dev spec p8/18 R14).
 */
export function isToken(value: unknown): value is RelativeValue {
  const member = onlyMember(value);
  if (member === null) {
    return false;
  }
  const [tag, inner] = member;
  return tag === '$user'
    ? inner === 'id' || inner === 'orgNode'
    : (tag === '$today' || tag === '$now') && typeof inner === 'string';
}

/** Whether `value` is an object whose one member is a token's tag, whatever it holds. */
export function isTagged(value: unknown): boolean {
  const member = onlyMember(value);
  return member !== null && (TAGS as readonly string[]).includes(member[0]);
}

/** The kind of a field of type `type` whose reference target (if any) is `target`. */
export function fieldKind(type: string | undefined, target?: string | null): FieldKind {
  switch ((type ?? '').toUpperCase()) {
    case 'DATE':
      return 'date';
    case 'DATETIME':
      return 'datetime';
    case 'LOOKUP':
      return target === 'users' ? 'user' : target === 'org-nodes' ? 'orgNode' : 'other';
    default:
      return 'other';
  }
}

/** The kind of the field `id` of `collection` (kn-dev spec p9/13 R5: judged, never untyped). */
export function idKind(collection: string): FieldKind {
  return collection === 'org-nodes' ? 'orgNodeId' : 'id';
}

/** The kind of `field` of `collection`, `id` included, from its served definition field. */
export function fieldKindOf(
  collection: string,
  field: string,
  served:
    | { readonly type?: string | undefined; readonly reference?: { readonly target?: string | null } | null }
    | undefined,
): FieldKind {
  return field === 'id' ? idKind(collection) : fieldKind(served?.type, served?.reference?.target);
}

function readUnits(part: string, order: string): Map<string, number> | null {
  const found = new Map<string, number>();
  let digits = '';
  let next = 0;
  for (const c of part) {
    if (c >= '0' && c <= '9') {
      digits += c;
      continue;
    }
    const at = order.indexOf(c);
    if (at < 0 || digits === '' || digits.length > 10 || at < next) {
      return null;
    }
    found.set(c, Number(digits));
    digits = '';
    next = at + 1;
  }
  return digits === '' ? found : null;
}

/**
 * A signed ISO 8601 duration: `P`, then years, months, weeks and days, then `T` and hours,
 * minutes and seconds; whole numbers only, at least one unit, at most 100 years.
 */
export function parseDuration(text: string): Duration | null {
  const negative = text.startsWith('-');
  const rest = negative ? text.slice(1) : text;
  if (!rest.startsWith('P')) {
    return null;
  }
  const body = rest.slice(1);
  const split = body.indexOf('T');
  const date = readUnits(split < 0 ? body : body.slice(0, split), 'YMWD');
  if (date === null) {
    return null;
  }
  let time = new Map<string, number>();
  if (split >= 0) {
    const read = readUnits(body.slice(split + 1), 'HMS');
    if (read === null || read.size === 0) {
      return null;
    }
    time = read;
  }
  const duration: Duration = {
    negative,
    years: date.get('Y') ?? 0,
    months: date.get('M') ?? 0,
    weeks: date.get('W') ?? 0,
    days: date.get('D') ?? 0,
    hours: time.get('H') ?? 0,
    minutes: time.get('M') ?? 0,
    seconds: time.get('S') ?? 0,
  };
  const seconds =
    duration.years * 31_556_952 +
    duration.months * 2_629_746 +
    duration.weeks * 604_800 +
    duration.days * 86_400 +
    duration.hours * 3_600 +
    duration.minutes * 60 +
    duration.seconds;
  return date.size + time.size > 0 && seconds <= MAX_SECONDS ? duration : null;
}

function hasTime(duration: Duration): boolean {
  return duration.hours !== 0 || duration.minutes !== 0 || duration.seconds !== 0;
}

/** The token `value` holds, or null when it is not one (R10). */
export function parse(value: unknown): Token | null {
  const member = onlyMember(value);
  if (member === null || typeof member[1] !== 'string') {
    return null;
  }
  const [tag, inner] = member as readonly [string, string];
  if (tag === '$user') {
    return inner === 'id' ? { kind: 'user' } : inner === 'orgNode' ? { kind: 'orgNode' } : null;
  }
  if (tag === '$today') {
    const duration = parseDuration(inner);
    return duration === null || hasTime(duration) ? null : { kind: 'today', duration };
  }
  if (tag === '$now') {
    const duration = parseDuration(inner);
    return duration === null ? null : { kind: 'now', duration };
  }
  return null;
}

const DATE_OPERATORS = ['eq', 'neq', 'gt', 'gte', 'lt', 'lte'];

/** Why `value` may not stand on a field of `kind` with operator `op` (R10, R11), or null. */
export function problem(value: unknown, kind: FieldKind, op: string): string | null {
  const token = parse(value);
  if (token === null) {
    return 'A relative value is {"$user": "id"}, {"$user": "orgNode"}, {"$today": "<duration>"} or {"$now": "<duration>"}';
  }
  if (token.kind === 'user') {
    if (kind !== 'user') return '$user stands on a lookup to users';
    return op === 'eq' || op === 'neq' ? null : '$user takes eq or neq';
  }
  if (token.kind === 'orgNode') {
    if (kind !== 'orgNode' && kind !== 'orgNodeId')
      return '$user orgNode stands on id of org-nodes or a lookup to org-nodes';
    return op === 'eq' || op === 'neq' ? null : '$user takes eq or neq';
  }
  if (token.kind === 'today' && kind !== 'date' && kind !== 'datetime') {
    return '$today stands on a DATE or DATETIME field';
  }
  if (token.kind === 'now' && kind !== 'datetime') {
    return '$now stands on a DATETIME field';
  }
  return DATE_OPERATORS.includes(op) ? null : 'A date token takes eq, neq, gt, gte, lt or lte';
}

/** Where a list binds its relative values: the load's instant and the user's zone (R15, R16). */
export interface BindingMoment {
  /** RFC 3339: one per load, so later pages and counts bind the same values. */
  readonly now: string;
  readonly timeZone: string;
  readonly userId: string | null;
  /** The caller's binding node (the principal's `orgNode`, kn-dev spec p9/13 R5); absent: none. */
  readonly orgNodeId?: string | null | undefined;
}

/** What a token binds to: the operand the read sends, nothing (no user), or not at all. */
export type Bound = { readonly value: string } | { readonly nothing: true } | { readonly invalid: true };

const DAY_MS = 86_400_000;

/** A civil date moved by years and months (clamped to the month's last day), then weeks and days. */
function moveDate(
  year: number,
  month: number,
  day: number,
  duration: Duration,
): { year: number; month: number; day: number } {
  const sign = duration.negative ? -1 : 1;
  const months = year * 12 + (month - 1) + sign * (duration.years * 12 + duration.months);
  const movedYear = Math.floor(months / 12);
  const movedMonth = months - movedYear * 12 + 1;
  const last = new Date(wallMs(movedYear, movedMonth + 1, 0)).getUTCDate();
  const clamped = wallMs(movedYear, movedMonth, Math.min(day, last));
  const moved = wallOf(clamped + sign * (duration.weeks * 7 + duration.days) * DAY_MS);
  return { year: moved.year, month: moved.month, day: moved.day };
}

/**
 * The instant of a local wall time (as `wallMs`) in `timeZone`, the way jiff's `compatible`
 * disambiguation resolves it: a repeated time is its first occurrence, a time in a gap moves
 * forward by the gap's length.
 */
function compatibleInstant(wall: number, timeZone: string): number {
  const offsets = new Set([
    offsetAt(wall - DAY_MS, timeZone),
    offsetAt(wall, timeZone),
    offsetAt(wall + DAY_MS, timeZone),
  ]);
  const candidates = [...offsets].map((offset) => wall - offset);
  const exact = candidates.filter((candidate) => candidate + offsetAt(candidate, timeZone) === wall);
  if (exact.length > 0) {
    return Math.min(...exact);
  }
  // A gap: the offset before it is the smaller one, so its candidate is the later instant.
  return Math.max(...candidates);
}

/**
 * `value` bound for a field of `kind`, at `now` (RFC 3339), for a user in `timeZone` (an IANA
 * name; an unknown one is UTC) whose id is `userId` and whose binding node is `orgNodeId` (R15;
 * kn-dev spec p9/13 R5). Instants are RFC 3339 UTC in whole seconds.
 */
export function bind(
  value: unknown,
  kind: FieldKind,
  now: string,
  timeZone: string,
  userId: string | null | undefined,
  orgNodeId?: string | null,
): Bound {
  // R11's field rule; the operator is the read's, already checked where it was saved.
  const token = problem(value, kind, 'eq') === null ? parse(value) : null;
  if (token === null) {
    return { invalid: true };
  }
  if (token.kind === 'user') {
    return typeof userId === 'string' && userId !== '' ? { value: userId } : { nothing: true };
  }
  if (token.kind === 'orgNode') {
    return typeof orgNodeId === 'string' && orgNodeId !== '' ? { value: orgNodeId } : { nothing: true };
  }
  const at = Date.parse(now);
  if (Number.isNaN(at)) {
    return { invalid: true };
  }
  const zone = timeZone !== '' && isTimeZone(timeZone) ? timeZone : 'UTC';
  const here = localTime(at, zone);
  const duration = token.duration;
  const date = moveDate(here.year, here.month, here.day, duration);
  if (token.kind === 'today') {
    return kind === 'date'
      ? { value: dateText(date.year, date.month, date.day) }
      : { value: instantText(compatibleInstant(wallMs(date.year, date.month, date.day), zone)) };
  }
  const wall = wallMs(date.year, date.month, date.day, here.hour, here.minute, here.second);
  // Calendar units in the zone's wall time, then clock units as elapsed time (jiff's order).
  const sign = duration.negative ? -1 : 1;
  const clock = sign * (duration.hours * 3_600 + duration.minutes * 60 + duration.seconds) * 1000;
  const calendar =
    duration.years + duration.months + duration.weeks + duration.days === 0
      ? Math.floor(at / 1000) * 1000
      : compatibleInstant(wall, zone);
  return { value: instantText(calendar + clock) };
}

/** A bound value's operand, or undefined when the read must send nothing or not run. */
export function boundOperand(bound: Bound): string | undefined {
  return 'value' in bound ? bound.value : undefined;
}

/** `{"$today": "P<n>D"}` or `"-P<n>D"`: today moved by a signed number of days (the builder's form). */
export function todayPlus(days: number): TodayToken {
  const whole = Math.trunc(days);
  return { $today: whole < 0 ? `-P${-whole}D` : `P${whole}D` };
}

/** The signed number of days a `$today` token moves by, or null when it holds other units. */
export function daysOf(value: unknown): number | null {
  const token = parse(value);
  if (token?.kind !== 'today') {
    return null;
  }
  const { duration } = token;
  if (duration.years !== 0 || duration.months !== 0) {
    return null;
  }
  const days = duration.weeks * 7 + duration.days;
  return duration.negative ? -days : days;
}

/** Whether a field of `kind` takes a relative value with operator `op` (R11). */
export function takesRelative(kind: FieldKind | undefined, op: string): boolean {
  if (kind === 'user' || kind === 'orgNode' || kind === 'orgNodeId') return op === 'eq' || op === 'neq';
  return (kind === 'date' || kind === 'datetime') && DATE_OPERATORS.includes(op);
}
