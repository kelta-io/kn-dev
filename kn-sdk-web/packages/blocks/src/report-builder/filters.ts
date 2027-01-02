// A data set's filter in its report (kn-dev spec p11/04 R16): the one editor's edits (`@kn/blocks/filter`)
// made on the report, and the values a reader is asked for.
import {
  controlFor,
  edited,
  type FilterCondition,
  type FilterEdit,
  type FilterField,
  type FilterPath,
  type FilterTree,
  finished,
  isCondition as isOne,
  isUnfinished,
  partAt,
  partsOf as partsIn,
  takesList,
  USUAL,
} from '../filter/model.ts';
import { isTagged } from '../relative.ts';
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

export const isCondition = (part: FilterPart): part is Condition => 'field' in part;
export const partsOf = (filter: Filter | undefined): readonly FilterPart[] =>
  partsIn(filter as FilterTree | undefined) as readonly FilterPart[];

/** The reader themselves, or their place in the organization, where a reference may name one (R16). */
export const readerToken = (target: string | undefined): 'id' | 'orgNode' | undefined =>
  target === 'users' ? 'id' : target === 'org-nodes' ? 'orgNode' : undefined;

/** A card's field as the filter editor knows it: one that is not for filters is offered nothing (spec p8/45 R11). */
export const filterField = (field: CardField): FilterField => ({
  path: field.path,
  label: field.label,
  type: field.type,
  operators: field.use.includes('filter') ? (field.operators ?? []) : [],
  // Only a field that holds several values is served "any of".
  many: field.operators?.includes('containsAny') === true,
  options: field.options,
  target: field.target,
  reader: field.type === 'reference' ? readerToken(field.target) : undefined,
});

export const filterOf = (dataset: Dataset | undefined): Filter | undefined =>
  dataset === undefined || isBlend(dataset) ? undefined : dataset.filter;

/** A filter of the report, a data set's or a value's own (R13), after an edit that asks the reader nothing new. */
export const editedFilter = (report: Report, filter: Filter | undefined, edit: FilterEdit): Filter | undefined =>
  edited(
    filter as FilterTree | undefined,
    edit.kind === 'ask' ? unasked(report, filter, edit.path, edit.field) : edit,
    USUAL,
  ) as Filter | undefined;

/** The report with a person's edit made to a data set's filter; `collection` is what its conditions are about. */
export function editFilter(report: Report, key: string, edit: FilterEdit, collection: string): Report {
  if (edit.kind === 'ask' && edit.on) return askReader(report, key, edit.path, edit.field, collection);
  const filter = editedFilter(report, filterOf(datasetAt(report, key)), edit);
  return withoutUnasked(withDataset(report, key, (one) => patched(one, { filter })));
}

/** A condition on `field` at the end of a data set's filter. */
export const addCondition = (report: Report, key: string, field: CardField): Report =>
  editFilter(report, key, { kind: 'add', path: [], field: filterField(field) }, '');

const settledFilter = <T extends object>(one: T): T => {
  const { filter } = one as { filter?: Filter };
  return filter === undefined ? one : patched(one, { filter: finished(filter as FilterTree) });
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

// ---- asking the reader (R16) -------------------------------------------------------------------

type Asked = { readonly value: { readonly param: string } };

export const isAsked = <C extends { readonly value: unknown }>(condition: C): condition is C & Asked =>
  typeof condition.value === 'object' && condition.value !== null && 'param' in condition.value;

export const parameterOf = (report: Report, condition: { readonly value: unknown }): Parameter | undefined =>
  isAsked(condition) ? report.parameters?.find(({ key }) => key === condition.value.param) : undefined;

const PARAMETER: Readonly<Record<ReturnType<typeof controlFor>, Parameter['type']>> = {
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
export function mayAsk(report: Report, condition: FilterCondition, field: FilterField): boolean {
  const { op, value } = condition;
  return (
    (report.parameters?.length ?? 0) < MOST.parameters &&
    !isRelative(value) &&
    controlFor(field, op) !== 'flag' &&
    // A control of several values answers "one of", not "is" on a field that holds several.
    !(takesList(field, op) && (op === 'eq' || op === 'neq'))
  );
}

/** A value worked out when the report runs: "today", "me". */
export const isRelative = isTagged;

/** Makes the value one the reader chooses, with the present one to begin with. */
function askReader(report: Report, key: string, path: FilterPath, field: FilterField, collection: string): Report {
  const condition = partAt(filterOf(datasetAt(report, key)) as FilterTree | undefined, path);
  if (condition === undefined || !isOne(condition) || isAsked(condition) || !mayAsk(report, condition, field)) {
    return report;
  }
  const type = PARAMETER[controlFor(field, condition.op)];
  const parameters = report.parameters ?? [];
  const name = freeKey(
    parameters.map((one) => one.key),
    field.path.slice(field.path.lastIndexOf('.') + 1),
  );
  const parameter = {
    key: name,
    type,
    label: field.label,
    ...(takesList(field, condition.op) ? { multiple: true } : {}),
    ...(type === 'choice' ? { field: { collection, field: field.path } } : {}),
    ...(type === 'reference' ? { collection: field.target } : {}),
    ...(isUnfinished(condition) ? {} : { default: condition.value }),
  } as Parameter;
  const edit: FilterEdit = { kind: 'value', path, value: { param: name } };
  return editFilter({ ...report, parameters: [...parameters, parameter] }, key, edit, collection);
}

/** The reader is asked no more: the value the report began with stands. */
function unasked(report: Report, filter: Filter | undefined, path: FilterPath, field: FilterField): FilterEdit {
  const condition = partAt(filter as FilterTree | undefined, path);
  const known = condition !== undefined && isOne(condition) ? condition : undefined;
  const begins = known === undefined ? undefined : parameterOf(report, known)?.default;
  return { kind: 'value', path, value: begins ?? USUAL.value(field, known?.op ?? '') };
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
