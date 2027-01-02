/**
 * The one filter editor (kn-dev spec p8/45 R10): conditions, each a field, a comparison the field is served
 * with and a value, in groups of all or any where its owner has them. It draws a filter and says what the
 * person did to it; what that means is its owner's.
 */
import { Button, Checkbox, Combobox, type ComboboxOption, Field, Icon, Label, NativeSelect, useT } from '@kn/ui';
import { type ReactNode, useId } from 'react';
import { FieldSelect } from '../list/FieldSelect.tsx';
import {
  type FilterCondition,
  type FilterEdit,
  type FilterField,
  type FilterPath,
  type FilterTree,
  fieldOf,
  isCondition,
  type Mode,
  modeOf,
  partsOf,
  roomFor,
} from './model.ts';
import { ConditionValue } from './Value.tsx';

/** The ids of its parts; a row's are told its place in its group. */
export interface FilterTestIds {
  readonly root: string;
  readonly add: string;
  readonly row: (place: number) => string;
  readonly field?: (place: number) => string;
  readonly remove?: (place: number) => string;
  readonly operator?: string;
  readonly value?: string;
  /** How a value is given: written out, today, whoever reads. */
  readonly stand?: string;
  readonly days?: string;
  readonly addGroup?: string;
  readonly mode?: string;
  readonly ask?: string;
}

/** An owner whose reader can be asked for a value (spec p11/04 R16). */
export interface FilterAsks {
  /** What the reader is asked, where the condition's value is theirs. */
  readonly askedOf: (condition: FilterCondition) => string | undefined;
  readonly mayAsk: (condition: FilterCondition, field: FilterField) => boolean;
}

export interface FilterEditorProps {
  readonly label: string;
  readonly fields: readonly FilterField[];
  readonly filter: FilterTree | undefined;
  /** `whole` is a step of its own; typing joins what was typed before. */
  readonly onEdit: (edit: FilterEdit, whole: boolean) => void;
  /** A comparison in its owner's words. */
  readonly operatorLabel: (op: string, field: FilterField) => string;
  /** All or any, and groups inside groups; else one flat list whose rows choose their field. */
  readonly groups?: boolean | undefined;
  readonly asks?: FilterAsks | undefined;
  /** Setup's stored bindings, such as `{"$state": "stage"}`, may be written. */
  readonly bindings?: boolean | undefined;
  /** Setup sees the fields' stored names. */
  readonly names?: boolean | undefined;
  readonly testIds: FilterTestIds;
}

export function FilterEditor(props: FilterEditorProps): ReactNode {
  return (
    <div data-testid={props.testIds.root} className="flex min-w-0 flex-col gap-3">
      <Group {...props} part={props.filter} path={[]} />
    </div>
  );
}

interface GroupProps extends FilterEditorProps {
  readonly part: FilterTree | undefined;
  readonly path: FilterPath;
}

function Group({ part, path, ...editor }: GroupProps): ReactNode {
  const t = useT();
  const { filter, groups = false, onEdit, testIds, label } = editor;
  const parts = partsOf(part);
  const offered = editor.fields.filter(({ operators }) => operators.length > 0);
  const [first] = offered;
  return (
    <fieldset
      className={
        path.length === 0
          ? 'm-0 flex min-w-0 flex-col gap-3 border-0 p-0'
          : 'm-0 flex min-w-0 flex-col gap-3 rounded-md border border-border p-2'
      }
    >
      <legend className="sr-only">{path.length === 0 ? label : t('blocks.filterBuilder.group')}</legend>
      {groups && (parts.length > 1 || path.length > 0) ? (
        <div className="flex items-center gap-1">
          <NativeSelect
            aria-label={t('blocks.filterBuilder.mode')}
            testId={testIds.mode}
            value={part === undefined ? 'all' : modeOf(part)}
            onChange={(event) => onEdit({ kind: 'mode', path, mode: event.target.value as Mode }, true)}
          >
            <option value="all">{t('blocks.filterBuilder.all')}</option>
            <option value="any">{t('blocks.filterBuilder.any')}</option>
          </NativeSelect>
          {path.length === 0 ? null : (
            <Button
              size="icon"
              variant="ghost"
              aria-label={t('blocks.filterBuilder.removeGroup')}
              onClick={() => onEdit({ kind: 'remove', path }, true)}
            >
              <Icon name="x" />
            </Button>
          )}
        </div>
      ) : null}
      {parts.map((one, index) =>
        isCondition(one) ? (
          // biome-ignore lint/suspicious/noArrayIndexKey: a condition has no name of its own; its place is its identity.
          <ConditionRow key={index} {...editor} offered={offered} condition={one} path={[...path, index]} />
        ) : (
          // biome-ignore lint/suspicious/noArrayIndexKey: as above.
          <Group key={index} {...editor} part={one} path={[...path, index]} />
        ),
      )}
      {!groups ? (
        <Button
          variant="secondary"
          size="sm"
          className="self-start"
          testId={testIds.add}
          disabled={first === undefined || !roomFor(filter, 'condition', path)}
          onClick={() => onEdit({ kind: 'add', path }, true)}
        >
          <Icon name="plus" />
          {t('blocks.filterBuilder.add')}
        </Button>
      ) : roomFor(filter, 'condition', path) ? (
        <AddCondition
          key={parts.length}
          offered={offered}
          testId={testIds.add}
          onAdd={(field) => onEdit({ kind: 'add', path, field }, true)}
        />
      ) : null}
      {groups && parts.length > 0 && first !== undefined && roomFor(filter, 'group', path) ? (
        <Button
          size="sm"
          variant="ghost"
          className="self-start"
          testId={testIds.addGroup}
          onClick={() => onEdit({ kind: 'group', path, field: first }, true)}
        >
          {t('blocks.filterBuilder.addGroup')}
        </Button>
      ) : null}
    </fieldset>
  );
}

/** Fields found by their name: choosing one adds a condition on it. */
function AddCondition({
  offered,
  testId,
  onAdd,
}: {
  readonly offered: readonly FilterField[];
  readonly testId: string;
  readonly onAdd: (field: FilterField) => void;
}): ReactNode {
  const t = useT();
  const id = useId();
  const find = async (query: string): Promise<readonly ComboboxOption[]> => {
    const wanted = query.trim().toLocaleLowerCase();
    return offered
      .filter(({ label, path }) => wanted === '' || `${label} ${path}`.toLocaleLowerCase().includes(wanted))
      .slice(0, 50)
      .map(({ path: value, label }) => ({ value, label }));
  };
  return (
    <Field id={id} label={t('blocks.filterBuilder.addCondition')} labelHidden>
      {(aria) => (
        <Combobox
          {...aria}
          testId={testId}
          value={null}
          debounceMs={0}
          search={find}
          placeholder={t('blocks.filterBuilder.addCondition')}
          onChange={(value) => {
            const field = offered.find(({ path }) => path === value);
            if (field !== undefined) onAdd(field);
          }}
        />
      )}
    </Field>
  );
}

interface RowProps extends FilterEditorProps {
  readonly offered: readonly FilterField[];
  readonly condition: FilterCondition;
  readonly path: FilterPath;
}

function ConditionRow({
  condition,
  path,
  fields,
  offered,
  groups = false,
  asks,
  bindings = false,
  names,
  operatorLabel,
  onEdit,
  testIds,
}: RowProps): ReactNode {
  const t = useT();
  const id = useId();
  const place = path.at(-1) ?? 0;
  const field = fieldOf(fields, condition.field);
  const name = field?.label ?? condition.field;
  const { op } = condition;
  // A stored comparison the field is not served with stays, and can be changed for one it is (R13).
  const served = field?.operators ?? [];
  const operators = op === '' || served.includes(op) ? served : [op, ...served];
  const asked = asks?.askedOf(condition);
  const options = fieldOptions(offered);
  const operator = (
    <Field
      id={`${id}-op`}
      label={groups ? t('blocks.filterBuilder.operatorOf', { name }) : t('blocks.filterBuilder.operator')}
      labelHidden={groups}
    >
      {(aria) => (
        <NativeSelect
          {...aria}
          testId={testIds.operator}
          value={op}
          disabled={served.length === 0}
          onChange={(event) => {
            if (field !== undefined) onEdit({ kind: 'operator', path, field, op: event.target.value }, true);
          }}
        >
          {op === '' ? <option value="" /> : null}
          {operators.map((one) => (
            <option key={one} value={one}>
              {field === undefined ? one : operatorLabel(one, field)}
            </option>
          ))}
        </NativeSelect>
      )}
    </Field>
  );
  const value =
    asked === undefined ? (
      <ConditionValue
        id={id}
        condition={condition}
        field={served.includes(op) ? field : undefined}
        named={groups}
        name={name}
        bindings={bindings}
        testIds={testIds}
        onChange={(next, whole, under) => onEdit({ kind: 'value', path, value: next, op: under }, whole)}
      />
    ) : (
      <p className="m-0 text-muted-fg text-sm">{t('blocks.filterBuilder.asked', { name: asked })}</p>
    );
  const remove = (
    <Button
      size="icon"
      variant="ghost"
      testId={testIds.remove?.(place)}
      aria-label={
        groups
          ? t('blocks.filterBuilder.removeCondition', { name })
          : t('blocks.filterBuilder.remove', { index: place + 1 })
      }
      onClick={() => onEdit({ kind: 'remove', path }, true)}
    >
      <Icon name="x" />
    </Button>
  );
  if (!groups) {
    return (
      // biome-ignore lint/a11y/useSemanticElements: a group of one condition's controls
      <div data-testid={testIds.row(place)} role="group" className="flex flex-wrap items-end gap-2">
        <Field id={`${id}-field`} label={t('blocks.filterBuilder.field')}>
          {(aria) => (
            <FieldSelect
              id={aria.id}
              label={t('blocks.filterBuilder.field')}
              options={options}
              value={condition.field}
              onChange={(chosen) => {
                const next = offered.find((one) => one.path === chosen);
                if (next !== undefined) onEdit({ kind: 'field', path, field: next }, true);
              }}
              names={names}
              testId={testIds.field?.(place) ?? ''}
            />
          )}
        </Field>
        {operator}
        {value}
        {remove}
      </div>
    );
  }
  return (
    <fieldset
      data-testid={testIds.row(place)}
      data-field={condition.field}
      className="m-0 flex min-w-0 flex-col gap-2 rounded-md border border-border p-2"
    >
      <legend className="sr-only">{name}</legend>
      <div className="flex items-center justify-between gap-2">
        <span className="truncate font-medium text-sm">{name}</span>
        {remove}
      </div>
      {operator}
      {value}
      {field !== undefined && (asked !== undefined || asks?.mayAsk(condition, field) === true) ? (
        <div className="flex items-center gap-2">
          <Checkbox
            id={`${id}-ask`}
            testId={testIds.ask}
            checked={asked !== undefined}
            onCheckedChange={(on) => onEdit({ kind: 'ask', path, field, on: on === true }, true)}
          />
          <Label htmlFor={`${id}-ask`}>{t('blocks.filterBuilder.ask')}</Label>
        </div>
      ) : null}
    </fieldset>
  );
}

const fieldOptions = (offered: readonly FilterField[]) =>
  offered.map(({ path, label, dataType }) => ({ value: path, label, type: dataType }));
