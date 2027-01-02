// A value of a data set as a metric of the workspace (kn-dev spec p11/07 R14): the row `metrics` takes, or
// why there is none. What a metric can hold is kn-dev spec p8/09 R2 to R5; whatever its write check would
// refuse, or would read differently from the report, is refused here.

import { fieldOf } from '../filter/model.ts';
import type { ValueFormat } from '../format/value.ts';
import { isAsked, isCondition, isRelative, parameterOf, partsOf, sendable } from './filters.ts';
import { datasetAt } from './model.ts';
import {
  type CardField,
  type Condition,
  type Dataset,
  type Filter,
  type FunctionValue,
  type Groups,
  isBlend,
  isFunction,
  isGroups,
  isMetric,
  type Key,
  type Report,
  type Value,
} from './types.ts';

/** A metric's filter (`metric-definition.v1`): field, operator, plain value, all of them together. */
export type MetricFilter = Readonly<Record<string, Readonly<Record<string, string | number | boolean>>>>;
export type MetricKind = 'count' | 'sum' | 'avg' | 'min' | 'max';

export interface SimpleMeasure {
  readonly kind: MetricKind;
  readonly field?: string;
}
type Side = SimpleMeasure & { readonly filter?: MetricFilter };
export type Measure = SimpleMeasure | { readonly kind: 'ratio'; readonly numerator: Side; readonly denominator: Side };

export interface MetricDraft {
  readonly collection: string;
  readonly measure: Measure;
  readonly filter?: MetricFilter;
  readonly timeField?: string;
  readonly dimensions: readonly { readonly field: string }[];
  /** Left out where the server's own is how the report shows the value. */
  readonly format?: ValueFormat;
  readonly goodDirection: 'up';
  readonly defaultRange: 'this-month';
  readonly active: true;
}

/** The draft with what the person fills in: the attributes of a `metrics` row. */
export interface NewMetric extends MetricDraft {
  readonly name: string;
  readonly displayName: string;
  readonly description?: string;
}

/** Why a value makes no metric: `blocks.reportBuilder.metric.no.<reason>`. */
export const NO_METRIC = [
  'blend',
  'metric',
  'function',
  'formula',
  'path',
  'money',
  'field',
  'filterAny',
  'filterPath',
  'filterDate',
  'filterReader',
  'filterAsked',
  'filterPeriods',
  'filterZone',
  'filterOperator',
  'filterValue',
  'filterTwice',
  'filterMany',
] as const;
export type NoMetric = (typeof NO_METRIC)[number];

/** What is measured, and the conditions on it alone. */
export interface Measured {
  readonly value: FunctionValue;
  readonly conditions: readonly Condition[];
}

export type MetricAttempt =
  | {
      readonly metric: MetricDraft;
      /** One, or the two of a ratio. */
      readonly measured: readonly Measured[];
      /** The conditions on all of it, to be said in words. */
      readonly conditions: readonly Condition[];
      /** Whether the data set has a period, which stays in the report. */
      readonly period: boolean;
      readonly refused?: undefined;
    }
  | { readonly refused: NoMetric };

const KINDS: ReadonlySet<string> = new Set<MetricKind>(['count', 'sum', 'avg', 'min', 'max']);
/** `metric-definition.v1`'s `maxProperties`. */
const MOST_FIELDS = 20;
const DAY = /^\d{4}-\d{2}-\d{2}$/;
const OPERAND = '(?:([A-Za-z_]\\w*)|\\(\\s*([A-Za-z_]\\w*)\\s*\\))';
const RATIO = new RegExp(`^\\s*${OPERAND}\\s*/\\s*${OPERAND}\\s*$`);

/** Carries a reason out of the steps below; `metricFrom` answers it. */
class Refused extends Error {
  constructor(readonly reason: NoMetric) {
    super(reason);
  }
}
const refuse = (reason: NoMetric): never => {
  throw new Refused(reason);
};

/** `value`, a key among the values of the data set `key`, as a metric. `fields` is the collection's card. */
export function metricFrom(report: Report, key: string, value: string, fields: readonly CardField[]): MetricAttempt {
  // A condition nobody finished filters nothing yet, here as in the figures.
  const sent = sendable(report);
  try {
    return made(sent, datasetAt(sent, key), value, fields);
  } catch (error) {
    if (error instanceof Refused) return { refused: error.reason };
    throw error;
  }
}

function made(report: Report, dataset: Dataset | undefined, key: string, fields: readonly CardField[]): MetricAttempt {
  if (dataset === undefined || isBlend(dataset) || !isGroups(dataset)) return refuse('blend');
  const values: readonly Value[] = dataset.values;
  const entry = values.find((value) => value.key === key);
  if (entry === undefined) return refuse('field');
  if (isMetric(entry)) return refuse('metric');
  const sides = isFunction(entry) ? [entry] : ratioOf(entry, values);
  const measures = sides.map((side) => measureOf(side, fields));
  const period = periodOf(report, dataset.filter, fields);
  const conditions = conditionsIn(dataset.filter).filter((condition) => condition !== period);
  const measured = sides.map((side) => ({ value: side, conditions: conditionsIn(side.filter) }));
  const base = filterFrom(conditions, fields);
  const own = measured.map((one) => filterFrom(one.conditions, fields));
  // Both hold at once. A report reads a metric's filters as one list, where a field and an operator stand once.
  const whole = own.map((filter) => joined(base, filter));
  const [measure, below] = measures as [SimpleMeasure, SimpleMeasure | undefined];
  const ratio = below !== undefined;
  const filter = ratio ? base : (whole[0] ?? base);
  const date = period?.field ?? dateOf(dataset, fields);
  const format = formatOf(entry, ratio, sides[0], fields);
  return {
    metric: {
      collection: dataset.collection,
      measure: ratio
        ? { kind: 'ratio', numerator: sideOf(measure, own[0]), denominator: sideOf(below, own[1]) }
        : measure,
      ...(isNone(filter) ? {} : { filter }),
      ...(date === undefined ? {} : { timeField: date }),
      dimensions: dimensionsOf(dataset, date, fields),
      ...(format === undefined ? {} : { format }),
      goodDirection: 'up',
      defaultRange: 'this-month',
      active: true,
    },
    measured: ratio ? measured : measured.map(({ value }) => ({ value, conditions: [] })),
    conditions: ratio ? conditions : [...conditions, ...(measured[0]?.conditions ?? [])],
    period: period !== undefined,
  };
}

// ---- what is measured ----------------------------------------------------------------------------

/** The two values a formula divides; any other calculation is none. */
function ratioOf(entry: Value, values: readonly Value[]): readonly FunctionValue[] {
  const { calc } = entry as { calc?: { readonly expression?: string } };
  const found = RATIO.exec(calc?.expression ?? '');
  if (found === null) return refuse('formula');
  return [found[1] ?? found[2], found[3] ?? found[4]].map((name) => {
    const side = values.find((value) => value.key === name);
    if (side === undefined) return refuse('formula');
    if (isMetric(side)) return refuse('metric');
    return isFunction(side) ? side : refuse('formula');
  });
}

function measureOf({ fn, field: path }: FunctionValue, fields: readonly CardField[]): SimpleMeasure {
  if (!KINDS.has(fn)) return refuse('function');
  const kind = fn as MetricKind;
  if (path === undefined) return { kind };
  const field = fieldOf(fields, path);
  // A metric sums no amount: its currency would be lost (kn-dev spec p10/03 R28).
  if (field?.type === 'money' && !field.path.includes('.')) return refuse('money');
  if (path.includes('.')) return refuse('path');
  const dated = field?.type === 'date' || field?.type === 'datetime';
  const fits = field?.type === 'number' || (dated && (kind === 'min' || kind === 'max'));
  return fits ? { kind, field: path } : refuse('field');
}

const sideOf = (measure: SimpleMeasure, filter: MetricFilter | undefined): Side =>
  filter === undefined || isNone(filter) ? measure : { ...measure, filter };

/** The metric prints as the value does now: the server's own are percent for a ratio, else a number. */
function formatOf(
  entry: Value,
  ratio: boolean,
  side: FunctionValue | undefined,
  fields: readonly CardField[],
): ValueFormat | undefined {
  const own = (entry as { format?: ValueFormat }).format;
  if (own !== undefined) return own;
  if (ratio) return { kind: 'number' };
  const type = fields.find(({ path }) => path === side?.field)?.type;
  return type === 'date' || type === 'datetime' ? { kind: type } : undefined;
}

// ---- its filter ----------------------------------------------------------------------------------

/**
 * The data set's period: the one range on a date of its own that holds for all of it. It says which part of
 * the figure the report shows, not what is measured, so the metric has its date and not its range.
 */
function periodOf(report: Report, filter: Filter | undefined, fields: readonly CardField[]): Condition | undefined {
  if (filter === undefined || !('all' in filter)) return undefined;
  const [period, another] = filter.all
    .filter(isCondition)
    .filter((condition) => condition.op === 'within' && isDate(condition.field, fields))
    .filter((condition) => !isAsked(condition) || parameterOf(report, condition)?.type === 'dateRange');
  return another === undefined ? period : refuse('filterPeriods');
}

/** Whether `path` is a field a metric takes as its date. */
const isDate = (path: string, fields: readonly CardField[]): boolean =>
  !path.includes('.') &&
  fields.some((field) => field.path === path && (field.type === 'date' || field.type === 'datetime'));

/** The conditions of a filter that all have to hold. */
function conditionsIn(filter: Filter | undefined): readonly Condition[] {
  const parts = partsOf(filter);
  if (filter !== undefined && 'any' in filter && parts.length > 1) return refuse('filterAny');
  return parts.flatMap((part) => (isCondition(part) ? [part] : conditionsIn(part)));
}

const isNone = (filter: MetricFilter): boolean => Object.keys(filter).length === 0;

function filterFrom(conditions: readonly Condition[], fields: readonly CardField[]): MetricFilter {
  return conditions.reduce<MetricFilter>(
    (filter, condition) => joined(filter, { [condition.field]: termsOf(condition, fields) }),
    {},
  );
}

/** Both filters as one; a field under one operator has one value. */
function joined(left: MetricFilter, right: MetricFilter): MetricFilter {
  const out: Record<string, Record<string, string | number | boolean>> = {};
  for (const [field, terms] of [...Object.entries(left), ...Object.entries(right)]) {
    const has = out[field] ?? {};
    for (const [op, value] of Object.entries(terms)) {
      if (Object.hasOwn(has, op) && has[op] !== value) return refuse('filterTwice');
      has[op] = value;
    }
    out[field] = has;
  }
  return Object.keys(out).length > MOST_FIELDS ? refuse('filterMany') : out;
}

/** One condition as operators with plain values. */
function termsOf(condition: Condition, fields: readonly CardField[]): MetricFilter[string] {
  const { field: path, op } = condition;
  const value: unknown = condition.value;
  if (isAsked(condition)) return refuse('filterAsked');
  if (isRelative(value)) return refuse('$user' in (value as object) ? 'filterReader' : 'filterDate');
  if (typeof value === 'object' && value !== null && 'preset' in value) return refuse('filterDate');
  if (path.includes('.')) return refuse('filterPath');
  const field = fieldOf(fields, path);
  // The list grammar walks a tree only in a list, not in a metric's filter.
  if (field === undefined || op === 'ancestorsOf' || op === 'descendantOf') return refuse('filterOperator');
  if (op === 'within') {
    const { from, to } = value as { readonly from: string; readonly to: string };
    const days = [from, to].filter((moment) => DAY.test(moment)).length;
    if (days !== (field.type === 'date' ? 2 : 0)) return refuse('filterZone');
    return { gte: from, lt: to };
  }
  const given = (Array.isArray(value) ? value : [value]) as readonly (string | number | boolean)[];
  // A day on an instant begins at each reader's own midnight; a metric's would begin at UTC's.
  if (field.type === 'datetime' && given.some((one) => DAY.test(String(one)))) return refuse('filterZone');
  const plain = given.map(plainValue);
  const many = op === 'containsAny' || op === 'containsAll' || ((op === 'eq' || op === 'neq') && holdsMany(field));
  if (many) return { [op]: JSON.stringify(plain.map(String)) };
  if (op === 'in') {
    const texts = plain.map(String);
    // The values are sent in one text, and read back at its commas.
    if (texts.some((text) => text.includes(',') || text !== text.trim())) return refuse('filterValue');
    return { in: texts.join(',') };
  }
  const [only] = plain;
  return only === undefined || plain.length > 1 ? refuse('filterValue') : { [op]: only };
}

/** A field of several texts can be filtered, and groups nothing. */
const holdsMany = ({ type, use }: CardField): boolean =>
  (type === 'text' || type === 'picklist') && !use.includes('key');

/** A value as the filter's schema takes it: no fraction but in a text, nothing that reads as a binding. */
function plainValue(value: string | number | boolean): string | number | boolean {
  if (typeof value === 'number' && !Number.isSafeInteger(value)) {
    const text = String(value);
    return /^-?\d+(\.\d+)?$/.test(text) ? text : refuse('filterValue');
  }
  return value === '' || (typeof value === 'string' && value.startsWith('$')) ? refuse('filterValue') : value;
}

// ---- its date and its dimensions -----------------------------------------------------------------

const keysIn = (dataset: Groups): readonly Key[] => [...(dataset.rows ?? []), ...(dataset.columns ?? [])];

/** The first date the data set is grouped by: what it is about when it has no period. */
const dateOf = (dataset: Groups, fields: readonly CardField[]): string | undefined =>
  keysIn(dataset).find(({ field }) => isDate(field, fields))?.field;

/** The groups a metric can be split by: each value of a field of its own, so no steps and no ranges. */
function dimensionsOf(
  dataset: Groups,
  date: string | undefined,
  fields: readonly CardField[],
): MetricDraft['dimensions'] {
  const groups = keysIn(dataset)
    .filter(({ field, bucket }) => bucket === undefined && field !== date && !field.includes('.'))
    .filter(({ field: path }) => fields.some((field) => field.path === path && field.use.includes('key')));
  return [...new Set(groups.map(({ field }) => field))].map((field) => ({ field }));
}

// ---- its name ------------------------------------------------------------------------------------

/** `metrics.name`, which never changes once it is saved. */
export const METRIC_NAME = /^[a-z][a-z0-9_-]*$/;
export const LONGEST_NAME = 100;

/** A name made from a label, that `taken` does not hold. */
export function metricName(label: string, taken: readonly string[]): string {
  const plain = label
    .normalize('NFD')
    .replace(/\p{M}+/gu, '')
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^[^a-z]+|-+$/g, '')
    .slice(0, LONGEST_NAME - 4);
  const start = plain === '' ? 'metric' : plain;
  let name = start;
  for (let n = 2; taken.includes(name); n += 1) name = `${start}-${n}`;
  return name;
}

/** The report with the metric in place of the value: its key stays, so what reads it still does. */
export function withMetric(report: Report, key: string, value: string, metric: string): Report {
  return {
    ...report,
    datasets: report.datasets.map((dataset) =>
      dataset.key === key && isGroups(dataset)
        ? {
            ...dataset,
            values: dataset.values.map((one) => (one.key === value ? { key: value, metric } : one)) as Groups['values'],
          }
        : dataset,
    ),
  };
}
