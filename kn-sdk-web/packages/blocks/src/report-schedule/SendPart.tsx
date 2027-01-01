/** Whether it is sent each time or only when a figure calls for it (kn-dev spec p11/06 R7), and with which values. */
import { Field, Input, NativeSelect } from '@kn/ui';
import { type ReactNode, useState } from 'react';
import { PRESETS } from '../date-range/model.ts';
import { Choices, Part, useScheduleT } from './context.tsx';
import { cronOf, manyADay } from './cron.ts';
import { type Form, isShare, type Only } from './form.ts';
import type { Condition, Page, PageParameter, Result } from './types.ts';
import type { Range } from './values.ts';

interface Judged {
  readonly key: string;
  readonly title: string;
  readonly values: readonly { readonly key: string; readonly label: string }[];
  readonly is: readonly Condition['is'][];
  readonly of: readonly Only['of'][];
}

/** The parts of the report a condition can look at, and how: the server checks it again. */
export function judged(page: Page, result: Result | null | undefined): readonly Judged[] {
  return page.datasets.flatMap(({ key, title, kind, status }): readonly Judged[] => {
    if (status !== 'ok') return [];
    const figures = result?.datasets.find((one) => one.key === key);
    if (kind === 'records' || figures === undefined || !('cells' in figures)) {
      return [{ key, title, values: [], is: ['notEmpty'], of: [] }];
    }
    const values = figures.values
      .filter(({ type }) => type === 'number' || type === 'money')
      .map((value) => ({ key: value.key, label: value.label }));
    const compared = figures.cells.some((row) =>
      row.some((cells) => cells.some((cell) => cell?.previous !== undefined)),
    );
    const totals =
      figures.rows.some((row) => row.kind === 'total') && figures.columns.some((column) => column.kind === 'total');
    const groups = figures.rowKeys.length + figures.columnKeys.length > 0;
    const of: Only['of'][] = [
      ...(totals && kind !== 'blend' ? ['total' as const] : []),
      ...(groups ? ['anyGroup' as const] : []),
    ];
    const figure: Condition['is'][] =
      values.length === 0 || of.length === 0
        ? []
        : ['above', 'below', ...(compared && kind !== 'blend' ? (['risesBy', 'fallsBy'] as const) : [])];
    return [{ key, title, values, is: [...figure, 'notEmpty'], of }];
  });
}

/** What "Only when" begins with: the first figure there is. */
function first(all: readonly Judged[]): Only | null {
  const one = all.find(({ is }) => is.includes('above')) ?? all[0];
  if (one === undefined) return null;
  return {
    dataset: one.key,
    is: one.is[0] ?? 'notEmpty',
    of: one.of[0] ?? 'total',
    value: one.values[0]?.key ?? '',
    amount: '',
    repeat: null,
  };
}

/** A stored choice stays there to see, even when the report no longer offers it. */
const withOwn = <T,>(offered: readonly T[], own: T): readonly T[] =>
  offered.includes(own) ? offered : [...offered, own];

export function SendPart({
  form,
  change,
  page,
  result,
  amountMissing,
}: {
  readonly form: Form;
  readonly change: (part: Partial<Form>) => void;
  readonly page: Page;
  readonly result: Result | null | undefined;
  readonly amountMissing: boolean;
}): ReactNode {
  const t = useScheduleT();
  const all = judged(page, result);
  const { only } = form;
  const set = (part: Partial<Only>): void => {
    if (only !== null) change({ only: { ...only, ...part } });
  };
  const dataset = all.find(({ key }) => key === only?.dataset);
  const chosen = (key: string): void => {
    const next = first(all.filter((one) => one.key === key));
    if (next !== null && only !== null) change({ only: { ...next, amount: only.amount, repeat: only.repeat } });
  };
  return (
    <Part id="send" title={t('blocks.reportSchedule.send')}>
      <Choices
        name="kn-report-schedule-send"
        label={t('blocks.reportSchedule.send')}
        quiet
        value={only === null ? 'always' : 'only'}
        options={[
          { value: 'always', label: t('blocks.reportSchedule.send.always') },
          {
            value: 'only',
            label: t('blocks.reportSchedule.send.only'),
            ...(all.length === 0
              ? { disabled: only === null, help: t('blocks.reportSchedule.send.nothing') }
              : { help: t('blocks.reportSchedule.send.note') }),
          },
        ]}
        onChange={(value) => change({ only: value === 'always' ? null : first(all) })}
      />
      {only === null ? null : (
        <div data-testid="kn-report-schedule-only" className="grid gap-4 border-border border-s-2 ps-4 sm:grid-cols-2">
          {all.length > 1 || dataset === undefined ? (
            <Field id="kn-report-schedule-dataset" label={t('blocks.reportSchedule.send.dataset')}>
              {(aria) => (
                <NativeSelect
                  {...aria}
                  testId="kn-report-schedule-dataset"
                  value={only.dataset}
                  onChange={({ target }) => chosen(target.value)}
                >
                  {dataset === undefined ? <option value={only.dataset}>{only.dataset}</option> : null}
                  {all.map(({ key, title }) => (
                    <option key={key} value={key}>
                      {title}
                    </option>
                  ))}
                </NativeSelect>
              )}
            </Field>
          ) : null}
          {only.is === 'notEmpty' ? null : (
            <>
              <Field id="kn-report-schedule-value" label={t('blocks.reportSchedule.send.value')}>
                {(aria) => (
                  <NativeSelect
                    {...aria}
                    testId="kn-report-schedule-value"
                    value={only.value}
                    onChange={({ target }) => set({ value: target.value })}
                  >
                    {dataset?.values.some(({ key }) => key === only.value) === true ? null : (
                      <option value={only.value}>{only.value}</option>
                    )}
                    {dataset?.values.map(({ key, label }) => (
                      <option key={key} value={key}>
                        {label}
                      </option>
                    ))}
                  </NativeSelect>
                )}
              </Field>
              <Field id="kn-report-schedule-of" label={t('blocks.reportSchedule.send.of')}>
                {(aria) => (
                  <NativeSelect
                    {...aria}
                    testId="kn-report-schedule-of"
                    value={only.of}
                    onChange={({ target }) => set({ of: target.value as Only['of'] })}
                  >
                    {withOwn(dataset?.of ?? [], only.of).map((of) => (
                      <option key={of} value={of}>
                        {t(`blocks.reportSchedule.send.of.${of}`)}
                      </option>
                    ))}
                  </NativeSelect>
                )}
              </Field>
            </>
          )}
          <Field id="kn-report-schedule-is" label={t('blocks.reportSchedule.send.is')}>
            {(aria) => (
              <NativeSelect
                {...aria}
                testId="kn-report-schedule-is"
                value={only.is}
                onChange={({ target }) => {
                  const is = target.value as Condition['is'];
                  // From "has any" to a figure: there must be one.
                  const start =
                    only.value === '' ? { value: dataset?.values[0]?.key ?? '', of: dataset?.of[0] ?? 'total' } : {};
                  set({ is, ...start });
                }}
              >
                {withOwn(dataset?.is ?? [], only.is).map((is) => (
                  <option key={is} value={is}>
                    {t(`blocks.reportSchedule.send.is.${is}`)}
                  </option>
                ))}
              </NativeSelect>
            )}
          </Field>
          {only.is === 'notEmpty' ? null : (
            <Field
              id="kn-report-schedule-amount"
              label={t(isShare(only.is) ? 'blocks.reportSchedule.send.percent' : 'blocks.reportSchedule.send.amount')}
              error={amountMissing ? t('blocks.reportSchedule.send.amountNeeded') : null}
              required
            >
              {(aria) => (
                <Input
                  {...aria}
                  type="number"
                  step="any"
                  inputMode="decimal"
                  testId="kn-report-schedule-amount"
                  value={only.amount}
                  onChange={({ target }) => set({ amount: target.value })}
                />
              )}
            </Field>
          )}
          <Field id="kn-report-schedule-repeat" label={t('blocks.reportSchedule.send.repeat')}>
            {(aria) => (
              <NativeSelect
                {...aria}
                testId="kn-report-schedule-repeat"
                value={only.repeat ?? (manyADay(cronOf(form.when)) ? 'onChange' : 'always')}
                onChange={({ target }) => set({ repeat: target.value as 'always' | 'onChange' })}
              >
                <option value="always">{t('blocks.reportSchedule.send.repeat.always')}</option>
                <option value="onChange">{t('blocks.reportSchedule.send.repeat.onChange')}</option>
              </NativeSelect>
            )}
          </Field>
        </div>
      )}
      {page.parameters.length === 0 ? null : (
        <fieldset
          data-testid="kn-report-schedule-values"
          className="m-0 grid min-w-0 gap-4 border-0 p-0 sm:grid-cols-2"
        >
          <legend className="mb-2 p-0 font-medium text-sm">{t('blocks.reportSchedule.values')}</legend>
          {page.parameters.map((parameter) => (
            <Value
              key={parameter.key}
              parameter={parameter}
              value={Object.hasOwn(form.parameters, parameter.key) ? form.parameters[parameter.key] : parameter.default}
              onChange={(value) => change({ parameters: { ...form.parameters, [parameter.key]: value } })}
            />
          ))}
        </fieldset>
      )}
    </Part>
  );
}

const OWN = 'own';
const textOf = (value: unknown): string => (value === null || value === undefined ? '' : String(value));
const listOf = (value: unknown): readonly string[] =>
  Array.isArray(value) ? value.map(String) : textOf(value) === '' ? [] : [textOf(value)];

function Value({
  parameter,
  value,
  onChange,
}: {
  readonly parameter: PageParameter;
  readonly value: unknown;
  readonly onChange: (value: unknown) => void;
}): ReactNode {
  const t = useScheduleT();
  const id = `kn-report-schedule-value-${parameter.key}`;
  const { type, label, required, multiple } = parameter;
  const any = required ? null : <option value="">{t('blocks.reportSchedule.values.any')}</option>;
  if (type === 'dateRange') {
    const { preset, from = '', to = '' } = (value ?? {}) as Range;
    const own = preset === undefined && (from !== '' || to !== '');
    return (
      <>
        <Field id={id} label={label} required={required}>
          {(aria) => (
            <NativeSelect
              {...aria}
              testId={id}
              value={own ? OWN : (preset ?? '')}
              onChange={({ target }) =>
                onChange(target.value === '' ? null : target.value === OWN ? { from, to } : { preset: target.value })
              }
            >
              {any}
              {PRESETS.map(({ key }) => (
                <option key={key} value={key}>
                  {t(`kn.date-range.preset.${key}`)}
                </option>
              ))}
              {own ? <option value={OWN}>{t('blocks.reportSchedule.values.own')}</option> : null}
            </NativeSelect>
          )}
        </Field>
        {own
          ? (['from', 'to'] as const).map((end) => (
              <Field
                key={end}
                id={`${id}-${end}`}
                label={t(end === 'from' ? 'blocks.reportSchedule.values.from' : 'blocks.reportSchedule.values.to', {
                  label,
                })}
              >
                {(aria) => (
                  <Input
                    {...aria}
                    type="date"
                    testId={`${id}-${end}`}
                    value={end === 'from' ? from : to}
                    onChange={({ target }) => {
                      if (target.value !== '') onChange({ from, to, [end]: target.value });
                    }}
                  />
                )}
              </Field>
            ))
          : null}
      </>
    );
  }
  if (type === 'reference') {
    // Chosen on the report, where records have names.
    const count = listOf(value).length;
    return (
      <div className="text-sm">
        <div className="font-medium text-muted-fg text-xs">{label}</div>
        <p data-testid={id} className="m-0 pt-2">
          {count === 0 ? t('blocks.reportSchedule.values.any') : t('blocks.reportSchedule.values.picked', { count })}
        </p>
      </div>
    );
  }
  if (type === 'choice' && multiple) {
    const on = listOf(value);
    return (
      <fieldset data-testid={id} className="m-0 flex min-w-0 flex-col gap-1 border-0 p-0">
        <legend className="mb-1 p-0 font-medium text-muted-fg text-xs">{label}</legend>
        {parameter.options?.map((option) => (
          <label key={option.value} className="flex items-center gap-2 text-sm">
            <input
              type="checkbox"
              checked={on.includes(option.value)}
              onChange={({ target }) => {
                const next = target.checked ? [...on, option.value] : on.filter((one) => one !== option.value);
                onChange(next.length === 0 ? null : next);
              }}
            />
            {option.label}
          </label>
        ))}
      </fieldset>
    );
  }
  if (type === 'choice' || type === 'boolean') {
    const options =
      type === 'choice'
        ? (parameter.options ?? [])
        : [
            { value: 'true', label: t('blocks.reportSchedule.values.yes') },
            { value: 'false', label: t('blocks.reportSchedule.values.no') },
          ];
    return (
      <Field id={id} label={label} required={required}>
        {(aria) => (
          <NativeSelect
            {...aria}
            testId={id}
            value={textOf(value)}
            onChange={({ target }) =>
              onChange(target.value === '' ? null : type === 'boolean' ? target.value === 'true' : target.value)
            }
          >
            {any ?? (textOf(value) === '' ? <option value="" /> : null)}
            {options.map((option) => (
              <option key={option.value} value={option.value}>
                {option.label}
              </option>
            ))}
          </NativeSelect>
        )}
      </Field>
    );
  }
  return (
    <Field id={id} label={label} required={required}>
      {(aria) =>
        multiple ? (
          <ManyInput {...aria} testId={id} value={listOf(value)} onChange={onChange} />
        ) : (
          <Input
            {...aria}
            testId={id}
            {...(type === 'text' ? {} : { type, step: 'any' })}
            value={textOf(value)}
            onChange={({ target }) => onChange(target.value === '' ? null : target.value)}
          />
        )
      }
    </Field>
  );
}

/** Several values, with commas between them. */
function ManyInput({
  value,
  onChange,
  ...rest
}: {
  readonly testId: string;
  readonly value: readonly string[];
  readonly onChange: (value: unknown) => void;
}): ReactNode {
  const [text, setText] = useState(value.join(', '));
  return (
    <Input
      {...rest}
      value={text}
      onChange={({ target }) => {
        setText(target.value);
        const items = target.value
          .split(',')
          .map((item) => item.trim())
          .filter((item) => item !== '');
        onChange(items.length === 0 ? null : items);
      }}
    />
  );
}
