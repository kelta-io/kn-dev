/** The value of a condition, by what its field and comparison take (kn-dev spec p8/45 R11, R13). */
import type { CollectionSchemaField } from '@kn/sdk';
import { useCollectionDefinition, useRecord } from '@kn/sdk/react';
import { Checkbox, Field, Icon, Input, Label, NativeSelect, useT } from '@kn/ui';
import { type ReactNode, useState } from 'react';
import { PRESETS } from '../date-range/model.ts';
import { FieldControl } from '../FieldControl.tsx';
import { displayValue } from '../fields.ts';
import { daysOf, isTagged, todayPlus } from '../relative.ts';
import type { FilterTestIds } from './FilterEditor.tsx';
import {
  controlFor,
  type FilterCondition,
  type FilterField,
  listOf,
  movedDay,
  type Stand,
  standing,
  standOf,
  standsFor,
  storedText,
  takesList,
} from './model.ts';
import { WholeNumber } from './WholeNumber.tsx';
import { relativeText } from './words.ts';

type Change = (value: unknown, whole: boolean, op?: string) => void;

interface ConditionValueProps {
  readonly id: string;
  readonly condition: FilterCondition;
  /** None: a field or a comparison that is not offered, so the value is only shown. */
  readonly field: FilterField | undefined;
  /** The labels name the field and are for assistive technology: the row shows its name. */
  readonly named: boolean;
  readonly name: string;
  readonly bindings: boolean;
  readonly testIds: FilterTestIds;
  readonly onChange: Change;
}

interface ValueProps extends Omit<ConditionValueProps, 'field' | 'named' | 'name' | 'bindings'> {
  readonly field: FilterField;
  readonly label: string;
  readonly labelHidden: boolean;
}

/** A hundred years either way, as far as a token reaches. */
const MOST_DAYS = 36_500;

export function ConditionValue({ field, named, name, bindings, ...row }: ConditionValueProps): ReactNode {
  const t = useT();
  const { id, condition, testIds, onChange } = row;
  const label = named ? t('blocks.filterBuilder.valueOf', { name }) : t('blocks.filterBuilder.value');
  if (field === undefined) {
    return <Kept id={id} label={label} labelHidden={named} value={condition.value} testId={testIds.value} />;
  }
  const stand = standOf(field, condition, bindings);
  const stands = standsFor(field, condition, bindings);
  return (
    <>
      {stands.length < 2 ? null : (
        <Field id={`${id}-stand`} label={t('blocks.filterBuilder.relative.mode')} labelHidden={named}>
          {(aria) => (
            <NativeSelect
              {...aria}
              testId={testIds.stand}
              value={stand === 'literal' ? '' : stand}
              onChange={(event) => {
                const next = standing(field, condition, (event.target.value || 'literal') as Stand);
                onChange(next.value, true, next.op);
              }}
            >
              {stands.map((one) => (
                <option key={one} value={one === 'literal' ? '' : one}>
                  {one === 'me'
                    ? t(`blocks.filterBuilder.reader.${field.reader ?? 'id'}`)
                    : t(`blocks.filterBuilder.relative.${one}`)}
                </option>
              ))}
            </NativeSelect>
          )}
        </Field>
      )}
      {stand === 'today' ? (
        <WholeNumber
          id={`${id}-days`}
          label={t('blocks.filterBuilder.relative.days')}
          testId={testIds.days}
          value={daysOf(condition.value) ?? 0}
          least={-MOST_DAYS}
          most={MOST_DAYS}
          onChange={(days) => onChange(todayPlus(days), false)}
        />
      ) : stand === 'binding' ? (
        <Binding {...row} field={field} label={label} labelHidden={named} />
      ) : stand === 'kept' ? (
        <Kept id={id} label={label} labelHidden={named} value={condition.value} testId={testIds.value} />
      ) : stand === 'literal' ? (
        <Literal {...row} field={field} label={label} labelHidden={named} />
      ) : null}
    </>
  );
}

/** What no control here writes, as it is stored. */
function Kept({
  id,
  label,
  labelHidden,
  value,
  testId,
}: {
  readonly id: string;
  readonly label: string;
  readonly labelHidden: boolean;
  readonly value: unknown;
  readonly testId: string | undefined;
}): ReactNode {
  const t = useT();
  return (
    <Field id={`${id}-value`} label={label} labelHidden={labelHidden}>
      {(aria) => (
        <Input
          {...aria}
          testId={testId}
          readOnly
          value={isTagged(value) ? relativeText(value, t) : storedText(value)}
        />
      )}
    </Field>
  );
}

function bindingIn(text: string): object | undefined {
  try {
    const found: unknown = JSON.parse(text);
    return typeof found === 'object' && found !== null && !Array.isArray(found) ? found : undefined;
  } catch {
    return undefined;
  }
}

/** A stored binding, such as `{"$state": "stage"}`, written as it is stored. */
function Binding({ id, condition, label, labelHidden, testIds, onChange }: ValueProps): ReactNode {
  const stored = JSON.stringify(condition.value);
  const [typed, setTyped] = useState<string | null>(null);
  const shown = typed !== null && JSON.stringify(bindingIn(typed) ?? condition.value) === stored ? typed : stored;
  return (
    <Field id={`${id}-value`} label={label} labelHidden={labelHidden}>
      {(aria) => (
        <Input
          {...aria}
          testId={testIds.value}
          aria-invalid={bindingIn(shown) === undefined ? true : undefined}
          value={shown}
          onChange={(event) => {
            setTyped(event.target.value);
            const binding = bindingIn(event.target.value);
            if (binding !== undefined) onChange(binding, false);
          }}
        />
      )}
    </Field>
  );
}

function Literal(props: ValueProps): ReactNode {
  const t = useT();
  const { id, condition, field, label, labelHidden, testIds, onChange } = props;
  const { value, op } = condition;
  const kind = controlFor(field, op);
  const many = takesList(field, op);
  if (kind === 'range') return <RangeValue {...props} />;
  if (kind === 'reference') return <ReferenceValue {...props} many={many} />;
  // A long list is not all in a card: what is not offered is typed.
  if (kind === 'option' && (field.options ?? []).length > 0) return <OptionValue {...props} many={many} />;
  if (many) return <ListValue {...props} />;
  const text = storedText(value);
  return (
    <Field id={`${id}-value`} label={label} labelHidden={labelHidden}>
      {(aria) =>
        kind === 'flag' || kind === 'boolean' ? (
          <NativeSelect
            {...aria}
            testId={testIds.value}
            value={text}
            onChange={(event) => onChange(event.target.value === 'true', true)}
          >
            {text === '' ? <option value="" /> : null}
            <option value="true">{t('blocks.filterBuilder.true')}</option>
            <option value="false">{t('blocks.filterBuilder.false')}</option>
          </NativeSelect>
        ) : kind === 'moment' ? (
          <Input
            {...aria}
            type="date"
            testId={testIds.value}
            value={text}
            onChange={(event) => onChange(event.target.value, true)}
          />
        ) : kind === 'number' ? (
          <Input
            {...aria}
            type="number"
            step="any"
            testId={testIds.value}
            value={text}
            onChange={(event) => onChange(event.target.value === '' ? '' : Number(event.target.value), false)}
          />
        ) : (
          <Input
            {...aria}
            testId={testIds.value}
            value={text}
            onChange={(event) => onChange(event.target.value, false)}
          />
        )
      }
    </Field>
  );
}

/** Several values typed with commas: the text stays as typed while it says the same list. */
function ListValue({ id, condition, field, label, labelHidden, testIds, onChange }: ValueProps): ReactNode {
  const [typed, setTyped] = useState('');
  const stored = storedText(condition.value);
  const shown = storedText(listOf(field, typed)) === stored ? typed : stored;
  return (
    <Field id={`${id}-value`} label={label} labelHidden={labelHidden}>
      {(aria) => (
        <Input
          {...aria}
          testId={testIds.value}
          value={shown}
          onChange={(event) => {
            setTyped(event.target.value);
            onChange(listOf(field, event.target.value), false);
          }}
        />
      )}
    </Field>
  );
}

const BETWEEN = 'between';
const dayOf = (value: unknown): string => (typeof value === 'string' ? value.slice(0, 10) : '');
const today = (): string => new Date().toISOString().slice(0, 10);

/** A period with a name moves with the day; two dates stay. */
function RangeValue({ id, condition, field, label, labelHidden, testIds, onChange }: ValueProps): ReactNode {
  const t = useT();
  const { preset, from, to } = (condition.value ?? {}) as { preset?: string; from?: string; to?: string };
  // A day without a time has no "last 6 hours".
  const presets = PRESETS.filter(
    (one) => field.type !== 'date' || !('rolling' in one) || !one.rolling.startsWith('PT'),
  ).map(({ key }): string => key);
  const between = (first: string, last: string): void => {
    if (first !== '' && last !== '') onChange({ from: first, to: movedDay(last < first ? first : last, 1) }, true);
  };
  const last = to === undefined ? '' : movedDay(dayOf(to), -1);
  return (
    <>
      <Field id={`${id}-value`} label={label} labelHidden={labelHidden}>
        {(aria) => (
          <NativeSelect
            {...aria}
            testId={testIds.value}
            value={preset ?? BETWEEN}
            onChange={(event) => {
              const next = event.target.value;
              if (next === BETWEEN) onChange({ from: today(), to: movedDay(today(), 1) }, true);
              else onChange({ preset: next }, true);
            }}
          >
            {preset === undefined || presets.includes(preset) ? null : <option value={preset}>{preset}</option>}
            {presets.map((key) => (
              <option key={key} value={key}>
                {t(`kn.date-range.preset.${key}`)}
              </option>
            ))}
            <option value={BETWEEN}>{t('blocks.filterBuilder.between')}</option>
          </NativeSelect>
        )}
      </Field>
      {preset !== undefined ? null : (
        <div className="flex gap-2">
          <Field id={`${id}-from`} label={t('blocks.filterBuilder.first')}>
            {(aria) => (
              <Input
                {...aria}
                type="date"
                value={dayOf(from)}
                onChange={(event) => between(event.target.value, last)}
              />
            )}
          </Field>
          <Field id={`${id}-to`} label={t('blocks.filterBuilder.last')}>
            {(aria) => (
              <Input
                {...aria}
                type="date"
                value={last}
                onChange={(event) => between(dayOf(from), event.target.value)}
              />
            )}
          </Field>
        </div>
      )}
    </>
  );
}

const chosenIn = (value: unknown): readonly string[] =>
  (Array.isArray(value) ? value : value === '' || value === undefined ? [] : [value]).map(String);

interface ChoiceProps extends ValueProps {
  readonly many: boolean;
}

function OptionValue({ id, condition, field, label, labelHidden, testIds, onChange, many }: ChoiceProps): ReactNode {
  const t = useT();
  const chosen = chosenIn(condition.value);
  const options = field.options ?? [];
  const known = new Set(options.map(({ value }) => value));
  // A value that left the picklist is still what the condition says.
  const all = [...options, ...chosen.filter((one) => !known.has(one)).map((value) => ({ value, label: value }))];
  if (!many) {
    return (
      <Field id={`${id}-value`} label={label} labelHidden={labelHidden}>
        {(aria) => (
          <NativeSelect
            {...aria}
            testId={testIds.value}
            value={chosen[0] ?? ''}
            onChange={(event) => onChange(event.target.value, true)}
          >
            <option value="">{t('blocks.filterBuilder.choose')}</option>
            {all.map(({ value, label: text }) => (
              <option key={value} value={value}>
                {text}
              </option>
            ))}
          </NativeSelect>
        )}
      </Field>
    );
  }
  return (
    <fieldset
      data-testid={testIds.value}
      className="m-0 flex max-h-48 min-w-0 flex-col gap-1.5 overflow-y-auto border-0 p-0"
    >
      <legend className={labelHidden ? 'sr-only' : 'pb-1 font-medium text-sm'}>{label}</legend>
      {all.map(({ value, label: text }) => (
        <div key={value} className="flex items-center gap-2">
          <Checkbox
            id={`${id}-${value}`}
            checked={chosen.includes(value)}
            onCheckedChange={(on) =>
              onChange(on === true ? [...chosen, value] : chosen.filter((one) => one !== value), true)
            }
          />
          <Label htmlFor={`${id}-${value}`}>{text}</Label>
        </div>
      ))}
    </fieldset>
  );
}

const referenceField = (field: FilterField, label: string): CollectionSchemaField => ({
  name: field.path.replaceAll('.', '-'),
  displayName: label,
  type: 'LOOKUP',
  required: false,
  unique: false,
  immutable: false,
  isRelationship: true,
  description: null,
  systemMaintained: false,
  reference: { target: field.target ?? '' } as NonNullable<CollectionSchemaField['reference']>,
});

/** Records that were chosen, by their names. */
function ReferenceValue(props: ChoiceProps): ReactNode {
  const t = useT();
  const { id, condition, field, label, onChange, many } = props;
  const { target } = field;
  if (target === undefined) {
    return many ? <ListValue {...props} /> : <Literal {...props} field={{ ...field, type: 'text' }} />;
  }
  const chosen = chosenIn(condition.value);
  return (
    <div className="flex min-w-0 flex-col gap-2">
      {chosen.length === 0 || !many ? null : (
        <ul className="m-0 flex list-none flex-wrap gap-1 p-0">
          {chosen.map((one) => (
            <li key={one} className="flex items-center gap-1 rounded bg-muted px-2 py-0.5 text-sm">
              <RecordName target={target} id={one} />
              <button
                type="button"
                aria-label={t('blocks.filterBuilder.removeValue')}
                onClick={() =>
                  onChange(
                    chosen.filter((other) => other !== one),
                    true,
                  )
                }
              >
                <Icon name="x" />
              </button>
            </li>
          ))}
        </ul>
      )}
      <FieldControl
        key={chosen.length}
        id={`${id}-value`}
        field={referenceField(field, many && chosen.length > 0 ? t('blocks.filterBuilder.addValue') : label)}
        value={many ? null : (chosen[0] ?? null)}
        onChange={(next) => {
          if (typeof next !== 'string' || next === '') return;
          onChange(many ? [...chosen.filter((one) => one !== next), next] : next, true);
        }}
      />
    </div>
  );
}

/** What a record is called; its id until that is read. */
export function RecordName({ target, id }: { readonly target: string; readonly id: string }): ReactNode {
  const schema = useCollectionDefinition(target, { enabled: target !== '' });
  const record = useRecord(target, id, { enabled: target !== '' });
  return <span>{record.data === undefined ? id : displayValue(record.data.record, schema.data)}</span>;
}
