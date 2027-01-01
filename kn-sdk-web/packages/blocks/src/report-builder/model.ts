// What a person does to a data set, as pure edits of its definition (kn-dev spec p11/04 R11, R13, R14,
// R17). Nothing here judges a definition: the server's checker is the only judge (K3). What an edit
// refuses is only what a shelf has no room for or cannot hold.
import { freeKey, namesIn } from './keys.ts';
import {
  type Block,
  type Calc,
  type Card,
  type CardField,
  type CardMetric,
  type Dataset,
  type FunctionValue,
  type Groups,
  isBlend,
  isCalc,
  isGroups,
  isRecords,
  type Key,
  type Records,
  type Report,
  type Shape,
  type Value,
} from './types.ts';

/** Where a chip stands. `fields` are the columns of a list of records. */
export type Shelf = 'values' | 'rows' | 'columns' | 'fields';
export const SHELVES = ['values', 'rows', 'columns'] as const;

/** What `report.v1` holds at most: a shelf with no room says so before the server does. */
export const MOST = { datasets: 8, values: 20, rows: 4, columns: 2, fields: 30, parameters: 20 } as const;

/** Why an edit did nothing: a message of the builder's, `blocks.reportBuilder.refused.<reason>`. */
export type Refusal = 'full' | 'notKey' | 'notValue' | 'notColumn' | 'notFilter' | 'hasKeys' | 'calculated' | 'onlyOne';

export type Edit = { readonly report: Report; readonly refused?: undefined } | { readonly refused: Refusal };

export interface ChipPlace {
  readonly shelf: Shelf;
  readonly index: number;
}

const refuse = (refused: Refusal): Edit => ({ refused });

export const datasetAt = (report: Report, key: string): Dataset | undefined =>
  report.datasets.find((dataset) => dataset.key === key);

/** The definition with the data set `key` changed. */
export function withDataset(report: Report, key: string, change: (dataset: Dataset) => Dataset): Report {
  return { ...report, datasets: report.datasets.map((dataset) => (dataset.key === key ? change(dataset) : dataset)) };
}

/** A data set's entries on a shelf; none when it has no such shelf. */
export function entriesOf(dataset: Dataset, shelf: Shelf): readonly { readonly key: string }[] {
  return ((dataset as unknown as Record<string, unknown>)[shelf] as { key: string }[] | undefined) ?? [];
}

function withEntries(dataset: Dataset, shelf: Shelf, entries: readonly { readonly key: string }[]): Dataset {
  const next = { ...dataset, [shelf]: entries } as unknown as Record<string, unknown>;
  // `values` and `fields` are always written; an empty list of keys is no keys.
  if (entries.length === 0 && (shelf === 'rows' || shelf === 'columns')) delete next[shelf];
  return next as unknown as Dataset;
}

export const keysOf = (dataset: Dataset): readonly string[] =>
  (['rows', 'columns', 'values', 'fields'] as const).flatMap((shelf) =>
    entriesOf(dataset, shelf).map(({ key }) => key),
  );

const lastName = (path: string): string => path.slice(path.lastIndexOf('.') + 1);
const isTime = (field: CardField): boolean => field.type === 'date' || field.type === 'datetime';
const isAmount = (field: CardField): boolean => field.type === 'money' || field.type === 'number';

/** The functions that measure a field, the usual one first. */
export function functionsFor(field: CardField | undefined): readonly FunctionValue['fn'][] {
  if (field === undefined) return ['count'];
  if (isAmount(field)) return ['sum', 'avg', 'min', 'max', 'median', 'percentile', 'countDistinct'];
  return isTime(field) ? ['max', 'min', 'countDistinct'] : ['countDistinct'];
}

/** Where a click puts a field (R11). */
export function usualShelf(field: CardField, dataset: Dataset): Shelf {
  if (isRecords(dataset)) return 'fields';
  if (isAmount(field) && field.use.includes('value')) return 'values';
  if (isTime(field) && entriesOf(dataset, 'columns').length < MOST.columns) return 'columns';
  return 'rows';
}

/** Whether `field` may stand on `shelf`. */
export function mayStand(field: CardField, shelf: Shelf): boolean {
  if (shelf === 'fields') return field.use.includes('column');
  return field.use.includes(shelf === 'values' ? 'value' : 'key');
}

const KEPT_OUT: Readonly<Record<Shelf, Refusal>> = {
  values: 'notValue',
  rows: 'notKey',
  columns: 'notKey',
  fields: 'notColumn',
};

function keyOf(dataset: Dataset, field: CardField): Key {
  return {
    key: freeKey(keysOf(dataset), lastName(field.path)),
    field: field.path,
    ...(isTime(field) ? { bucket: 'auto' as const } : {}),
  };
}

function measureOf(dataset: Dataset, field: CardField): Value {
  return {
    key: freeKey(keysOf(dataset), lastName(field.path)),
    fn: functionsFor(field)[0] ?? 'countDistinct',
    field: field.path,
  } as Value;
}

function insert(dataset: Dataset, shelf: Shelf, entry: { readonly key: string }, index?: number): Dataset {
  const entries = [...entriesOf(dataset, shelf)];
  entries.splice(index ?? entries.length, 0, entry);
  return withEntries(dataset, shelf, entries);
}

const hasShelf = (dataset: Dataset, shelf: Shelf): boolean =>
  isRecords(dataset) ? shelf === 'fields' : isGroups(dataset) ? shelf !== 'fields' : shelf === 'values';

/** Puts a field on a shelf; its usual one when none is named. */
export function addField(report: Report, key: string, field: CardField, shelf?: Shelf, index?: number): Edit {
  const dataset = datasetAt(report, key);
  if (dataset === undefined || isBlend(dataset)) return refuse('notKey');
  const at = shelf ?? usualShelf(field, dataset);
  if (!hasShelf(dataset, at)) return refuse(isRecords(dataset) ? 'notColumn' : KEPT_OUT[at]);
  if (!mayStand(field, at)) return refuse(KEPT_OUT[at]);
  if (entriesOf(dataset, at).length >= MOST[at]) return refuse('full');
  const entry =
    at === 'values'
      ? measureOf(dataset, field)
      : at === 'fields'
        ? { key: freeKey(keysOf(dataset), lastName(field.path)), field: field.path }
        : keyOf(dataset, field);
  return { report: withDataset(report, key, (one) => insert(one, at, entry, index)) };
}

export function addMetric(report: Report, key: string, metric: CardMetric, index?: number): Edit {
  const dataset = datasetAt(report, key);
  if (dataset === undefined || !isGroups(dataset)) return refuse('notColumn');
  if (dataset.values.length >= MOST.values) return refuse('full');
  const entry = { key: freeKey(keysOf(dataset), metric.name), metric: metric.name };
  return { report: withDataset(report, key, (one) => insert(one, 'values', entry, index)) };
}

/** Adds a formula over the other values (R15). */
export function addCalculated(report: Report, key: string, expression: string, label?: string): Edit {
  const dataset = datasetAt(report, key);
  if (dataset === undefined || isRecords(dataset)) return refuse('notColumn');
  if (dataset.values.length >= MOST.values) return refuse('full');
  const entry = {
    key: freeKey(keysOf(dataset), label ?? 'calculated'),
    ...(label === undefined || label === '' ? {} : { label }),
    calc: { expression },
  };
  return { report: withDataset(report, key, (one) => insert(one, 'values', entry)) };
}

/** The count of records: a value of no field. */
export function addCount(report: Report, key: string, label: string): Edit {
  const dataset = datasetAt(report, key);
  if (dataset === undefined || !isGroups(dataset)) return refuse('notColumn');
  if (dataset.values.length >= MOST.values) return refuse('full');
  const entry = { key: freeKey(keysOf(dataset), 'count'), fn: 'count' as const, label };
  return { report: withDataset(report, key, (one) => insert(one, 'values', entry)) };
}

/** The values of `dataset` a calculation reads. */
export function readsOf(calc: Calc): readonly string[] {
  return 'expression' in calc ? namesIn(calc.expression) : [calc.value];
}

/**
 * The values that would go with the value `value` of a data set: each that is worked out from it, and
 * each worked out from those (R14).
 */
export function dependants(dataset: Dataset, value: string): readonly string[] {
  const gone = new Set([value]);
  const values = entriesOf(dataset, 'values') as readonly Value[];
  for (let before = 0; before !== gone.size; ) {
    before = gone.size;
    for (const entry of values) {
      if (isCalc(entry) && readsOf(entry.calc).some((name) => gone.has(name))) gone.add(entry.key);
    }
  }
  gone.delete(value);
  return values.map(({ key }) => key).filter((key) => gone.has(key));
}

/** The blends' values that read `value` of the data set `key`. */
export function blendedFrom(report: Report, key: string, value: string): readonly { dataset: string; value: string }[] {
  return report.datasets
    .filter(isBlend)
    .flatMap((blend) =>
      blend.values.flatMap((entry) =>
        'from' in entry && entry.from.dataset === key && entry.from.value === value
          ? [{ dataset: blend.key, value: entry.key }]
          : [],
      ),
    );
}

/** A data set without what names an entry that is gone: its order, its limit and its totals. */
function settled(dataset: Dataset): Dataset {
  if (isBlend(dataset)) return dataset;
  const known = new Set(keysOf(dataset));
  const next = { ...dataset } as Groups | Records;
  if (next.sort !== undefined) {
    const sort = next.sort.filter(({ by }) => known.has(by));
    if (sort.length === 0) delete (next as { sort?: unknown }).sort;
    else next.sort = sort as NonNullable<Groups['sort']>;
  }
  if (!isGroups(next)) return next;
  const rows = next.rows?.length ?? 0;
  if (rows === 0 && next.limit !== undefined) delete (next as { limit?: unknown }).limit;
  if (next.totals !== undefined) {
    const totals = next.totals.filter(
      (total) =>
        (total === 'rows' && rows > 0) ||
        (total === 'columns' && (next.columns?.length ?? 0) > 0) ||
        (total === 'subtotals' && rows > 1),
    );
    if (totals.length === 0) delete (next as { totals?: unknown }).totals;
    else next.totals = totals;
  }
  return next;
}

function withoutValues(report: Report, key: string, values: ReadonlySet<string>): Report {
  let next = withDataset(report, key, (one) =>
    settled(
      withEntries(
        one,
        'values',
        entriesOf(one, 'values').filter((entry) => !values.has(entry.key)),
      ),
    ),
  );
  for (const value of values) {
    for (const from of blendedFrom(next, key, value)) {
      const blend = datasetAt(next, from.dataset);
      const all = blend === undefined ? [] : dependants(blend, from.value);
      next = withoutValues(next, from.dataset, new Set([from.value, ...all]));
    }
  }
  return next;
}

/** Takes a chip away, with the values worked out from it. */
export function removeChip(report: Report, key: string, place: ChipPlace): Edit {
  const dataset = datasetAt(report, key);
  const entry = dataset === undefined ? undefined : entriesOf(dataset, place.shelf)[place.index];
  if (dataset === undefined || entry === undefined) return { report };
  if (place.shelf === 'values') {
    return { report: withoutValues(report, key, new Set([entry.key, ...dependants(dataset, entry.key)])) };
  }
  const entries = entriesOf(dataset, place.shelf).filter((one) => one !== entry);
  let next = withDataset(report, key, (one) => settled(withEntries(one, place.shelf, entries)));
  if (place.shelf === 'rows') next = withoutMatch(next, key, entry.key);
  return { report: next };
}

/** A blend matches on row keys: one that is gone is matched on no more. */
function withoutMatch(report: Report, key: string, row: string): Report {
  return {
    ...report,
    datasets: report.datasets.map((dataset) => {
      if (!isBlend(dataset)) return dataset;
      const place = dataset.of.indexOf(key);
      return place < 0 ? dataset : { ...dataset, on: dataset.on.filter((match) => match[place] !== row) };
    }),
  };
}

/** Moves a chip along its shelf or to another. */
export function moveChip(
  report: Report,
  key: string,
  from: ChipPlace,
  to: ChipPlace,
  fieldOf: (path: string) => CardField | undefined,
): Edit {
  const dataset = datasetAt(report, key);
  const entry = dataset === undefined ? undefined : entriesOf(dataset, from.shelf)[from.index];
  if (dataset === undefined || entry === undefined) return { report };
  const without = entriesOf(dataset, from.shelf).filter((one) => one !== entry);
  if (from.shelf === to.shelf) {
    const entries = [...without];
    const index = Math.max(0, Math.min(to.index, entries.length));
    if (index === from.index) return { report };
    entries.splice(index, 0, entry);
    return { report: withDataset(report, key, (one) => withEntries(one, from.shelf, entries)) };
  }
  if (!hasShelf(dataset, to.shelf)) return refuse(KEPT_OUT[to.shelf]);
  if (entriesOf(dataset, to.shelf).length >= MOST[to.shelf]) return refuse('full');
  const isKey = (shelf: Shelf): boolean => shelf === 'rows' || shelf === 'columns';
  if (isKey(from.shelf) && isKey(to.shelf)) {
    const next = withDataset(report, key, (one) =>
      settled(insert(withEntries(one, from.shelf, without), to.shelf, entry, to.index)),
    );
    return { report: from.shelf === 'rows' ? withoutMatch(next, key, entry.key) : next };
  }
  const path = (entry as { field?: string }).field;
  if (path === undefined) return refuse('calculated');
  const field = fieldOf(path);
  if (field === undefined || !mayStand(field, to.shelf)) return refuse(KEPT_OUT[to.shelf]);
  const taken = removeChip(report, key, from);
  return taken.refused === undefined ? addField(taken.report, key, field, to.shelf, to.index) : taken;
}

/** Changes an entry's own settings; a member set to `undefined` is left out. */
export function changeChip(
  report: Report,
  key: string,
  place: ChipPlace,
  change: Readonly<Record<string, unknown>>,
): Report {
  return withDataset(report, key, (one) => {
    const entries = entriesOf(one, place.shelf).map((entry, index) =>
      index === place.index ? patched(entry, change) : entry,
    );
    return settled(withEntries(one, place.shelf, entries));
  });
}

/** `value` with the members of `change`; an `undefined` one is taken out. */
export function patched<T extends object>(value: T, change: Readonly<Record<string, unknown>>): T {
  return Object.fromEntries(Object.entries({ ...value, ...change }).filter(([, one]) => one !== undefined)) as T;
}

/** Changes the data set's own members: its filter, order, limit, totals, title or comparison. */
export function changeDataset(report: Report, key: string, change: Readonly<Record<string, unknown>>): Report {
  return withDataset(report, key, (one) => patched(one, change));
}

// ---- order (R13) -------------------------------------------------------------------------------

export type Direction = 'asc' | 'desc';

/** How a data set is ordered by one of its entries. */
export function orderOf(dataset: Dataset, by: string): Direction | undefined {
  const found = isBlend(dataset) ? undefined : dataset.sort?.find((term) => term.by === by);
  return found === undefined ? undefined : (found.dir ?? 'asc');
}

/**
 * Orders by an entry, or no more. Groups are put in order by one value at most, which comes before the
 * keys: they decide between equals, in the order they stand on the shelf.
 */
export function orderBy(report: Report, key: string, by: string, dir: Direction | undefined): Report {
  return withDataset(report, key, (one) => {
    if (isBlend(one)) return one;
    const isValue = (name: string): boolean => entriesOf(one, 'values').some((value) => value.key === name);
    const kept = (one.sort ?? []).filter(
      (term) => term.by !== by && !(dir !== undefined && isValue(by) && isValue(term.by)),
    );
    const places = keysOf(one);
    const next = dir === undefined ? kept : [...kept, { by, dir }];
    const weight = (name: string): number => (isValue(name) ? -1 : places.indexOf(name));
    const sort = isRecords(one) ? next : next.sort((left, right) => weight(left.by) - weight(right.by));
    return patched(one, { sort: sort.length === 0 ? undefined : sort });
  });
}

/** Turns a kind of totals on or off. */
export function showTotal(report: Report, key: string, total: 'rows' | 'columns' | 'subtotals', on: boolean): Report {
  return withDataset(report, key, (one) => {
    if (!isGroups(one)) return one;
    const totals = (one.totals ?? []).filter((each) => each !== total);
    if (on) totals.push(total);
    return patched(one, { totals: totals.length === 0 ? undefined : totals });
  });
}

// ---- also show (R14) ---------------------------------------------------------------------------

export const ALSO_SHOW = [
  'shareOfColumn',
  'shareOfTotal',
  'runningTotal',
  'change',
  'changeRatio',
  'rank',
  'movingAverage',
] as const;
export type AlsoShow = (typeof ALSO_SHOW)[number];
/** A moving average starts over this many cells. */
const WINDOW = 3;

function calcOf(form: AlsoShow, value: string): Calc {
  switch (form) {
    case 'shareOfColumn':
      return { fn: 'shareOf', value, of: 'column' };
    case 'shareOfTotal':
      return { fn: 'shareOf', value, of: 'total' };
    case 'movingAverage':
      return { fn: 'movingAverage', value, window: WINDOW };
    default:
      return { fn: form, value };
  }
}

const isForm = (calc: Calc, form: AlsoShow, value: string): boolean => {
  const wanted = calcOf(form, value) as Record<string, unknown>;
  const has = calc as unknown as Record<string, unknown>;
  return has.value === value && has.fn === wanted.fn && (wanted.of === undefined || has.of === wanted.of);
};

/** The value that shows `value` as `form`, when there is one. */
export function shownAs(dataset: Dataset, value: string, form: AlsoShow): Value | undefined {
  return (entriesOf(dataset, 'values') as readonly Value[]).find(
    (entry) => isCalc(entry) && isForm(entry.calc, form, value),
  );
}

/** Adds the calculated value right after the one it is worked out from, or takes it away. */
export function alsoShow(report: Report, key: string, value: string, form: AlsoShow, on: boolean): Edit {
  const dataset = datasetAt(report, key);
  if (dataset === undefined || isRecords(dataset)) return refuse('notColumn');
  const values = entriesOf(dataset, 'values');
  const there = shownAs(dataset, value, form);
  if (!on) {
    return there === undefined
      ? { report }
      : removeChip(report, key, { shelf: 'values', index: values.indexOf(there) });
  }
  if (there !== undefined) return { report };
  if (values.length >= MOST.values) return refuse('full');
  const index = values.findIndex((entry) => entry.key === value);
  let last = index;
  for (let at = index + 1; at < values.length; at += 1) {
    const entry = values[at] as Value;
    if (isCalc(entry) && 'value' in entry.calc && entry.calc.value === value) last = at;
  }
  const entry = { key: freeKey(keysOf(dataset), `${value}_${form}`), calc: calcOf(form, value) };
  const compares = form === 'change' || form === 'changeRatio';
  return {
    report: withDataset(report, key, (one) => {
      const next = insert(one, 'values', entry, last + 1);
      // A change is against something: the period before, until the person chooses.
      return compares && isGroups(next) && next.compare === undefined
        ? { ...next, compare: 'previous' as const }
        : next;
    }),
  };
}

// ---- data sets (R17) ---------------------------------------------------------------------------

/** Adds the data set a card begins with, under a key of its own. */
export function addDataset(report: Report, start: Report): Edit & { readonly key?: string } {
  const first = start.datasets[0];
  if (first === undefined) return refuse('full');
  if (report.datasets.length >= MOST.datasets) return refuse('full');
  const collection = (first as { collection?: string }).collection;
  const key = freeKey(
    report.datasets.map((one) => one.key),
    collection ?? first.key,
  );
  return { report: { ...report, datasets: [...report.datasets, { ...first, key }] }, key };
}

export function copyDataset(report: Report, key: string, title: string): Edit & { readonly key?: string } {
  const from = datasetAt(report, key);
  if (from === undefined || report.datasets.length >= MOST.datasets) return refuse('full');
  const copy = freeKey(
    report.datasets.map((one) => one.key),
    key,
  );
  const at = report.datasets.indexOf(from) + 1;
  const datasets = [...report.datasets];
  datasets.splice(at, 0, { ...from, key: copy, title });
  return { report: { ...report, datasets }, key: copy };
}

/** The blends that put `key` beside others: they go with it. */
export const blendsOf = (report: Report, key: string): readonly string[] =>
  report.datasets.flatMap((one) => (isBlend(one) && one.of.includes(key) ? [one.key] : []));

export function removeDataset(report: Report, key: string): Edit {
  const gone = new Set([key, ...blendsOf(report, key)]);
  const datasets = report.datasets.filter((one) => !gone.has(one.key));
  return datasets.length === 0 ? refuse('onlyOne') : { report: { ...report, datasets } };
}

/** What a switch between totals and a list loses, by shelf; empty is nothing. */
export function lostBySwitch(dataset: Dataset): readonly Shelf[] {
  return (['rows', 'columns', 'values', 'fields'] as const).filter((shelf) => entriesOf(dataset, shelf).length > 0);
}

/** A list begins with the collection's first columns. */
const FIRST_COLUMNS = 5;

/** Totals become a list of records, or a list becomes totals: the collection, the title and the filter stay. */
export function switchKind(
  report: Report,
  key: string,
  to: 'groups' | 'records',
  card: Card,
  countLabel: string,
): Report {
  return withDataset(report, key, (one) => {
    if (isBlend(one) || (to === 'records') === isRecords(one)) return one;
    const kept = {
      key: one.key,
      ...(one.title === undefined ? {} : { title: one.title }),
      collection: one.collection,
      ...(one.filter === undefined ? {} : { filter: one.filter }),
    };
    if (to === 'groups') return { ...kept, values: [{ key: 'count', fn: 'count', label: countLabel }] } as Groups;
    const taken: string[] = [];
    const fields = card.fields
      .filter((field) => field.use.includes('column') && !field.path.includes('.'))
      .slice(0, FIRST_COLUMNS)
      .map((field) => {
        const name = freeKey(taken, field.path);
        taken.push(name);
        return { key: name, field: field.path };
      });
    return { ...kept, kind: 'records', fields } as Records;
  });
}

/** What two data sets may be matched on: each a row key of every one, of one type (R17). */
export interface Match {
  readonly keys: readonly string[];
  readonly label: string;
}

export function matchesOf(report: Report, shapes: readonly Shape[], of: readonly string[]): readonly Match[] {
  const found = of.map((key) => shapes.find((shape) => shape.key === key)?.rowKeys ?? []);
  const fields = of.map((key) => {
    const dataset = datasetAt(report, key);
    return new Map(
      (dataset !== undefined && isGroups(dataset) ? (dataset.rows ?? []) : []).map((row) => [row.key, row]),
    );
  });
  const [head = [], ...others] = found;
  // Each row key is matched once.
  const matched = others.map(() => new Set<string>());
  return head.flatMap((first) => {
    const keys = [first.key];
    for (const [place, rows] of others.entries()) {
      const fits = rows.filter((row) => fitsOn(row, first) && !matched[place]?.has(row.key));
      // The same field under the same name reads best; else the first of the type.
      const best =
        fits.find(
          (row) =>
            lastName(fields[place + 1]?.get(row.key)?.field ?? '') === lastName(fields[0]?.get(first.key)?.field ?? ''),
        ) ?? fits[0];
      if (best === undefined) return [];
      keys.push(best.key);
    }
    for (const [place, key] of keys.slice(1).entries()) matched[place]?.add(key);
    return [{ keys, label: first.label }];
  });
}

/** The row keys of `other` that may be matched on `row`, a row key of the first data set. */
export const mayMatch = (
  shapes: readonly Shape[],
  first: string,
  row: string,
  other: string,
): readonly Shape['rowKeys'][number][] => {
  const keys = (key: string) => shapes.find((shape) => shape.key === key)?.rowKeys ?? [];
  const wanted = keys(first).find((one) => one.key === row);
  return keys(other).filter((one) => wanted !== undefined && fitsOn(one, wanted));
};

const fitsOn = (left: Shape['rowKeys'][number], right: Shape['rowKeys'][number]): boolean =>
  left.type === right.type && left.collection === right.collection && sameBucket(left.bucket, right.bucket);

const sameBucket = (left: unknown, right: unknown): boolean => JSON.stringify(left) === JSON.stringify(right);

/** The data sets a blend may hold: grouped by rows and without columns. */
export const blendable = (report: Report): readonly Groups[] =>
  report.datasets.filter(
    (one): one is Groups => isGroups(one) && (one.rows?.length ?? 0) > 0 && (one.columns?.length ?? 0) === 0,
  );

export function addBlend(
  report: Report,
  of: readonly string[],
  on: readonly (readonly string[])[],
  join: 'all' | 'first',
  title: string,
): Edit & { readonly key?: string } {
  if (report.datasets.length >= MOST.datasets) return refuse('full');
  const taken: string[] = [];
  const values = of.flatMap((key) => {
    const dataset = datasetAt(report, key);
    return (dataset === undefined ? [] : entriesOf(dataset, 'values')).map((value) => {
      const name = freeKey([...taken, ...on.flat()], `${key}_${value.key}`);
      taken.push(name);
      return { key: name, from: { dataset: key, value: value.key } };
    });
  });
  const key = freeKey(
    report.datasets.map((one) => one.key),
    'combined',
  );
  const blend = {
    key,
    title,
    kind: 'blend',
    of: [...of],
    on: on.map((match) => [...match]),
    ...(join === 'first' ? { join } : {}),
    values: values.slice(0, MOST.values),
  };
  return { report: { ...report, datasets: [...report.datasets, blend as unknown as Dataset] }, key };
}

/** The part of a definition a run reads: a change of anything else needs no new figures (R20). */
export function dataPart(report: Report, key?: string): string {
  const wanted = new Set<string>();
  if (key !== undefined) {
    const dataset = datasetAt(report, key);
    wanted.add(key);
    if (dataset !== undefined && isBlend(dataset)) for (const one of dataset.of) wanted.add(one);
  }
  return JSON.stringify([
    report.parameters ?? [],
    key === undefined ? report.datasets : report.datasets.filter((one) => wanted.has(one.key)),
  ]);
}

export const layoutOf = (report: Report): readonly Block[] | null =>
  (report.layout?.nodes as readonly Block[] | undefined) ?? null;
