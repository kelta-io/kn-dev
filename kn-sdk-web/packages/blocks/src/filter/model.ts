// A filter as a person edits it (kn-dev spec p8/45 R10, R11, R13; spec p11/04 R16): a tree of conditions and
// what one edit makes of it. It knows fields and conditions only, neither a report nor a list.
import { daysOf, type FieldKind, isTagged, parse, takesRelative, todayPlus } from '../relative.ts';

export type Mode = 'all' | 'any';

export interface FilterCondition {
  readonly field: string;
  readonly op: string;
  readonly value: unknown;
}
export type FilterTree = { readonly all: readonly FilterPart[] } | { readonly any: readonly FilterPart[] };
export type FilterPart = FilterCondition | FilterTree;

/** A part of a filter by the places that lead to it; empty is the whole filter. */
export type FilterPath = readonly number[];

/** What a field holds, as far as its conditions care. */
export type FieldType =
  | 'text'
  | 'number'
  | 'money'
  | 'date'
  | 'datetime'
  | 'boolean'
  | 'picklist'
  | 'reference'
  | 'other';

/** A field a condition may name. */
export interface FilterField {
  readonly path: string;
  readonly label: string;
  readonly type: FieldType;
  /** The comparisons it is served with, in their served order (R11); none: no condition is offered on it. */
  readonly operators: readonly string[];
  /** It holds several values, so it is equal to several (`docs/query.md`). */
  readonly many?: boolean | undefined;
  readonly options?: ReadonlyArray<{ readonly value: string; readonly label: string }> | undefined;
  /** The collection a reference points to, where it is known. */
  readonly target?: string | undefined;
  /** The value that stands for whoever reads: their id, or their part of the organization. */
  readonly reader?: 'id' | 'orgNode' | undefined;
  /** Its `field-types` key, for its icon in the field search. */
  readonly dataType?: string | undefined;
}

/** `report.v1`: groups nest three deep and hold fifty conditions in all. */
export const MOST_DEEP = 3;
export const MOST_CONDITIONS = 50;

const isObject = (value: unknown): value is Readonly<Record<string, unknown>> =>
  typeof value === 'object' && value !== null && !Array.isArray(value);

// ---- the tree ----------------------------------------------------------------------------------

export const isCondition = (part: FilterPart): part is FilterCondition => 'field' in part;
export const modeOf = (filter: FilterTree): Mode => ('any' in filter ? 'any' : 'all');
export const partsOf = (filter: FilterTree | undefined): readonly FilterPart[] =>
  filter === undefined ? [] : 'any' in filter ? filter.any : filter.all;
const group = (mode: Mode, parts: readonly FilterPart[]): FilterTree =>
  mode === 'any' ? { any: parts } : { all: parts };

export function partAt(filter: FilterTree | undefined, path: FilterPath): FilterPart | undefined {
  let at: FilterPart | undefined = filter;
  for (const index of path) at = at === undefined || isCondition(at) ? undefined : partsOf(at)[index];
  return at;
}

/** How many conditions a filter holds. */
export const conditionsIn = (filter: FilterTree | undefined): number =>
  partsOf(filter).reduce((sum, part) => sum + (isCondition(part) ? 1 : conditionsIn(part)), 0);

/** `filter` with the part at `path` changed; one that is `undefined` or an empty group goes. */
export function changedAt(
  filter: FilterTree,
  path: FilterPath,
  change: (part: FilterPart) => FilterPart | undefined,
): FilterTree | undefined {
  const [index, ...rest] = path;
  if (index === undefined) return change(filter) as FilterTree | undefined;
  const parts = partsOf(filter).flatMap((part, place) => {
    if (place !== index) return [part];
    const next = rest.length === 0 ? change(part) : isCondition(part) ? part : changedAt(part, rest, change);
    return next === undefined ? [] : [next];
  });
  return parts.length === 0 ? undefined : group(modeOf(filter), parts);
}

/** Whether another condition, or a group inside `path`, still fits. */
export const roomFor = (filter: FilterTree | undefined, what: 'condition' | 'group', path: FilterPath): boolean =>
  conditionsIn(filter) < MOST_CONDITIONS && (what === 'condition' || path.length < MOST_DEEP - 1);

/** Adds a condition, or a group with one, at the end of the group at `path`. */
export const withPart = (filter: FilterTree | undefined, path: FilterPath, part: FilterPart): FilterTree | undefined =>
  filter === undefined
    ? group('all', [part])
    : changedAt(filter, path, (at) => (isCondition(at) ? at : group(modeOf(at), [...partsOf(at), part])));

/** Whether a condition is still being written: an empty choice is not sent as a condition of nothing. */
export const isUnfinished = ({ field, op, value }: FilterCondition): boolean =>
  field === '' ||
  op === '' ||
  (typeof value === 'string' && value.trim() === '') ||
  (Array.isArray(value) && value.length === 0) ||
  (isObject(value) && Object.values(value).every((one) => one === ''));

/** A filter without what is still being written. */
export function finished(filter: FilterTree): FilterTree | undefined {
  const parts = partsOf(filter).flatMap((part): readonly FilterPart[] => {
    if (isCondition(part)) return isUnfinished(part) ? [] : [part];
    const inner = finished(part);
    return inner === undefined ? [] : [inner];
  });
  return parts.length === 0 ? undefined : group(modeOf(filter), parts);
}

// ---- conditions --------------------------------------------------------------------------------

/** What a condition's value is written with. */
export type Control = 'range' | 'moment' | 'number' | 'text' | 'boolean' | 'option' | 'reference' | 'flag';

type Typed = Pick<FilterField, 'type' | 'many'>;

const LISTS = ['in', 'containsAny', 'containsAll'];
/** Compared with a piece of a text, whatever the field. */
const PIECES = ['contains', 'starts', 'ends', 'icontains', 'istarts', 'iends', 'ieq'];
const CHOICES = ['eq', 'neq', ...LISTS];

/** Whether `op` takes a list. */
export const takesList = (field: Typed, op: string): boolean =>
  LISTS.includes(op) || (field.many === true && (op === 'eq' || op === 'neq'));

/** What the value of `op` on `field` is written with. */
export function controlFor(field: Typed, op: string): Control {
  if (op === 'isnull') return 'flag';
  if (op === 'within') return 'range';
  if (PIECES.includes(op)) {
    // One of several values is a choice, a piece of one value a text.
    return op === 'contains' && field.type === 'picklist' && field.many === true ? 'option' : 'text';
  }
  switch (field.type) {
    case 'number':
    case 'money':
      return 'number';
    case 'date':
    case 'datetime':
      return 'moment';
    case 'boolean':
      return 'boolean';
    case 'picklist':
      return CHOICES.includes(op) ? 'option' : 'text';
    case 'reference':
      return 'reference';
    default:
      return 'text';
  }
}

/** The path a condition names: an amount is compared by its number, and is empty as a whole. */
export const conditionPath = (field: Pick<FilterField, 'path' | 'type'>, op: string): string =>
  field.type === 'money' && op !== 'isnull' ? `${field.path}.amount` : field.path;

/** The field a condition is about. */
export function fieldOf<F extends Pick<FilterField, 'path' | 'type'>>(
  fields: readonly F[],
  path: string,
): F | undefined {
  return (
    fields.find((field) => field.path === path) ??
    (path.endsWith('.amount')
      ? fields.find((field) => field.type === 'money' && field.path === path.slice(0, -'.amount'.length))
      : undefined)
  );
}

/** What a fresh condition begins with. */
export interface Beginning {
  operator(field: FilterField): string;
  /** An empty text or list is a condition nobody finished: it filters nothing yet. */
  value(field: FilterField, op: string): unknown;
}

const emptyValue = (field: FilterField, op: string): unknown => (takesList(field, op) ? [] : '');

/** The usual question of a field, already answered where one answer is the sensible start. */
export const USUAL: Beginning = {
  operator(field) {
    const usual =
      field.type === 'date' || field.type === 'datetime'
        ? 'within'
        : field.type === 'picklist' || field.type === 'reference'
          ? 'in'
          : field.type === 'text'
            ? 'icontains'
            : 'eq';
    return field.operators.includes(usual) ? usual : (field.operators[0] ?? 'eq');
  },
  value(field, op) {
    if (takesList(field, op)) return [];
    switch (controlFor(field, op)) {
      case 'flag':
      case 'boolean':
        return true;
      case 'range':
        return { preset: 'this-year' };
      case 'moment':
        return todayPlus(0);
      default:
        return '';
    }
  },
};

/** Nothing until the person says it: a list is read again with every finished condition. */
export const PLAIN: Beginning = {
  operator: (field) => (field.operators.includes('eq') ? 'eq' : (field.operators[0] ?? '')),
  value: (field, op) => (controlFor(field, op) === 'range' ? { preset: 'this-year' } : emptyValue(field, op)),
};

export function conditionOn(field: FilterField, begins: Beginning = USUAL): FilterCondition {
  const op = begins.operator(field);
  return { field: conditionPath(field, op), op, value: begins.value(field, op) };
}

/** What the tokens of `relative-value.v1` see in a field. */
const kindOf = (field: FilterField): FieldKind =>
  field.type === 'date' || field.type === 'datetime'
    ? field.type
    : field.reader === 'id'
      ? 'user'
      : field.reader === 'orgNode'
        ? 'orgNode'
        : 'other';

/** A condition under another operator: the value stays when it is written the same way. */
export function withOperator(
  condition: FilterCondition,
  field: FilterField,
  op: string,
  begins: Beginning = USUAL,
): FilterCondition {
  const { value } = condition;
  const many = takesList(field, op);
  const written = (): unknown => {
    if (isTagged(value)) return takesRelative(kindOf(field), op) ? value : begins.value(field, op);
    if (controlFor(field, condition.op) !== controlFor(field, op)) return begins.value(field, op);
    if (takesList(field, condition.op) === many) return value;
    // A parameter or a binding holds one value or several: which, it was told.
    if (typeof value === 'object' && !Array.isArray(value)) return begins.value(field, op);
    if (many) return value === '' ? [] : [value];
    return Array.isArray(value) ? (value[0] ?? '') : value;
  };
  return { field: conditionPath(field, op), op, value: written() };
}

/** `date` (`YYYY-MM-DD`) moved by whole days: a range ends before its `to`, and a person names its last day. */
export function movedDay(date: string, days: number): string {
  const at = new Date(`${date.slice(0, 10)}T00:00:00Z`);
  if (Number.isNaN(at.getTime())) return date;
  at.setUTCDate(at.getUTCDate() + days);
  return at.toISOString().slice(0, 10);
}

// ---- how a value stands ------------------------------------------------------------------------

/**
 * How a condition's value is given: written out, counted from today, whoever reads, a stored binding, or
 * `kept`: what this editor does not write, shown as it is until the person changes it (R13).
 */
export type Stand = 'literal' | 'today' | 'me' | 'binding' | 'kept';

const isScalar = (value: unknown): boolean => ['string', 'number', 'boolean'].includes(typeof value);

/** Whether the value is one its control can show whole. */
function fits(field: FilterField, op: string, value: unknown): boolean {
  if (takesList(field, op)) return value === '' || (Array.isArray(value) && value.every(isScalar));
  if (value === '') return true;
  switch (controlFor(field, op)) {
    case 'flag':
    case 'boolean':
      return String(value) === 'true' || String(value) === 'false';
    case 'number':
      return isScalar(value) && typeof value !== 'boolean' && Number.isFinite(Number(value));
    case 'moment':
      return typeof value === 'string' && /^\d{4}-\d{2}-\d{2}$/.test(value);
    case 'range':
      return (
        isObject(value) &&
        (typeof value.preset === 'string' || (typeof value.from === 'string' && typeof value.to === 'string'))
      );
    default:
      return isScalar(value);
  }
}

export function standOf(field: FilterField, { op, value }: FilterCondition, bindings: boolean): Stand {
  if (isTagged(value)) {
    const token = takesRelative(kindOf(field), op) ? parse(value) : null;
    if (token?.kind === 'today' && daysOf(value) !== null) return 'today';
    return token?.kind === (field.reader === 'orgNode' ? 'orgNode' : 'user') ? 'me' : 'kept';
  }
  if (fits(field, op, value)) return 'literal';
  return bindings && isObject(value) && !('param' in value) ? 'binding' : 'kept';
}

/** The ways a value may be given there, the present one among them. */
export function standsFor(field: FilterField, condition: FilterCondition, bindings: boolean): readonly Stand[] {
  const { op } = condition;
  const kind = kindOf(field);
  const dated = kind === 'date' || kind === 'datetime';
  // "Is one of" has no place for the reader; "is" has.
  const reader =
    field.reader !== undefined && (takesRelative(kind, op) || (op === 'in' && field.operators.includes('eq')));
  const stands: readonly (readonly [Stand, boolean])[] = [
    ['literal', true],
    ['today', dated && takesRelative(kind, op)],
    ['me', reader],
    ['binding', bindings],
    ['kept', standOf(field, condition, bindings) === 'kept'],
  ];
  return stands.flatMap(([stand, offered]) => (offered ? [stand] : []));
}

/** The condition with its value given another way. */
export function standing(
  field: FilterField,
  condition: FilterCondition,
  stand: Stand,
): { readonly value: unknown; readonly op?: string } {
  switch (stand) {
    case 'today':
      return { value: todayPlus(0) };
    case 'me':
      return { value: { $user: field.reader ?? 'id' }, ...(condition.op === 'in' ? { op: 'eq' } : {}) };
    case 'binding':
      return { value: { $state: '' } };
    case 'kept':
      return { value: condition.value };
    default:
      return { value: PLAIN.value(field, condition.op) };
  }
}

/** A stored value as text, where no control shows it. */
export const storedText = (value: unknown): string =>
  Array.isArray(value) && value.every(isScalar)
    ? value.join(', ')
    : isScalar(value)
      ? String(value)
      : value === null || value === undefined
        ? ''
        : JSON.stringify(value);

/** A list typed with commas; of numbers where the field holds them. */
export const listOf = (field: Pick<FilterField, 'type'>, text: string): readonly (string | number)[] =>
  text
    .split(',')
    .map((one) => one.trim())
    .filter((one) => one !== '')
    .map((one) =>
      (field.type === 'number' || field.type === 'money') && Number.isFinite(Number(one)) ? Number(one) : one,
    );

// ---- edits -------------------------------------------------------------------------------------

/** What a person does to a filter. */
export type FilterEdit =
  /** A condition on `field`; without one, a row whose field is chosen next. */
  | { readonly kind: 'add'; readonly path: FilterPath; readonly field?: FilterField | undefined }
  | { readonly kind: 'group'; readonly path: FilterPath; readonly field: FilterField }
  | { readonly kind: 'mode'; readonly path: FilterPath; readonly mode: Mode }
  | { readonly kind: 'remove'; readonly path: FilterPath }
  | { readonly kind: 'field'; readonly path: FilterPath; readonly field: FilterField }
  | { readonly kind: 'operator'; readonly path: FilterPath; readonly field: FilterField; readonly op: string }
  | { readonly kind: 'value'; readonly path: FilterPath; readonly value: unknown; readonly op?: string | undefined }
  /** The reader is asked for the value, or no more: for an owner that has someone to ask. */
  | { readonly kind: 'ask'; readonly path: FilterPath; readonly field: FilterField; readonly on: boolean };

const NEW_ROW: FilterCondition = { field: '', op: '', value: '' };

/** The filter after an edit; `ask` is its owner's. */
export function edited(
  filter: FilterTree | undefined,
  edit: FilterEdit,
  begins: Beginning = USUAL,
): FilterTree | undefined {
  const condition = (change: (condition: FilterCondition) => FilterCondition): FilterTree | undefined =>
    filter === undefined
      ? undefined
      : changedAt(filter, edit.path, (part) => (isCondition(part) ? change(part) : part));
  switch (edit.kind) {
    case 'add':
      return withPart(filter, edit.path, edit.field === undefined ? NEW_ROW : conditionOn(edit.field, begins));
    case 'group':
      return withPart(filter, edit.path, { all: [conditionOn(edit.field, begins)] });
    case 'mode':
      return filter === undefined
        ? undefined
        : changedAt(filter, edit.path, (part) => (isCondition(part) ? part : group(edit.mode, partsOf(part))));
    case 'remove':
      return filter === undefined ? undefined : changedAt(filter, edit.path, () => undefined);
    case 'field':
      return condition(() => conditionOn(edit.field, begins));
    case 'operator':
      return condition((now) => withOperator(now, edit.field, edit.op, begins));
    case 'value':
      return condition((now) => ({ ...now, value: edit.value, op: edit.op ?? now.op }));
    default:
      return filter;
  }
}
