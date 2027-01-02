import type { CollectionSchemaField } from '@kn/sdk';
import { useCollectionDefinition } from '@kn/sdk/react';
import { useT } from '@kn/ui';
import { type ReactNode, useEffect, useRef, useState } from 'react';
import { useBlocks } from '../context.tsx';
import { fieldLabel, isQueryable, readableFields } from '../fields.ts';
import { FilterEditor, type FilterTestIds } from '../filter/FilterEditor.tsx';
import {
  conditionPath,
  edited,
  type FilterCondition,
  type FilterEdit,
  type FilterField,
  isCondition,
  isUnfinished,
  listOf,
  PLAIN,
  partsOf,
  storedText,
  takesList,
} from '../filter/model.ts';
import { useRenderers } from '../hooks.ts';
import { fieldKind, isTagged, type RelativeValue } from '../relative.ts';
import { operatorsOf, takesList as takesMany } from './query.ts';
import type { Condition } from './state.ts';

export interface FilterBuilderProps {
  /** The collection whose fields the conditions name. */
  readonly collection: string;
  /** The conditions, all ANDed; only complete ones. */
  readonly value?: readonly Condition[] | undefined;
  /** The complete conditions after a change; a row still being written is left out. */
  readonly onChange?: ((value: Condition[]) => void) | undefined;
  /** Shows the fields' stored names too, and takes stored bindings, for setup (kn-dev spec p8/40 R35). */
  readonly names?: boolean | undefined;
  readonly testId?: string | undefined;
}

const NUMERIC = new Set(['integer', 'number', 'percent']);
const NO_CONDITIONS: readonly Condition[] = [];

/** The ids of a list's rows, which both of its builders have. */
const testIdsOf = (root: string): FilterTestIds => ({
  root,
  add: 'filter-add',
  row: (place) => `filter-row-${place}`,
  field: (place) => `filter-field-${place}`,
  remove: (place) => `filter-remove-${place}`,
  stand: 'filter-relative-mode',
  days: 'filter-relative-days',
});

function same(a: readonly Condition[], b: readonly Condition[]): boolean {
  return JSON.stringify(a) === JSON.stringify(b);
}

const conditionsOf = (rows: readonly FilterCondition[], edit: FilterEdit): readonly FilterCondition[] =>
  partsOf(edited(rows.length === 0 ? undefined : { all: rows }, edit, PLAIN)).filter(isCondition);

/** A condition as a list keeps it: a list operator's operand is a list of strings. */
const listed = (condition: FilterCondition): Condition =>
  (Array.isArray(condition.value) ? { ...condition, value: condition.value.map(String) } : condition) as Condition;

/** A served field as the editor knows it, and the renderer's name of what it holds. */
function filterField(field: CollectionSchemaField, renderer: string): FilterField {
  const kind = fieldKind(field.type, field.reference?.target);
  const options = (field.picklist?.values ?? []).filter((option) => option.active !== false);
  return {
    path: field.name,
    label: fieldLabel(field),
    dataType: field.type,
    operators: operatorsOf(field),
    type:
      renderer === 'checkbox'
        ? 'boolean'
        : NUMERIC.has(renderer)
          ? 'number'
          : kind === 'date' || kind === 'datetime'
            ? kind
            : options.length > 0
              ? 'picklist'
              : field.reference?.target
                ? 'reference'
                : 'text',
    many: takesMany(field, 'eq'),
    options: options.map((option) => ({ value: option.value, label: option.label ?? option.value })),
    target: field.reference?.target ?? undefined,
    // `{"$user": "orgNode"}` is stored metadata's (kn-dev spec p9/13 R5), not one a user picks here.
    reader: kind === 'user' ? 'id' : undefined,
  };
}

/**
 * The list's filter builder (spec p2/28 → Filter builder): the one filter editor (kn-dev spec p8/45 R10)
 * used flat, all rows ANDed. Operators come from the field's type in the catalog.
 */
export function FilterBuilder({
  collection,
  value = NO_CONDITIONS,
  onChange,
  names,
  testId = 'filter-builder',
}: FilterBuilderProps): ReactNode {
  const t = useT();
  const schema = useCollectionDefinition(collection);
  const { permissions } = useBlocks();
  const { rendererOf } = useRenderers();
  const fields =
    schema.data === undefined
      ? []
      : readableFields(schema.data, permissions)
          .filter((field) => isQueryable(field))
          .map((field) => filterField(field, rendererOf(field)));
  const [rows, setRows] = useState<readonly FilterCondition[]>(value);
  const emitted = useRef<readonly Condition[]>(value);
  // The last value from outside, by content: a parent may hand an equal value as a new array on
  // every render, and while its debounce runs that value lags what the rows emitted. Only a value
  // that changed replaces the rows (gate run 46718814366).
  const seen = useRef<readonly Condition[]>(value);
  // A row nobody changed is the stored condition itself: it stays, whatever it holds (spec p8/40 R8).
  const stored = useRef<ReadonlySet<FilterCondition>>(new Set(value));

  // A new value from outside (another view, a link) replaces the rows.
  useEffect(() => {
    if (same(value, seen.current)) {
      return;
    }
    seen.current = value;
    if (!same(value, emitted.current)) {
      emitted.current = value;
      stored.current = new Set(value);
      setRows(value);
    }
  }, [value]);

  function onEdit(edit: FilterEdit): void {
    const next = conditionsOf(rows, edit);
    setRows(next);
    const conditions = next
      .filter((row) => stored.current.has(row) || !isUnfinished(row))
      .map((row) => (stored.current.has(row) ? (row as Condition) : listed(row)));
    if (!same(conditions, emitted.current)) {
      emitted.current = conditions;
      onChange?.(conditions);
    }
  }

  return (
    <FilterEditor
      label={t('blocks.filterBuilder.label')}
      fields={fields}
      filter={{ all: rows }}
      onEdit={onEdit}
      operatorLabel={(op) => t(`blocks.filterBuilder.op.${op}`)}
      bindings={names}
      names={names}
      testIds={testIdsOf(testId)}
    />
  );
}

/** A field a record list model's builder offers, with its operators' labels. */
export interface FilterFieldOption {
  readonly value: string;
  readonly label: string;
  /** Its `field-types` key, where the caller knows it. */
  readonly type?: string | undefined;
  readonly operators: ReadonlyArray<{ readonly value: string; readonly label: string }>;
  /** A checkbox: the value is Yes or No. */
  readonly boolean: boolean;
  /** A picklist's active values. */
  readonly options: ReadonlyArray<{ readonly value: unknown; readonly label: unknown }>;
  /**
   * The relative value it takes besides a literal (kn-dev spec p8/18 Q1): `date` and `datetime`
   * today plus or minus days, `user` Me. Absent when it takes none.
   */
  readonly relative?: 'date' | 'datetime' | 'user' | undefined;
}

/** One row being written. */
export interface FilterRowState {
  readonly key: number;
  readonly field: string;
  readonly op: string;
  readonly text: string;
  /** The row's relative value; while it is set, the condition sends it and `text` is not used. */
  readonly relative?: unknown;
}

export interface FilterBuilderPanelProps {
  readonly label: string;
  readonly fields: readonly FilterFieldOption[];
  readonly rows: readonly FilterRowState[];
  readonly onAdd: () => void;
  readonly onRemove: (key: number) => void;
  readonly onField: (key: number, field: string) => void;
  readonly onOperator: (key: number, op: string) => void;
  readonly onText: (key: number, text: string) => void;
  /** A relative value for the row, or null to go back to its text (kn-dev spec p8/18 Q1). */
  readonly onRelative: (key: number, value: RelativeValue | null) => void;
}

const offeredField = (field: FilterFieldOption): FilterField => ({
  path: field.value,
  label: field.label,
  dataType: field.type,
  operators: field.operators.map(({ value }) => value),
  type: field.boolean
    ? 'boolean'
    : field.relative === 'date' || field.relative === 'datetime'
      ? field.relative
      : field.relative === 'user'
        ? 'reference'
        : field.options.length > 0
          ? 'picklist'
          : 'text',
  options: field.options.map(({ value, label }) => ({ value: String(value), label: String(label ?? value) })),
  ...(field.relative === 'user' ? { target: 'users', reader: 'id' as const } : {}),
});

/** A model's row, whose value is text, as the condition it says. */
function rowCondition(row: FilterRowState, fields: readonly FilterField[]): FilterCondition {
  const field = fields.find(({ path }) => path === row.field);
  if (field === undefined || isTagged(row.relative)) {
    return { field: row.field, op: row.op, value: isTagged(row.relative) ? row.relative : row.text };
  }
  return {
    field: conditionPath(field, row.op),
    op: row.op,
    value: takesList(field, row.op) ? listOf(field, row.text) : row.text,
  };
}

/** The editor over a record list model (kn-dev spec p8/45 R10): the shared core keeps the rows and decides. */
export function FilterBuilderPanel({
  label,
  fields,
  rows,
  onAdd,
  onRemove,
  onField,
  onOperator,
  onText,
  onRelative,
}: FilterBuilderPanelProps): ReactNode {
  const offered = fields.map(offeredField);
  function onEdit(edit: FilterEdit): void {
    const row = rows[edit.path[0] ?? -1];
    if (edit.kind === 'add') onAdd();
    else if (row === undefined) return;
    else if (edit.kind === 'remove') onRemove(row.key);
    else if (edit.kind === 'field') onField(row.key, edit.field.path);
    else if (edit.kind === 'operator') onOperator(row.key, edit.op);
    else if (edit.kind === 'value') onValue(row, edit.value, edit.op);
  }
  function onValue(row: FilterRowState, value: unknown, op: string | undefined): void {
    if (op !== undefined) onOperator(row.key, op);
    if (isTagged(value)) {
      onRelative(row.key, value as RelativeValue);
      return;
    }
    if (isTagged(row.relative)) onRelative(row.key, null);
    const text = storedText(value);
    if (text !== row.text) onText(row.key, text);
  }
  return (
    <FilterEditor
      label={label}
      fields={offered}
      filter={{ all: rows.map((row) => rowCondition(row, offered)) }}
      onEdit={onEdit}
      operatorLabel={(op, { path }) =>
        fields.find(({ value }) => value === path)?.operators.find(({ value }) => value === op)?.label ?? op
      }
      testIds={testIdsOf('filter-builder')}
    />
  );
}
