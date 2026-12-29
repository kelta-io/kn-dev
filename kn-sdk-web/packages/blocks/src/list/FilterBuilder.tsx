import type { CollectionSchemaField } from '@kn/sdk';
import { useCollectionDefinition } from '@kn/sdk/react';
import { Button, Icon, Input, Label, NativeSelect, useT } from '@kn/ui';
import { type ReactNode, useEffect, useId, useRef, useState } from 'react';
import { useBlocks } from '../context.tsx';
import { fieldLabel, isQueryable, readableFields } from '../fields.ts';
import { useRenderers } from '../hooks.ts';
import { daysOf, fieldKind, isTagged, parse, type RelativeValue, takesRelative, todayPlus } from '../relative.ts';
import { FieldSelect } from './FieldSelect.tsx';
import { isComplete, operatorsOf, takesList } from './query.ts';
import type { Condition } from './state.ts';

export interface FilterBuilderProps {
  /** The collection whose fields the conditions name. */
  readonly collection: string;
  /** The conditions, all ANDed; only complete ones. */
  readonly value?: readonly Condition[] | undefined;
  /** The complete conditions after a change; a row still being written is left out. */
  readonly onChange?: ((value: Condition[]) => void) | undefined;
  /** Shows the fields' stored names too, for setup (kn-dev spec p8/40 R35); default false. */
  readonly names?: boolean | undefined;
  readonly testId?: string | undefined;
}

interface Row {
  readonly key: number;
  readonly field: string;
  readonly op: string;
  readonly text: string;
  /** A relative value in place of `text` (kn-dev spec p8/18 Q1). */
  readonly relative?: RelativeValue | undefined;
  /** The stored condition until the person changes the row: one the builder cannot write stays (p8/40 R8). */
  readonly stored?: Condition | undefined;
}

const NUMERIC = new Set(['integer', 'number', 'percent']);
const NO_CONDITIONS: readonly Condition[] = [];

function textOf(condition: Condition): string {
  if (isTagged(condition.value)) {
    return '';
  }
  if (typeof condition.value === 'object' && condition.value !== null && !Array.isArray(condition.value)) {
    // Setup's stored filters may hold a binding.
    return JSON.stringify(condition.value);
  }
  return Array.isArray(condition.value) ? condition.value.join(', ') : String(condition.value ?? '');
}

/** Setup may write a binding, `{"$state": …}`, for a value: a view's data source reads it. */
function bindingOf(text: string): object | undefined {
  if (!text.startsWith('{')) return undefined;
  try {
    return JSON.parse(text) as object;
  } catch {
    return undefined;
  }
}

/** The relative value a field takes besides a literal, if any (kn-dev spec p8/18 R11, Q1). */
export function relativeOf(field: CollectionSchemaField): 'date' | 'datetime' | 'user' | undefined {
  const kind = fieldKind(field.type, field.reference?.target);
  // The builder offers "me", today and now; `{"$user": "orgNode"}` is stored metadata's
  // (kn-dev spec p9/13 R5), not a chip a user picks.
  return kind === 'date' || kind === 'datetime' || kind === 'user' ? kind : undefined;
}

type Translate = (key: string, values?: Readonly<Record<string, string | number>>) => string;

/** A relative value in words, for a chip: "Me", "today", "today + 14 d", "now -PT6H". */
export function relativeText(value: unknown, t: Translate): string {
  const token = parse(value);
  if (token === null) {
    return JSON.stringify(value);
  }
  if (token.kind === 'user') {
    return t('blocks.filterBuilder.relative.me');
  }
  const days = daysOf(value);
  if (days !== null) {
    if (days === 0) return t('blocks.filterBuilder.relative.todayText');
    return days > 0
      ? t('blocks.filterBuilder.relative.after', { days })
      : t('blocks.filterBuilder.relative.before', { days: -days });
  }
  const base = t(
    token.kind === 'today' ? 'blocks.filterBuilder.relative.todayText' : 'blocks.filterBuilder.relative.nowText',
  );
  const duration = Object.values(value as Readonly<Record<string, string>>)[0] ?? '';
  return t('blocks.filterBuilder.relative.duration', { base, duration });
}

function same(a: readonly Condition[], b: readonly Condition[]): boolean {
  return JSON.stringify(a) === JSON.stringify(b);
}

/**
 * The list's filter builder (spec p2/28 → Filter builder): rows of field, operator and value, all
 * ANDed. Operators come from the field's type in the catalog. Test ids: `filter-builder`,
 * `filter-add`, `filter-row-<i>`, `filter-remove-<i>`.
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
      : readableFields(schema.data, permissions).filter((field) => isQueryable(field) && operatorsOf(field).length > 0);
  const next = useRef(0);
  const toRows = (conditions: readonly Condition[]): Row[] =>
    conditions.map((condition) => {
      next.current += 1;
      return {
        key: next.current,
        field: condition.field,
        op: condition.op,
        text: textOf(condition),
        relative: isTagged(condition.value) ? (condition.value as RelativeValue) : undefined,
        stored: condition,
      };
    });
  const [rows, setRows] = useState<Row[]>(() => toRows(value));
  const emitted = useRef<readonly Condition[]>(value);
  // The last value from outside, by content: a parent may hand an equal value as a new array on
  // every render, and while its debounce runs that value lags what the rows emitted. Only a value
  // that changed replaces the rows (gate run 46718814366).
  const seen = useRef<readonly Condition[]>(value);

  // A new value from outside (another view, a link) replaces the rows.
  // biome-ignore lint/correctness/useExhaustiveDependencies: toRows only numbers the rows
  useEffect(() => {
    if (same(value, seen.current)) {
      return;
    }
    seen.current = value;
    if (!same(value, emitted.current)) {
      emitted.current = value;
      setRows(toRows(value));
    }
  }, [value]);

  function conditionOf(row: Row): Condition | null {
    if (row.stored !== undefined) return row.stored;
    const field = fields.find((candidate) => candidate.name === row.field);
    if (field === undefined || row.op === '') {
      return null;
    }
    if (row.relative !== undefined) {
      return takesRelative(relativeOf(field), row.op) ? { field: field.name, op: row.op, value: row.relative } : null;
    }
    const text = row.text.trim();
    let operand: Condition['value'] = text;
    const bound = names === true ? bindingOf(text) : undefined;
    if (bound !== undefined) {
      operand = bound as Condition['value'];
    } else if (takesList(field, row.op)) {
      operand = text
        .split(',')
        .map((item) => item.trim())
        .filter(Boolean);
    } else if (row.op === 'isnull' || rendererOf(field) === 'checkbox') {
      operand = text === 'true' ? true : text === 'false' ? false : text;
    } else if (NUMERIC.has(rendererOf(field)) && text !== '' && Number.isFinite(Number(text))) {
      operand = Number(text);
    }
    const condition = { field: field.name, op: row.op, value: operand };
    return isComplete(condition) ? condition : null;
  }

  function update(nextRows: Row[]): void {
    setRows(nextRows);
    const conditions = nextRows.flatMap((row) => {
      const condition = conditionOf(row);
      return condition === null ? [] : [condition];
    });
    if (!same(conditions, emitted.current)) {
      emitted.current = conditions;
      onChange?.(conditions);
    }
  }

  function defaultOperator(field: CollectionSchemaField | undefined): string {
    if (field === undefined) return '';
    const operators = operatorsOf(field);
    return operators.includes('eq') ? 'eq' : (operators[0] ?? '');
  }

  const panelFields: FilterFieldOption[] = fields.map((field) => ({
    value: field.name,
    label: fieldLabel(field),
    type: field.type,
    operators: operatorsOf(field).map((op) => ({ value: op, label: t(`blocks.filterBuilder.op.${op}`) })),
    boolean: rendererOf(field) === 'checkbox',
    options: (field.picklist?.values ?? [])
      .filter((option) => option.active !== false)
      .map((option) => ({ value: option.value, label: option.label ?? option.value })),
    relative: relativeOf(field),
  }));
  const set = (key: number, change: (row: Row) => Row): void =>
    update(rows.map((item) => (item.key === key ? { ...change(item), stored: undefined } : item)));

  return (
    <FilterBuilderPanel
      testId={testId}
      label={t('blocks.filterBuilder.label')}
      fields={panelFields}
      rows={rows}
      names={names}
      onAdd={() => {
        next.current += 1;
        update([...rows, { key: next.current, field: '', op: '', text: '' }]);
      }}
      onRemove={(key) => update(rows.filter((item) => item.key !== key))}
      onField={(key, name) => {
        const field = fields.find((candidate) => candidate.name === name);
        set(key, (item) => ({ ...item, field: name, op: defaultOperator(field), relative: undefined }));
      }}
      onOperator={(key, op) =>
        set(key, (item) => {
          const field = fields.find((candidate) => candidate.name === item.field);
          const keep = field !== undefined && takesRelative(relativeOf(field), op);
          return { ...item, op, relative: keep ? item.relative : undefined };
        })
      }
      onText={(key, text) => set(key, (item) => ({ ...item, text }))}
      onRelative={(key, relative) => set(key, (item) => ({ ...item, relative: relative ?? undefined }))}
    />
  );
}

/** A field the builder offers, with its operators' labels (`FilterBuilder`'s, or a record list model's). */
export interface FilterFieldOption {
  readonly value: string;
  readonly label: string;
  /** Its `field-types` key, where the caller knows it. */
  readonly type?: string | undefined;
  readonly operators: ReadonlyArray<{ readonly value: string; readonly label: string }>;
  /** A checkbox: the value is Yes or No. */
  readonly boolean: boolean;
  /** A picklist's active values, suggested for the value. */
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
  readonly onRelative?: ((key: number, value: RelativeValue | null) => void) | undefined;
  readonly names?: boolean | undefined;
  readonly testId?: string | undefined;
}

/** The builder's rows, drawn from its fields and rows; it decides nothing. */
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
  names,
  testId = 'filter-builder',
}: FilterBuilderPanelProps): ReactNode {
  const t = useT();
  return (
    <fieldset data-testid={testId} className="flex min-w-0 flex-col gap-2 border-0 p-0">
      <legend className="sr-only">{label}</legend>
      {rows.map((row, index) => {
        const field = fields.find((candidate) => candidate.value === row.field);
        return (
          <FilterRow
            key={row.key}
            index={index}
            row={row}
            fields={fields}
            names={names}
            booleanValue={row.op === 'isnull' || field?.boolean === true}
            onField={(name) => onField(row.key, name)}
            onOperator={(op) => onOperator(row.key, op)}
            onText={(text) => onText(row.key, text)}
            onRelative={onRelative === undefined ? undefined : (value) => onRelative(row.key, value)}
            onRemove={() => onRemove(row.key)}
          />
        );
      })}
      <div>
        <Button variant="secondary" size="sm" testId="filter-add" disabled={fields.length === 0} onClick={onAdd}>
          <Icon name="plus" />
          {t('blocks.filterBuilder.add')}
        </Button>
      </div>
    </fieldset>
  );
}

interface FilterRowProps {
  readonly index: number;
  readonly row: FilterRowState;
  readonly fields: readonly FilterFieldOption[];
  readonly names?: boolean | undefined;
  readonly booleanValue: boolean;
  readonly onField: (name: string) => void;
  readonly onOperator: (op: string) => void;
  readonly onText: (text: string) => void;
  readonly onRelative?: ((value: RelativeValue | null) => void) | undefined;
  readonly onRemove: () => void;
}

function FilterRow({
  index,
  row,
  fields,
  names,
  booleanValue,
  onField,
  onOperator,
  onText,
  onRelative,
  onRemove,
}: FilterRowProps): ReactNode {
  const t = useT();
  const id = useId();
  const field = fields.find((candidate) => candidate.value === row.field);
  const options = field?.options ?? [];
  const relativeKind = onRelative !== undefined && takesRelative(field?.relative, row.op) ? field?.relative : undefined;
  const relative = relativeKind === undefined || !isTagged(row.relative) ? undefined : row.relative;
  return (
    // biome-ignore lint/a11y/useSemanticElements: a group of one condition's three controls
    <div data-testid={`filter-row-${index}`} role="group" className="flex flex-wrap items-end gap-2">
      <div className="flex flex-col gap-1.5">
        <Label htmlFor={`${id}-field`}>{t('blocks.filterBuilder.field')}</Label>
        <FieldSelect
          id={`${id}-field`}
          label={t('blocks.filterBuilder.field')}
          options={fields}
          value={row.field}
          onChange={onField}
          names={names}
          testId={`filter-field-${index}`}
        />
      </div>
      <div className="flex flex-col gap-1.5">
        <Label htmlFor={`${id}-op`}>{t('blocks.filterBuilder.operator')}</Label>
        <NativeSelect
          id={`${id}-op`}
          value={row.op}
          disabled={field === undefined}
          onChange={(event) => onOperator(event.target.value)}
        >
          {field === undefined ? <option value={row.op}>{row.op}</option> : null}
          {(field?.operators ?? []).map((op) => (
            <option key={op.value} value={op.value}>
              {op.label}
            </option>
          ))}
        </NativeSelect>
      </div>
      {relativeKind === undefined || onRelative === undefined ? null : (
        <RelativeMode id={id} kind={relativeKind} value={relative} onChange={onRelative} />
      )}
      {relative !== undefined ? null : (
        <div className="flex flex-col gap-1.5">
          <Label htmlFor={`${id}-value`}>{t('blocks.filterBuilder.value')}</Label>
          {booleanValue ? (
            <NativeSelect id={`${id}-value`} value={row.text} onChange={(event) => onText(event.target.value)}>
              <option value="" />
              <option value="true">{t('blocks.filterBuilder.true')}</option>
              <option value="false">{t('blocks.filterBuilder.false')}</option>
            </NativeSelect>
          ) : (
            <>
              <Input
                id={`${id}-value`}
                value={row.text}
                disabled={field === undefined}
                list={options.length === 0 ? undefined : `${id}-options`}
                onChange={(event) => onText(event.target.value)}
              />
              {options.length === 0 ? null : (
                <datalist id={`${id}-options`}>
                  {options.map((option) => (
                    <option key={String(option.value)} value={String(option.value)}>
                      {String(option.label ?? option.value)}
                    </option>
                  ))}
                </datalist>
              )}
            </>
          )}
        </div>
      )}
      <Button
        variant="ghost"
        size="icon"
        testId={`filter-remove-${index}`}
        aria-label={t('blocks.filterBuilder.remove', { index: index + 1 })}
        onClick={onRemove}
      >
        <Icon name="x" />
      </Button>
    </div>
  );
}

/**
 * A row's relative mode (kn-dev spec p8/18 Q1): on a date field, today plus or minus a number of
 * days (`{"$today": "P<n>D"}`); on a lookup to users, Me (`{"$user": "id"}`). People never type a
 * duration. Test ids: `filter-relative-mode`, `filter-relative-days`.
 */
function RelativeMode({
  id,
  kind,
  value,
  onChange,
}: {
  readonly id: string;
  readonly kind: 'date' | 'datetime' | 'user';
  readonly value: unknown;
  readonly onChange: (value: RelativeValue | null) => void;
}): ReactNode {
  const t = useT();
  const mode = value === undefined ? '' : kind === 'user' ? 'me' : 'today';
  const days = daysOf(value);
  const [draft, setDraft] = useState(days === null ? '' : String(days));
  // A value from outside (another view, the core's model) replaces the draft; typing does not.
  const shown = useRef(days);
  useEffect(() => {
    if (days !== shown.current) {
      shown.current = days;
      setDraft(days === null ? '' : String(days));
    }
  }, [days]);
  return (
    <>
      <div className="flex flex-col gap-1.5">
        <Label htmlFor={`${id}-relative`}>{t('blocks.filterBuilder.relative.mode')}</Label>
        <NativeSelect
          id={`${id}-relative`}
          testId="filter-relative-mode"
          value={mode}
          onChange={(event) => {
            const chosen = event.target.value;
            onChange(chosen === 'me' ? { $user: 'id' } : chosen === 'today' ? todayPlus(0) : null);
          }}
        >
          <option value="">{t('blocks.filterBuilder.relative.literal')}</option>
          {kind === 'user' ? (
            <option value="me">{t('blocks.filterBuilder.relative.me')}</option>
          ) : (
            <option value="today">{t('blocks.filterBuilder.relative.today')}</option>
          )}
        </NativeSelect>
      </div>
      {mode !== 'today' ? null : (
        <div className="flex flex-col gap-1.5">
          <Label htmlFor={`${id}-days`}>{t('blocks.filterBuilder.relative.days')}</Label>
          <Input
            id={`${id}-days`}
            testId="filter-relative-days"
            type="number"
            step={1}
            className="w-24"
            value={draft}
            onChange={(event) => {
              setDraft(event.target.value);
              const parsed = Number(event.target.value);
              if (event.target.value.trim() !== '' && Number.isInteger(parsed) && Math.abs(parsed) <= 36_500) {
                shown.current = parsed;
                onChange(todayPlus(parsed));
              }
            }}
          />
        </div>
      )}
    </>
  );
}
