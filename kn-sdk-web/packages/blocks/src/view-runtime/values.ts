/**
 * Plain-value helpers of the view runtime: the shape of a prop's schema, the check of a value
 * format, deep freezing and a copy. A value is judged against its schema by `core-views` alone.
 */

import units from '../units.json' with { type: 'json' };

/** The subset of JSON Schema the state dialect and the props dialect both use. */
export interface ValueSchema {
  readonly type?: string | readonly string[];
  readonly enum?: readonly unknown[];
  readonly const?: unknown;
  readonly maxLength?: number;
  readonly minLength?: number;
  readonly pattern?: string;
  readonly minimum?: number;
  readonly maximum?: number;
  readonly items?: ValueSchema;
  readonly maxItems?: number;
  readonly minItems?: number;
  readonly properties?: Readonly<Record<string, ValueSchema>>;
  readonly required?: readonly string[];
  readonly additionalProperties?: boolean | ValueSchema;
  readonly anyOf?: readonly ValueSchema[];
  readonly default?: unknown;
  readonly 'x-kn-bindable'?: boolean;
  /** The prop names a view state entry the block writes, of this type (kn-dev spec p6/06 C17). */
  readonly 'x-kn-state'?: string;
  /** The prop names a view source the block reads whole (kn-dev spec p4/16 G2). */
  readonly 'x-kn-source'?: boolean;
  /** The prop is an icon name of the set (kn-dev spec p8/14 R5). */
  readonly 'x-kn-icon'?: boolean;
  /** The prop is a value format whose members must fit its kind (kn-dev spec p8/14 R16). */
  readonly 'x-kn-value-format'?: boolean;
}

export function isRecord(value: unknown): value is Readonly<Record<string, unknown>> {
  return value !== null && typeof value === 'object' && !Array.isArray(value);
}

/** A duration's units, and kn-protocol `ui/units.json`'s simple units (kn-dev spec p8/14 R14). */
const DURATION_UNITS: ReadonlySet<string> = new Set(['ms', 's', 'min', 'h']);
const SIMPLE_UNITS: ReadonlySet<string> = new Set(units.units);

/** The kinds each optional member of a value format fits (kn-core `core_views::value_format`). */
const FITS: Readonly<Record<string, readonly string[]>> = {
  currency: ['currency'],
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
  unit: ['duration', 'unit'],
};

/** The date forms that say no day, or the time alone: none takes `time` (kn-dev spec p8/45 R17). */
const FORMS_WITHOUT_TIME: ReadonlySet<unknown> = new Set(['time', 'monthYear', 'year', 'weekday']);

/**
 * The first member of a value format that does not fit its kind (kn-dev spec p8/14 R16): a member
 * of another kind, `minDigits` above `digits`, a unit that is not its kind's, a date's `time` form,
 * `time` with a date form that takes none, or a `unit` format with no unit. A pointer relative to the format, or null. A format with no
 * string `kind` is the schema's to refuse.
 */
export function valueFormatProblem(format: Readonly<Record<string, unknown>>): string | null {
  const kind = format.kind;
  if (typeof kind !== 'string') {
    return null;
  }
  for (const [member, value] of Object.entries(format)) {
    const kinds = Object.hasOwn(FITS, member) ? FITS[member] : undefined;
    if (kinds === undefined) {
      continue;
    }
    if (!kinds.includes(kind)) {
      return `/${member}`;
    }
    if (member === 'unit') {
      const unit = typeof value === 'string' ? value : '';
      if (!(kind === 'duration' ? DURATION_UNITS : SIMPLE_UNITS).has(unit)) {
        return '/unit';
      }
    } else if (member === 'minDigits') {
      const most = format.digits;
      if (typeof value === 'number' && typeof most === 'number' && value > most) {
        return '/minDigits';
      }
    } else if (member === 'dateForm' && value === 'time' && kind === 'date') {
      return '/dateForm';
    } else if (member === 'time' && value === true && FORMS_WITHOUT_TIME.has(format.dateForm)) {
      return '/time';
    }
  }
  return kind === 'unit' && !Object.hasOwn(format, 'unit') ? '/unit' : null;
}

/** Freezes `value` at every level and returns it. */
export function deepFreeze<T>(value: T): T {
  if (value !== null && typeof value === 'object' && !Object.isFrozen(value)) {
    Object.freeze(value);
    for (const member of Object.values(value)) {
      deepFreeze(member);
    }
  }
  return value;
}

/** A copy through JSON: state and results never share a reference with their source. */
export function jsonCopy<T>(value: T): T {
  return value === undefined ? value : (JSON.parse(JSON.stringify(value)) as T);
}
