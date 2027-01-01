// A data set's filter as a person edits it (kn-dev spec p11/04 R16): one group, "All of these" or "Any
// of these", with groups inside it, and the values a reader is asked for.
import { freeKey } from './keys.ts';
import { datasetAt, MOST, patched, withDataset } from './model.ts';
import {
  type CardField,
  type Condition,
  type Dataset,
  type Filter,
  type FilterPart,
  isBlend,
  isGroups,
  type Parameter,
  type Report,
} from './types.ts';

export type Mode = 'all' | 'any';
/** A part of a filter by the places that lead to it; empty is the whole filter. */
export type FilterPath = readonly number[];

/** `report.v1`: groups nest three deep and hold fifty conditions in all. */
export const MOST_DEEP = 3;
export const MOST_CONDITIONS = 50;

export const isCondition = (part: FilterPart): part is Condition => 'field' in part;
export const modeOf = (filter: Filter): Mode => ('any' in filter ? 'any' : 'all');
export const partsOf = (filter: Filter | undefined): readonly FilterPart[] =>
  filter === undefined ? [] : 'any' in filter ? filter.any : filter.all;
const group = (mode: Mode, parts: readonly FilterPart[]): Filter =>
  (mode === 'any' ? { any: [...parts] } : { all: [...parts] }) as Filter;

export const filterOf = (dataset: Dataset | undefined): Filter | undefined =>
  dataset === undefined || isBlend(dataset) ? undefined : dataset.filter;

export function partAt(filter: Filter | undefined, path: FilterPath): FilterPart | undefined {
  let at: FilterPart | undefined = filter;
  for (const index of path) at = at === undefined || isCondition(at) ? undefined : partsOf(at)[index];
  return at;
}

/** How many conditions a filter holds. */
export const conditionsIn = (filter: Filter | undefined): number =>
  partsOf(filter).reduce((sum, part) => sum + (isCondition(part) ? 1 : conditionsIn(part)), 0);

/** `filter` with the part at `path` changed; one that is `undefined` or an empty group goes. */
function changedAt(
  filter: Filter,
  path: FilterPath,
  change: (part: FilterPart) => FilterPart | undefined,
): Filter | undefined {
  const [index, ...rest] = path;
  if (index === undefined) return change(filter) as Filter | undefined;
  const parts = partsOf(filter).flatMap((part, place) => {
    if (place !== index) return [part];
    const next = rest.length === 0 ? change(part) : isCondition(part) ? part : changedAt(part, rest, change);
    return next === undefined ? [] : [next];
  });
  return parts.length === 0 ? undefined : group(modeOf(filter), parts);
}

export const setFilter = (report: Report, key: string, filter: Filter | undefined): Report =>
  withDataset(report, key, (one) => patched(one, { filter }));

export function changePart(
  report: Report,
  key: string,
  path: FilterPath,
  change: (part: FilterPart) => FilterPart | undefined,
): Report {
  const filter = filterOf(datasetAt(report, key));
  return filter === undefined ? report : setFilter(report, key, changedAt(filter, path, change));
}

/** Whether another condition, or a group inside `path`, still fits. */
export const roomFor = (filter: Filter | undefined, what: 'condition' | 'group', path: FilterPath): boolean =>
  conditionsIn(filter) < MOST_CONDITIONS && (what === 'condition' || path.length < MOST_DEEP - 1);

/** Adds a condition, or a group with one, at the end of the group at `path`. */
export function addPart(report: Report, key: string, path: FilterPath, part: FilterPart): Report {
  const filter = filterOf(datasetAt(report, key));
  if (filter === undefined) return setFilter(report, key, group('all', [part]));
  return changePart(report, key, path, (at) => (isCondition(at) ? at : group(modeOf(at), [...partsOf(at), part])));
}

export const setMode = (report: Report, key: string, path: FilterPath, mode: Mode): Report =>
  changePart(report, key, path, (at) => (isCondition(at) ? at : group(mode, partsOf(at))));

export const removePart = (report: Report, key: string, path: FilterPath): Report =>
  withoutUnasked(changePart(report, key, path, () => undefined));

export const changeCondition = (
  report: Report,
  key: string,
  path: FilterPath,
  change: Readonly<Record<string, unknown>>,
): Report =>
  withoutUnasked(changePart(report, key, path, (at) => (isCondition(at) ? (patched(at, change) as Condition) : at)));

// ---- conditions --------------------------------------------------------------------------------

export type Op = Condition['op'];
export type FieldType = CardField['type'];

/** What a condition's value is written with. */
export type Control = 'range' | 'moment' | 'number' | 'text' | 'boolean' | 'option' | 'reference' | 'flag';

const TEXT: readonly Op[] = ['icontains', 'ieq', 'neq', 'istarts', 'iends', 'isnull'];
const ORDERED: readonly Op[] = ['eq', 'neq', 'gt', 'gte', 'lt', 'lte', 'isnull'];
const TIMED: readonly Op[] = ['within', 'gte', 'lt', 'isnull'];
const CHOSEN: readonly Op[] = ['in', 'neq', 'isnull'];

/** The comparisons a field of `type` is offered, the usual one first (R16). */
export function operatorsFor(type: FieldType): readonly Op[] {
  switch (type) {
    case 'number':
    case 'money':
      return ORDERED;
    case 'date':
    case 'datetime':
      return TIMED;
    case 'boolean':
      return ['eq', 'isnull'];
    case 'picklist':
    case 'reference':
      return CHOSEN;
    default:
      return TEXT;
  }
}

/** What the value of `op` on a field of `type` is written with. */
export function controlFor(type: FieldType, op: Op): Control {
  if (op === 'isnull') return 'flag';
  if (op === 'within') return 'range';
  switch (type) {
    case 'number':
    case 'money':
      return 'number';
    case 'date':
    case 'datetime':
      return 'moment';
    case 'boolean':
      return 'boolean';
    case 'picklist':
      return 'option';
    case 'reference':
      return 'reference';
    default:
      return 'text';
  }
}

/** The path a condition names: an amount is compared by its number, and is empty as a whole. */
export const conditionPath = (field: CardField, op: Op): string =>
  field.type === 'money' && op !== 'isnull' ? `${field.path}.amount` : field.path;

/** The field of the card a condition is about. */
export function fieldOf(fields: readonly CardField[], path: string): CardField | undefined {
  return (
    fields.find((field) => field.path === path) ??
    (path.endsWith('.amount')
      ? fields.find((field) => field.type === 'money' && field.path === path.slice(0, -'.amount'.length))
      : undefined)
  );
}

/** The value a fresh condition starts with: nothing chosen yet, but for what has one sensible start. */
export function startValue(type: FieldType, op: Op): Condition['value'] {
  switch (controlFor(type, op)) {
    case 'flag':
      return true;
    case 'range':
      return { preset: 'this-year' };
    case 'boolean':
      return true;
    case 'moment':
      return daysFromToday(0);
    case 'number':
      return 0;
    default:
      return op === 'in' ? [] : '';
  }
}

export function conditionOn(field: CardField): Condition {
  const op = operatorsFor(field.type)[0] ?? 'eq';
  return { field: conditionPath(field, op), op, value: startValue(field.type, op) } as Condition;
}

/** A condition under another operator: the value stays when it is written the same way. */
export function withOperator(condition: Condition, field: CardField, op: Op): Condition {
  const same =
    controlFor(field.type, condition.op) === controlFor(field.type, op) &&
    Array.isArray(condition.value) === (op === 'in');
  const first = Array.isArray(condition.value) ? condition.value[0] : condition.value;
  const value = same
    ? condition.value
    : controlFor(field.type, condition.op) === controlFor(field.type, op) && !isAsked(condition)
      ? op === 'in'
        ? first === '' || first === undefined
          ? []
          : [first]
        : (first ?? '')
      : startValue(field.type, op);
  return { field: conditionPath(field, op), op, value } as Condition;
}

/** A day counted from the one the report runs on (`relative-value.v1`). */
export const daysFromToday = (days: number): Condition['value'] =>
  ({ $today: `${days < 0 ? '-' : ''}P${Math.abs(days)}D` }) as unknown as Condition['value'];

/** How many days from today a value is; undefined for one that is not counted in days from today. */
export function daysOf(value: unknown): number | undefined {
  const { $today } = (typeof value === 'object' && value !== null ? value : {}) as { $today?: unknown };
  const found = typeof $today === 'string' ? /^(-?)P(\d+)D$/.exec($today) : null;
  return found === null ? undefined : Number(`${found[1]}${found[2]}`);
}

/** `date` (`YYYY-MM-DD`) moved by whole days: a range ends before its `to`, and a person names its last day. */
export function movedDay(date: string, days: number): string {
  const at = new Date(`${date.slice(0, 10)}T00:00:00Z`);
  if (Number.isNaN(at.getTime())) return date;
  at.setUTCDate(at.getUTCDate() + days);
  return at.toISOString().slice(0, 10);
}

/** The reader themselves, or their place in the organization, where a reference may name one (R16). */
export const readerToken = (target: string | undefined): 'id' | 'orgNode' | undefined =>
  target === 'users' ? 'id' : target === 'org-nodes' ? 'orgNode' : undefined;

/** Whether a condition is still being written: an empty choice is not sent as a condition of nothing. */
export const isUnfinished = (condition: Condition): boolean =>
  condition.value === '' || (Array.isArray(condition.value) && condition.value.length === 0);

/** A filter without what is still being written; the definition a check is asked about. */
function finished(filter: Filter): Filter | undefined {
  const parts = partsOf(filter).flatMap((part): readonly FilterPart[] => {
    if (isCondition(part)) return isUnfinished(part) ? [] : [part];
    const inner = finished(part);
    return inner === undefined ? [] : [inner];
  });
  return parts.length === 0 ? undefined : group(modeOf(filter), parts);
}

const settledFilter = <T extends object>(one: T): T => {
  const { filter } = one as { filter?: Filter };
  return filter === undefined ? one : patched(one, { filter: finished(filter) });
};

/** The definition the server is asked about: a condition nobody finished yet filters nothing. */
export function sendable(report: Report): Report {
  return {
    ...report,
    datasets: report.datasets.map((dataset) => {
      if (isBlend(dataset)) return dataset;
      const next = settledFilter(dataset);
      return isGroups(next) ? { ...next, values: next.values.map(settledFilter) as typeof next.values } : next;
    }),
  };
}

/**
 * A value's own filter (R13) as the filter of a data set of its own, so one set of edits serves both;
 * `filterOf` reads it back.
 */
export const OWN = 'own';
export const ownFilter = (report: Report, collection: string, filter: Filter | undefined): Report =>
  ({
    schemaVersion: 1,
    ...(report.parameters === undefined ? {} : { parameters: report.parameters }),
    datasets: [{ key: OWN, collection, values: [], ...(filter === undefined ? {} : { filter }) }],
  }) as unknown as Report;

// ---- asking the reader (R16) -------------------------------------------------------------------

export const isAsked = (
  condition: Condition,
): condition is Condition & { readonly value: { readonly param: string } } =>
  typeof condition.value === 'object' && condition.value !== null && 'param' in condition.value;

export const parameterOf = (report: Report, condition: Condition): Parameter | undefined =>
  isAsked(condition) ? report.parameters?.find(({ key }) => key === condition.value.param) : undefined;

const PARAMETER: Readonly<Record<Control, Parameter['type']>> = {
  range: 'dateRange',
  moment: 'date',
  number: 'number',
  text: 'text',
  boolean: 'boolean',
  option: 'choice',
  reference: 'reference',
  flag: 'boolean',
};

/** Whether the reader can be asked for the value: a day worked out from today is no default to show. */
export function mayAsk(report: Report, condition: Condition, field: CardField): boolean {
  return (
    (report.parameters?.length ?? 0) < MOST.parameters &&
    !isRelative(condition.value) &&
    controlFor(field.type, condition.op) !== 'flag'
  );
}

/** A value worked out when the report runs: "today", "me". */
export const isRelative = (value: unknown): boolean =>
  typeof value === 'object' && value !== null && Object.keys(value).some((name) => name.startsWith('$'));

/** Makes the value one the reader chooses, with the present one to begin with. */
export function askReader(report: Report, key: string, path: FilterPath, field: CardField, collection: string): Report {
  const condition = partAt(filterOf(datasetAt(report, key)), path);
  if (condition === undefined || !isCondition(condition) || isAsked(condition) || !mayAsk(report, condition, field)) {
    return report;
  }
  const type = PARAMETER[controlFor(field.type, condition.op)];
  const parameters = report.parameters ?? [];
  const name = freeKey(
    parameters.map((one) => one.key),
    field.path.slice(field.path.lastIndexOf('.') + 1),
  );
  const parameter = {
    key: name,
    type,
    label: field.label,
    ...(Array.isArray(condition.value) ? { multiple: true } : {}),
    ...(type === 'choice' ? { field: { collection, field: field.path } } : {}),
    ...(type === 'reference' ? { collection: field.target } : {}),
    ...(isUnfinished(condition) ? {} : { default: condition.value }),
  } as Parameter;
  return changeCondition({ ...report, parameters: [...parameters, parameter] }, key, path, { value: { param: name } });
}

/** The reader is asked no more: the value the report began with stands. */
export function stopAsking(report: Report, key: string, path: FilterPath, field: CardField): Report {
  const condition = partAt(filterOf(datasetAt(report, key)), path);
  if (condition === undefined || !isCondition(condition) || !isAsked(condition)) return report;
  const begins = parameterOf(report, condition)?.default;
  return changeCondition(report, key, path, { value: begins ?? startValue(field.type, condition.op) });
}

/** The parameters some condition asks for. */
function askedFor(value: unknown, out = new Set<string>()): Set<string> {
  if (Array.isArray(value)) for (const one of value) askedFor(one, out);
  else if (typeof value === 'object' && value !== null) {
    const entries = Object.entries(value);
    if (entries.length === 1 && entries[0]?.[0] === 'param' && typeof entries[0][1] === 'string')
      out.add(entries[0][1]);
    else for (const [, one] of entries) askedFor(one, out);
  }
  return out;
}

/** The report without the controls no data set asks for any more. */
export function withoutUnasked(report: Report): Report {
  if (report.parameters === undefined) return report;
  const asked = askedFor(report.datasets);
  const parameters = report.parameters.filter(({ key }) => asked.has(key));
  return parameters.length === report.parameters.length
    ? report
    : patched(report, { parameters: parameters.length === 0 ? undefined : parameters });
}

export function changeParameter(report: Report, key: string, change: Readonly<Record<string, unknown>>): Report {
  return {
    ...report,
    parameters: (report.parameters ?? []).map((one) => (one.key === key ? patched(one, change) : one)),
  };
}

export function moveParameter(report: Report, key: string, by: -1 | 1): Report {
  const parameters = [...(report.parameters ?? [])];
  const from = parameters.findIndex((one) => one.key === key);
  const [moved] = from < 0 || parameters[from + by] === undefined ? [] : parameters.splice(from, 1);
  if (moved === undefined) return report;
  parameters.splice(from + by, 0, moved);
  return { ...report, parameters };
}
