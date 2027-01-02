/**
 * A field's `display` (kn-protocol `schemas/metadata/field-display.v1`, kn-dev spec p8/14 R17–R22)
 * as `FieldDisplayEditor` edits it: which format kinds a field type takes (R18), which members each
 * kind shows, the sample values the preview formats, and the editor's own checks. kn-core checks
 * every write (`formatMismatch`, `iconUnknown`, `FORMULA_INVALID`); these rules only decide what
 * the editor offers. No React, no DOM.
 */
import type { ValueFormat, ValueKind } from '../format/value.ts';
import { valueFormatProblem } from '../view-runtime/values.ts';

export const TONES = ['success', 'info', 'warning', 'danger', 'neutral'] as const;
export type DisplayTone = (typeof TONES)[number];

export interface FieldDisplayRule {
  /** A BOOLEAN formula over the record. */
  readonly when: string;
  readonly icon?: string | undefined;
  readonly tone?: DisplayTone | undefined;
}

export interface FieldDisplay {
  readonly format?: ValueFormat | undefined;
  readonly icon?: string | undefined;
  readonly valueIcon?: 'flag' | undefined;
  readonly rules?: readonly FieldDisplayRule[] | undefined;
  readonly align?: 'start' | 'end' | undefined;
}

/** At most this many rules (the schema's `maxItems`). */
export const MAX_RULES = 10;

const NUMBER_KINDS: readonly ValueKind[] = ['number', 'integer', 'percent', 'currency', 'unit', 'duration', 'bytes'];

/**
 * R18: the kinds a field type's `format` may take, in the order the editor offers them. A FORMULA
 * takes the number kinds only when it returns NUMBER. AUTO_NUMBER takes none: its values are text.
 */
export function formatKindsFor(fieldType: string, returnType?: string): readonly ValueKind[] {
  switch (fieldType) {
    case 'INTEGER':
    case 'LONG':
      return ['integer', 'number', 'unit'];
    case 'DOUBLE':
    case 'ROLLUP_SUMMARY':
      return NUMBER_KINDS;
    case 'FORMULA':
      return returnType === 'NUMBER' ? NUMBER_KINDS : [];
    case 'MONEY':
      return ['currency', 'number'];
    case 'PERCENT':
      return ['percent', 'number'];
    case 'DATE':
      return ['date'];
    case 'DATETIME':
      return ['datetime', 'date'];
    default:
      return [];
  }
}

/** R21: the types whose value may be read as a country code. */
const FLAG_TYPES: ReadonlySet<string> = new Set(['STRING', 'PICKLIST', 'MULTI_PICKLIST']);
export const takesValueIcon = (fieldType: string): boolean => FLAG_TYPES.has(fieldType);

/** A value format's optional members, as the editor names its controls. */
export type FormatMember =
  | 'currency'
  | 'unit'
  | 'digits'
  | 'minDigits'
  | 'notation'
  | 'grouping'
  | 'signDisplay'
  | 'currencyDisplay'
  | 'accounting'
  | 'scale'
  | 'unitDisplay'
  | 'dateForm'
  | 'time'
  | 'age';

/** The kinds each member fits (value-format.v1's descriptions; `valueFormatProblem` holds the same). */
const FITS: Readonly<Record<FormatMember, readonly ValueKind[]>> = {
  currency: ['currency'],
  unit: ['duration', 'unit'],
  digits: ['number', 'percent', 'currency', 'unit', 'bytes', 'duration'],
  minDigits: ['number', 'currency', 'percent', 'unit'],
  notation: ['number', 'integer', 'currency'],
  grouping: ['number', 'integer', 'currency', 'percent', 'unit'],
  signDisplay: ['number', 'integer', 'currency', 'percent', 'unit'],
  currencyDisplay: ['currency'],
  accounting: ['currency'],
  scale: ['percent'],
  unitDisplay: ['unit'],
  dateForm: ['datetime', 'date'],
  time: ['datetime'],
  age: ['datetime', 'date'],
};

const MEMBER_ORDER = Object.keys(FITS) as readonly FormatMember[];

/** The forms that show a date alone until `time` adds its hours and minutes (kn-dev spec p8/45 R17). */
const TIMED_FORMS: ReadonlySet<unknown> = new Set(['short', 'long', 'full', 'monthDay']);

const fitting = (kind: ValueKind): readonly FormatMember[] =>
  MEMBER_ORDER.filter((member) => FITS[member].includes(kind));

/** The members `format` shows, in the editor's order: `time` only with a form it changes. */
export const membersFor = (format: ValueFormat): readonly FormatMember[] =>
  fitting(format.kind).filter((member) => member !== 'time' || TIMED_FORMS.has(format.dateForm));

export const DURATION_UNITS = ['ms', 's', 'min', 'h'] as const;
export const NOTATIONS = ['standard', 'compact'] as const;
export const SIGN_DISPLAYS = ['auto', 'always', 'exceptZero', 'negative'] as const;
export const CURRENCY_DISPLAYS = ['symbol', 'narrowSymbol', 'code', 'name'] as const;
export const SCALES = ['fraction', 'points'] as const;
export const UNIT_DISPLAYS = ['short', 'narrow', 'long'] as const;
/** `time` is a datetime's form only. */
export const dateFormsFor = (kind: ValueKind): readonly string[] =>
  kind === 'datetime'
    ? ['short', 'medium', 'long', 'full', 'time', 'monthDay', 'monthYear', 'year', 'weekday']
    : ['short', 'medium', 'long', 'full', 'monthDay', 'monthYear', 'year', 'weekday'];

/** `format` under a new kind: the members that still fit it are kept. */
export function withKind(format: ValueFormat | undefined, kind: ValueKind): ValueFormat {
  const next: Record<string, unknown> = { kind };
  for (const member of fitting(kind)) {
    const value = format?.[member];
    if (value !== undefined) next[member] = value;
  }
  // A duration's unit is not a simple unit, nor the other way round.
  if (format?.kind !== kind && (kind === 'duration' || kind === 'unit')) delete next.unit;
  return next as unknown as ValueFormat;
}

/** `format` with one member set, or removed when `value` is undefined. */
export function withMember(format: ValueFormat, member: FormatMember, value: unknown): ValueFormat {
  const next: Record<string, unknown> = { ...format };
  if (value === undefined) delete next[member];
  else next[member] = value;
  if (
    member === 'digits' &&
    typeof value === 'number' &&
    typeof next.minDigits === 'number' &&
    next.minDigits > value
  ) {
    next.minDigits = value;
  }
  if (member === 'dateForm' && !TIMED_FORMS.has(value)) delete next.time;
  return next as unknown as ValueFormat;
}

/** `display` without its empty members; null when nothing is left (a field with no `display`). */
export function compact(display: FieldDisplay): FieldDisplay | null {
  const next: Record<string, unknown> = {};
  if (display.format !== undefined) next.format = display.format;
  if (display.icon !== undefined && display.icon !== '') next.icon = display.icon;
  if (display.valueIcon !== undefined) next.valueIcon = display.valueIcon;
  if (display.rules !== undefined && display.rules.length > 0) next.rules = display.rules;
  if (display.align !== undefined) next.align = display.align;
  return Object.keys(next).length === 0 ? null : (next as FieldDisplay);
}

/**
 * `display` cut to what `fieldType` takes: a format of another kind and a `valueIcon` the type does
 * not take are dropped (a type changed in a new field's dialog). Null when nothing is left.
 */
export function fitDisplay(
  display: FieldDisplay | null | undefined,
  fieldType: string,
  returnType?: string,
): FieldDisplay | null {
  if (display === null || display === undefined) return null;
  const kinds = formatKindsFor(fieldType, returnType);
  const { format, valueIcon, ...rest } = display;
  return compact({
    ...rest,
    ...(format !== undefined && kinds.includes(format.kind) ? { format } : {}),
    ...(valueIcon !== undefined && takesValueIcon(fieldType) ? { valueIcon } : {}),
  });
}

/** A stored `display` read leniently: an object, else null. */
export function displayOf(value: unknown): FieldDisplay | null {
  return value !== null && typeof value === 'object' && !Array.isArray(value) ? (value as FieldDisplay) : null;
}

export type DisplayProblem = 'format' | 'ruleWhen' | 'ruleLook';

/** A rule's problem: no `when`, or neither an icon nor a tone (the schema's `anyOf`). */
export function ruleProblem(rule: FieldDisplayRule): DisplayProblem | null {
  if (rule.when.trim() === '') return 'ruleWhen';
  if ((rule.icon === undefined || rule.icon === '') && rule.tone === undefined) return 'ruleLook';
  return null;
}

/** The first thing the editor would refuse to save, or null. kn-core checks again on write. */
export function displayProblem(display: FieldDisplay | null | undefined): DisplayProblem | null {
  if (display === null || display === undefined) return null;
  if (display.format !== undefined && valueFormatProblem(display.format as never) !== null) return 'format';
  for (const rule of display.rules ?? []) {
    const problem = ruleProblem(rule);
    if (problem !== null) return problem;
  }
  return null;
}

/**
 * Three stored values of the type the preview formats (R27): what a record of the type holds, so a
 * PERCENT's are points and a MONEY's are decimal strings (its currency is the value's). A type the samples do not cover has none.
 */
export function samplesFor(fieldType: string, returnType?: string): readonly unknown[] {
  switch (fieldType) {
    case 'INTEGER':
    case 'LONG':
      return [42, -7, 1234567];
    case 'DOUBLE':
    case 'ROLLUP_SUMMARY':
      return [1234.5678, -0.25, 1250000];
    case 'FORMULA':
      return returnType === 'NUMBER' ? [1234.5678, -0.25, 1250000] : [];
    case 'MONEY':
      return ['1234.50', '-42.00', '1250000.00'];
    case 'PERCENT':
      return [12.5, -3, 100];
    case 'DATE':
      return ['2026-03-14', '2025-12-31', '2026-07-04'];
    case 'DATETIME':
      return ['2026-03-14T09:30:00Z', '2025-12-31T23:05:00Z', '2026-07-04T12:00:00Z'];
    default:
      return [];
  }
}

/** R19: the format a type shows with none of its own (kn-ui-core's built-in per type). A MONEY's currency and
 * digits are the value's own (spec p10/03 R34), so its format names neither. */
export function builtInFormat(fieldType: string, returnType?: string): ValueFormat | undefined {
  switch (fieldType) {
    case 'MONEY':
      return { kind: 'currency' };
    case 'PERCENT':
      return { kind: 'percent', scale: 'points', digits: 2 };
    case 'INTEGER':
    case 'LONG':
    case 'DOUBLE':
    case 'ROLLUP_SUMMARY':
      return { kind: 'number' };
    case 'FORMULA':
      return returnType === 'NUMBER' ? { kind: 'number' } : undefined;
    case 'DATE':
      return { kind: 'date' };
    case 'DATETIME':
      return { kind: 'datetime' };
    default:
      return undefined;
  }
}
