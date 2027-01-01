/**
 * What a data set leaves out (kn-dev spec p11/04 R16): conditions in groups of all or any, values that
 * move with the day or the reader, and the ones the reader is asked for. The same editor writes a value's
 * own filter (R13).
 */
import type { CollectionSchemaField } from '@kn/sdk';
import { useCollectionDefinition, useRecord } from '@kn/sdk/react';
import { Button, Checkbox, Combobox, type ComboboxOption, Field, Icon, Input, Label, NativeSelect } from '@kn/ui';
import { type ReactNode, useId } from 'react';
import { PRESETS } from '../date-range/model.ts';
import { FieldControl } from '../FieldControl.tsx';
import { displayValue } from '../fields.ts';
import { useBuilder, useBuilderT } from './context.tsx';
import {
  addPart,
  askReader,
  changeCondition,
  changeParameter,
  conditionOn,
  controlFor,
  daysFromToday,
  daysOf,
  type FilterPath,
  fieldOf,
  filterOf,
  isAsked,
  isCondition,
  isRelative,
  type Mode,
  mayAsk,
  modeOf,
  movedDay,
  moveParameter,
  type Op,
  operatorsFor,
  parameterOf,
  partsOf,
  readerToken,
  removePart,
  roomFor,
  setMode,
  stopAsking,
  withOperator,
} from './filters.ts';
import { datasetAt } from './model.ts';
import type { CardField, Condition, Filter, Report } from './types.ts';
import { WholeNumber } from './WholeNumber.tsx';

export interface FilterEditorProps {
  readonly report: Report;
  /** The data set whose filter it is. */
  readonly dataset: string;
  readonly collection: string;
  readonly fields: readonly CardField[];
  /** `whole` is a step of its own; typing joins what was typed before. */
  readonly change: (change: (report: Report) => Report, whole: boolean) => void;
  /** The reader may be asked for a value. */
  readonly asks: boolean;
  readonly testId: string;
}

export function FilterEditor(props: FilterEditorProps): ReactNode {
  const filter = filterOf(datasetAt(props.report, props.dataset));
  return (
    <div data-testid={props.testId} className="flex flex-col gap-3">
      <Group {...props} filter={filter} path={[]} />
    </div>
  );
}

interface GroupProps extends FilterEditorProps {
  readonly filter: Filter | undefined;
  readonly path: FilterPath;
}

function Group({ filter, path, ...editor }: GroupProps): ReactNode {
  const t = useBuilderT();
  const id = useId();
  const { report, dataset, change, fields } = editor;
  const whole = filterOf(datasetAt(report, dataset));
  const parts = partsOf(filter);
  const choices = fields.filter(({ use }) => use.includes('filter'));
  const find = async (query: string): Promise<readonly ComboboxOption[]> => {
    const wanted = query.trim().toLocaleLowerCase();
    return choices
      .filter(({ label, path: at }) => wanted === '' || `${label} ${at}`.toLocaleLowerCase().includes(wanted))
      .slice(0, 50)
      .map(({ path: value, label }) => ({ value, label }));
  };
  const add = (value: string | null): void => {
    const field = choices.find((one) => one.path === value);
    if (field !== undefined) change((now) => addPart(now, dataset, path, conditionOn(field)), true);
  };
  const inGroup = (field: CardField): Filter => ({ all: [conditionOn(field)] });
  const [first] = choices;
  return (
    <fieldset
      className={
        path.length === 0
          ? 'm-0 flex min-w-0 flex-col gap-3 border-0 p-0'
          : 'm-0 flex min-w-0 flex-col gap-3 rounded-md border border-border p-2'
      }
    >
      <legend className="sr-only">{t('blocks.reportBuilder.filter.group')}</legend>
      {parts.length > 1 || path.length > 0 ? (
        <div className="flex items-center gap-1">
          <NativeSelect
            aria-label={t('blocks.reportBuilder.filter.mode')}
            testId="kn-report-builder-filter-mode"
            value={filter === undefined ? 'all' : modeOf(filter)}
            onChange={(event) => change((now) => setMode(now, dataset, path, event.target.value as Mode), true)}
          >
            <option value="all">{t('blocks.reportBuilder.filter.all')}</option>
            <option value="any">{t('blocks.reportBuilder.filter.any')}</option>
          </NativeSelect>
          {path.length === 0 ? null : (
            <Button
              size="icon"
              variant="ghost"
              aria-label={t('blocks.reportBuilder.filter.removeGroup')}
              onClick={() => change((now) => removePart(now, dataset, path), true)}
            >
              <Icon name="x" />
            </Button>
          )}
        </div>
      ) : null}
      {parts.map((part, index) =>
        isCondition(part) ? (
          // biome-ignore lint/suspicious/noArrayIndexKey: a condition has no name of its own; its place is its identity.
          <ConditionRow key={index} {...editor} condition={part} path={[...path, index]} />
        ) : (
          // biome-ignore lint/suspicious/noArrayIndexKey: as above.
          <Group key={index} {...editor} filter={part} path={[...path, index]} />
        ),
      )}
      {roomFor(whole, 'condition', path) ? (
        <Field id={`${id}-add`} label={t('blocks.reportBuilder.filter.add')} labelHidden>
          {(aria) => (
            <Combobox
              {...aria}
              key={parts.length}
              testId="kn-report-builder-filter-add"
              value={null}
              debounceMs={0}
              search={find}
              placeholder={t('blocks.reportBuilder.filter.add')}
              onChange={add}
            />
          )}
        </Field>
      ) : null}
      {parts.length > 0 && first !== undefined && roomFor(whole, 'group', path) ? (
        <Button
          size="sm"
          variant="ghost"
          className="self-start"
          testId="kn-report-builder-filter-add-group"
          onClick={() => change((now) => addPart(now, dataset, path, inGroup(first)), true)}
        >
          {t('blocks.reportBuilder.filter.addGroup')}
        </Button>
      ) : null}
    </fieldset>
  );
}

function ConditionRow({
  condition,
  path,
  report,
  dataset,
  collection,
  fields,
  change,
  asks,
}: FilterEditorProps & { readonly condition: Condition; readonly path: FilterPath }): ReactNode {
  const t = useBuilderT();
  const id = useId();
  const field = fieldOf(fields, condition.field);
  const name = field?.label ?? condition.field;
  const offered = field === undefined ? [] : operatorsFor(field.type);
  const operators: readonly Op[] = offered.includes(condition.op) ? offered : [condition.op, ...offered];
  const asked = isAsked(condition);
  const set = (value: unknown, whole: boolean, op?: Op): void =>
    change((now) => changeCondition(now, dataset, path, { value, ...(op === undefined ? {} : { op }) }), whole);
  return (
    <fieldset
      data-testid="kn-report-builder-condition"
      data-field={condition.field}
      className="m-0 flex min-w-0 flex-col gap-2 rounded-md border border-border p-2"
    >
      <legend className="sr-only">{name}</legend>
      <div className="flex items-center justify-between gap-2">
        <span className="truncate font-medium text-sm">{name}</span>
        <Button
          size="icon"
          variant="ghost"
          className="size-6"
          aria-label={t('blocks.reportBuilder.filter.remove', { name })}
          onClick={() => change((now) => removePart(now, dataset, path), true)}
        >
          <Icon name="x" />
        </Button>
      </div>
      {field === undefined ? null : (
        <>
          <NativeSelect
            aria-label={t('blocks.reportBuilder.filter.operator', { name })}
            testId="kn-report-builder-operator"
            value={condition.op}
            onChange={(event) =>
              change(
                (now) =>
                  changeCondition(
                    now,
                    dataset,
                    path,
                    withOperator(condition, field, event.target.value as Op) as never,
                  ),
                true,
              )
            }
          >
            {operators.map((op) => (
              <option key={op} value={op}>
                {t(`blocks.reportBuilder.op.${controlFor(field.type, op) === 'moment' ? `moment.${op}` : op}`)}
              </option>
            ))}
          </NativeSelect>
          {asked ? (
            <p className="m-0 text-muted-fg text-sm">
              {t('blocks.reportBuilder.filter.asked', { name: labelOf(parameterOf(report, condition)?.label) })}
            </p>
          ) : (
            <ConditionValue id={id} condition={condition} field={field} onChange={set} />
          )}
          {asked || (asks && mayAsk(report, condition, field)) ? (
            <div className="flex items-center gap-2">
              <Checkbox
                id={`${id}-ask`}
                testId="kn-report-builder-ask-reader"
                checked={asked}
                onCheckedChange={(on) =>
                  change(
                    (now) =>
                      on === true
                        ? askReader(now, dataset, path, field, collection)
                        : stopAsking(now, dataset, path, field),
                    true,
                  )
                }
              />
              <Label htmlFor={`${id}-ask`}>{t('blocks.reportBuilder.filter.ask')}</Label>
            </div>
          ) : null}
        </>
      )}
    </fieldset>
  );
}

export const labelOf = (label: unknown): string => (typeof label === 'string' ? label : '');

interface ValueProps {
  readonly id: string;
  readonly condition: Condition;
  readonly field: CardField;
  readonly onChange: (value: unknown, whole: boolean, op?: Op) => void;
}

function ConditionValue({ id, condition, field, onChange }: ValueProps): ReactNode {
  const t = useBuilderT();
  const { value, op } = condition;
  const label = t('blocks.reportBuilder.filter.value', { name: field.label });
  const kind = controlFor(field.type, op);
  switch (kind) {
    case 'flag':
    case 'boolean':
      return (
        <NativeSelect
          aria-label={label}
          testId="kn-report-builder-value"
          value={String(value)}
          onChange={(event) => onChange(event.target.value === 'true', true)}
        >
          <option value="true">{t(`blocks.reportBuilder.${kind}.true`)}</option>
          <option value="false">{t(`blocks.reportBuilder.${kind}.false`)}</option>
        </NativeSelect>
      );
    case 'range':
      return <RangeValue id={id} condition={condition} field={field} onChange={onChange} />;
    case 'moment':
      return <MomentValue id={id} condition={condition} field={field} onChange={onChange} />;
    case 'number':
      return (
        <Input
          type="number"
          step="any"
          aria-label={label}
          testId="kn-report-builder-value"
          value={typeof value === 'number' || typeof value === 'string' ? value : ''}
          onChange={(event) => onChange(event.target.value === '' ? '' : Number(event.target.value), false)}
        />
      );
    case 'option':
      return <OptionValue id={id} condition={condition} field={field} onChange={onChange} />;
    case 'reference':
      return <ReferenceValue id={id} condition={condition} field={field} onChange={onChange} />;
    default:
      return (
        <Input
          aria-label={label}
          testId="kn-report-builder-value"
          value={Array.isArray(value) ? value.join(', ') : String(value)}
          onChange={(event) => onChange(event.target.value, false)}
        />
      );
  }
}

const BETWEEN = 'between';
const dayOf = (value: unknown): string => (typeof value === 'string' ? value.slice(0, 10) : '');
const TODAY = (): string => new Date().toISOString().slice(0, 10);

/** A period with a name moves with the day; two dates stay. */
function RangeValue({ id, condition, field, onChange }: ValueProps): ReactNode {
  const t = useBuilderT();
  const { preset, from, to } = (condition.value ?? {}) as { preset?: string; from?: string; to?: string };
  const whole = preset !== undefined;
  // A day without a time has no "last 6 hours".
  const presets = PRESETS.filter(
    (one) => field.type !== 'date' || !('rolling' in one) || !one.rolling.startsWith('PT'),
  );
  const between = (first: string, last: string): void => {
    if (first !== '' && last !== '') onChange({ from: first, to: movedDay(last < first ? first : last, 1) }, true);
  };
  const last = to === undefined ? '' : movedDay(dayOf(to), -1);
  return (
    <div className="flex flex-col gap-2">
      <NativeSelect
        aria-label={t('blocks.reportBuilder.filter.value', { name: field.label })}
        testId="kn-report-builder-value"
        value={whole ? preset : BETWEEN}
        onChange={(event) => {
          const next = event.target.value;
          if (next === BETWEEN) onChange({ from: TODAY(), to: movedDay(TODAY(), 1) }, true);
          else onChange({ preset: next }, true);
        }}
      >
        {presets.map(({ key }) => (
          <option key={key} value={key}>
            {t(`kn.date-range.preset.${key}`)}
          </option>
        ))}
        <option value={BETWEEN}>{t('blocks.reportBuilder.filter.between')}</option>
      </NativeSelect>
      {whole ? null : (
        <div className="flex gap-2">
          <Field id={`${id}-from`} label={t('blocks.reportBuilder.filter.first')}>
            {(aria) => (
              <Input
                {...aria}
                type="date"
                value={dayOf(from)}
                onChange={(event) => between(event.target.value, last)}
              />
            )}
          </Field>
          <Field id={`${id}-to`} label={t('blocks.reportBuilder.filter.last')}>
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
    </div>
  );
}

/** Ten years either way. */
const MOST_DAYS = 3650;

/** A date, or a number of days from the one the report runs on. */
function MomentValue({ id, condition, field, onChange }: ValueProps): ReactNode {
  const t = useBuilderT();
  const { value } = condition;
  const days = daysOf(value);
  const name = field.label;
  const mode = days !== undefined ? 'today' : isRelative(value) ? 'kept' : 'date';
  return (
    <div className="flex flex-col gap-2">
      <NativeSelect
        aria-label={t('blocks.reportBuilder.filter.moment', { name })}
        value={mode}
        onChange={(event) => onChange(event.target.value === 'today' ? daysFromToday(0) : TODAY(), true)}
      >
        <option value="today">{t('blocks.reportBuilder.moment.today')}</option>
        <option value="date">{t('blocks.reportBuilder.moment.date')}</option>
        {mode === 'kept' ? <option value="kept">{t('blocks.reportBuilder.moment.kept')}</option> : null}
      </NativeSelect>
      {days === undefined ? null : (
        <WholeNumber
          id={`${id}-days`}
          label={t('blocks.reportBuilder.moment.days')}
          testId="kn-report-builder-value"
          value={days}
          least={-MOST_DAYS}
          most={MOST_DAYS}
          onChange={(next) => onChange(daysFromToday(next), false)}
        />
      )}
      {mode === 'date' ? (
        <Input
          type="date"
          aria-label={t('blocks.reportBuilder.filter.value', { name })}
          testId="kn-report-builder-value"
          value={dayOf(value)}
          onChange={(event) => onChange(event.target.value, true)}
        />
      ) : null}
    </div>
  );
}

const listOf = (value: unknown): readonly string[] =>
  (Array.isArray(value) ? value : value === '' || value === undefined ? [] : [value]).map(String);

function OptionValue({ id, condition, field, onChange }: ValueProps): ReactNode {
  const t = useBuilderT();
  const chosen = listOf(condition.value);
  const options = field.options ?? [];
  const many = condition.op === 'in';
  const label = t('blocks.reportBuilder.filter.value', { name: field.label });
  // A long list is not all in the card: what is not offered is typed.
  if (options.length === 0) {
    return (
      <Input
        aria-label={label}
        testId="kn-report-builder-value"
        value={chosen.join(', ')}
        onChange={(event) => {
          const text = event.target.value;
          onChange(
            many
              ? text
                  .split(',')
                  .map((one) => one.trim())
                  .filter(Boolean)
              : text,
            false,
          );
        }}
      />
    );
  }
  if (!many) {
    return (
      <NativeSelect
        aria-label={label}
        testId="kn-report-builder-value"
        value={chosen[0] ?? ''}
        onChange={(event) => onChange(event.target.value, true)}
      >
        <option value="">{t('blocks.reportBuilder.filter.choose')}</option>
        {options.map(({ value, label: text }) => (
          <option key={value} value={value}>
            {text}
          </option>
        ))}
      </NativeSelect>
    );
  }
  const known = new Set(options.map(({ value }) => value));
  const all = [...options, ...chosen.filter((one) => !known.has(one)).map((value) => ({ value, label: value }))];
  return (
    <fieldset className="m-0 flex max-h-48 min-w-0 flex-col gap-1.5 overflow-y-auto border-0 p-0">
      <legend className="sr-only">{label}</legend>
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

const referenceField = (field: CardField, label: string): CollectionSchemaField => ({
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

/** Records that were chosen, or the reader: who they are, or their part of the organization. */
function ReferenceValue({ id, condition, field, onChange }: ValueProps): ReactNode {
  const t = useBuilderT();
  const token = readerToken(field.target);
  const { value, op } = condition;
  const mine = isRelative(value);
  const many = op === 'in';
  const chosen = mine ? [] : listOf(value);
  const choose = (next: unknown): void => {
    if (typeof next !== 'string' || next === '') return;
    onChange(many ? [...chosen.filter((one) => one !== next), next] : next, true);
  };
  return (
    <div className="flex flex-col gap-2">
      {token === undefined ? null : (
        <NativeSelect
          aria-label={t('blocks.reportBuilder.reader.who', { name: field.label })}
          testId="kn-report-builder-reader"
          value={mine ? 'me' : 'chosen'}
          onChange={(event) => {
            if (event.target.value === 'me') onChange({ $user: token }, true, op === 'neq' ? 'neq' : 'eq');
            else onChange(op === 'neq' ? '' : [], true, op === 'neq' ? 'neq' : 'in');
          }}
        >
          <option value="chosen">{t('blocks.reportBuilder.reader.chosen')}</option>
          <option value="me">{t(`blocks.reportBuilder.reader.${token}`)}</option>
        </NativeSelect>
      )}
      {chosen.length === 0 || !many ? null : (
        <ul className="m-0 flex list-none flex-wrap gap-1 p-0">
          {chosen.map((one) => (
            <li key={one} className="flex items-center gap-1 rounded bg-muted px-2 py-0.5 text-sm">
              <RecordName target={field.target ?? ''} id={one} />
              <button
                type="button"
                aria-label={t('blocks.reportBuilder.reader.remove')}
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
      {mine || field.target === undefined ? null : (
        <FieldControl
          key={chosen.length}
          id={`${id}-record`}
          field={referenceField(
            field,
            t(many ? 'blocks.reportBuilder.reader.add' : 'blocks.reportBuilder.reader.record'),
          )}
          value={many ? null : (chosen[0] ?? null)}
          onChange={choose}
        />
      )}
    </div>
  );
}

export function RecordName({ target, id }: { readonly target: string; readonly id: string }): ReactNode {
  const schema = useCollectionDefinition(target, { enabled: target !== '' });
  const record = useRecord(target, id, { enabled: target !== '' });
  return <span>{record.data === undefined ? id : displayValue(record.data.record, schema.data)}</span>;
}

/** What the reader chooses on the report's page (R16): what it is called, its order, whether it must be given. */
export function ReaderControls(): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const id = useId();
  const parameters = store.report?.parameters ?? [];
  if (parameters.length === 0) return null;
  return (
    <section data-testid="kn-report-builder-controls" className="flex flex-col gap-2">
      <h3 className="m-0 font-medium text-sm">{t('blocks.reportBuilder.reader.title')}</h3>
      <ol className="m-0 flex list-none flex-col gap-2 p-0">
        {parameters.map((parameter, index) => {
          const { key } = parameter;
          const name = labelOf(parameter.label) || key;
          return (
            <li key={key} className="flex flex-col gap-2 rounded-md border border-border p-2">
              <div className="flex items-center gap-1">
                <Input
                  aria-label={t('blocks.reportBuilder.reader.label')}
                  value={labelOf(parameter.label)}
                  maxLength={200}
                  onChange={(event) =>
                    store.edit((now) => changeParameter(now, key, { label: event.target.value || key }))
                  }
                />
                {([-1, 1] as const).map((by) => (
                  <Button
                    key={by}
                    size="icon"
                    variant="ghost"
                    disabled={parameters[index + by] === undefined}
                    aria-label={t(by < 0 ? 'blocks.reportBuilder.reader.up' : 'blocks.reportBuilder.reader.down', {
                      name,
                    })}
                    onClick={() =>
                      store.edit((now) => moveParameter(now, key, by), {
                        whole: true,
                        say: t('blocks.reportBuilder.reader.moved', { name, place: index + by + 1 }),
                      })
                    }
                  >
                    <Icon name={by < 0 ? 'arrow-up' : 'arrow-down'} />
                  </Button>
                ))}
              </div>
              <div className="flex items-center gap-2">
                <Checkbox
                  id={`${id}-${key}`}
                  checked={parameter.required === true}
                  onCheckedChange={(on) =>
                    store.edit((now) => changeParameter(now, key, { required: on === true ? true : undefined }), {
                      whole: true,
                    })
                  }
                />
                <Label htmlFor={`${id}-${key}`}>{t('blocks.reportBuilder.reader.required')}</Label>
              </div>
            </li>
          );
        })}
      </ol>
    </section>
  );
}
