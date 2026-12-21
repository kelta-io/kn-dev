/**
 * From a list's conditions to the list grammar (spec p1/08), and the query of the `_aggregate` read of its
 * group and lane totals (spec p2/03 → Aggregate contract; spec p2/28 C5).
 */
import {
  type CollectionQuery,
  type CollectionSchemaField,
  FILTER_OPERATORS,
  type FilterOperator,
  isFilterOperator,
  type QueryPair,
  query,
} from '@kn/sdk';
import { isQueryable } from '../fields.ts';
import { type BindingMoment, bind, fieldKind, isTagged, takesRelative } from '../relative.ts';
import type { Condition } from './state.ts';

export type Criteria = NonNullable<CollectionQuery['filter']>;

const LIST_OPERATORS: readonly string[] = ['in', 'containsAny', 'containsAll'];

/** The operators a field takes: its catalog type's (`operators`), else every short form. */
export function operatorsOf(field: CollectionSchemaField): FilterOperator[] {
  if (field.operators === undefined) {
    return [...FILTER_OPERATORS];
  }
  return field.operators.map((operator) => operator.name).filter(isFilterOperator);
}

/** True when an operator takes a list of strings. */
export function takesList(field: CollectionSchemaField | undefined, op: string): boolean {
  return (
    LIST_OPERATORS.includes(op) ||
    field?.operators?.find((operator) => operator.name === op)?.operand === 'string-array'
  );
}

/**
 * The query pairs of `conditions`, merged with `base`; null when one cannot be sent as written
 * (a field the caller cannot read or query, an operator its type refuses, an operand of the wrong
 * shape, or a field and operator given twice). The list then reads nothing (spec p2/28 C4).
 */
export function conditionCriteria(
  conditions: readonly Condition[],
  fields: readonly CollectionSchemaField[],
  base: Criteria = {},
  moment?: BindingMoment,
): Criteria | null {
  const found: Record<string, Record<string, unknown>> = {};
  for (const condition of conditions) {
    const field = fields.find((candidate) => candidate.name === condition.field);
    if (field === undefined || !isFilterOperator(condition.op) || !isQueryable(field, condition.op)) {
      return null;
    }
    if (!operatorsOf(field).includes(condition.op)) {
      return null;
    }
    const list = takesList(field, condition.op);
    let value = condition.value;
    if (isTagged(value)) {
      // A relative value binds for this reader at this load (kn-dev spec p8/18 R12, R15, R16): a
      // token on a field or operator R11 refuses, or one that needs a user with none, reads nothing.
      const bound =
        moment === undefined || !takesRelative(fieldKind(field.type, field.reference?.target), condition.op)
          ? null
          : bind(
              value,
              fieldKind(field.type, field.reference?.target),
              moment.now,
              moment.timeZone,
              moment.userId,
              moment.orgNodeId,
            );
      if (bound === null || !('value' in bound)) {
        return null;
      }
      value = bound.value;
    }
    const usable = Array.isArray(value)
      ? list && value.length > 0 && (condition.op !== 'in' || value.every((item) => !item.includes(',')))
      : !list;
    if (!usable || found[field.name]?.[condition.op] !== undefined) {
      return null;
    }
    found[field.name] = { ...found[field.name], [condition.op]: value };
  }
  const merged: Record<string, Record<string, unknown>> = { ...(found as Record<string, Record<string, unknown>>) };
  // Last: a fixed filter wins over the user's on the same field and operator.
  for (const [name, operations] of Object.entries(base)) {
    merged[name] = { ...merged[name], ...operations };
  }
  return merged as Criteria;
}

/** A condition is complete when it names a field, an operator and a value. */
export function isComplete(condition: Condition): boolean {
  const { value } = condition;
  return (
    condition.field !== '' &&
    condition.op !== '' &&
    !(typeof value === 'string' && value.trim() === '') &&
    !(Array.isArray(value) && value.length === 0)
  );
}

/** The query pairs of an `_aggregate` read: the filters, `groupBy`, then `sumOf` when it names any. */
export function aggregatePairs(filter: Criteria, groupBy: string, sumOf: readonly string[]): QueryPair[] {
  return [
    ...query({ filter }),
    ['groupBy', groupBy],
    ...(sumOf.length === 0 ? [] : [['sumOf', sumOf.join(',')] as const]),
  ];
}

/** A group's key of `field` as the list compares it with a record's value. */
export function groupKey(value: unknown): string | null {
  return value === null || value === undefined
    ? null
    : typeof value === 'object'
      ? JSON.stringify(value)
      : String(value);
}
