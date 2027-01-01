/**
 * The settings of what is selected on the data screen (kn-dev spec p11/04 R13, R14, R16): a chip, the
 * filters, or the data set itself when nothing is.
 */
import { Button, Checkbox, Field, Icon, Input, Label, NativeSelect, useLocale } from '@kn/ui';
import { type ReactNode, useId, useState } from 'react';
import { FormatControls } from '../field-display/FormatControls.tsx';
import { formatKindsFor } from '../field-display/model.ts';
import type { ValueFormat } from '../format/value.ts';
import { takeAway } from './actions.ts';
import { useBuilder, useBuilderT } from './context.tsx';
import { FilterEditor, ReaderControls } from './Filters.tsx';
import { filterOf, OWN, ownFilter } from './filters.ts';
import { totalsShown } from './layout.ts';
import {
  ALSO_SHOW,
  type AlsoShow,
  alsoShow,
  type ChipPlace,
  changeChip,
  changeDataset,
  type Direction,
  datasetAt,
  entriesOf,
  functionsFor,
  orderBy,
  orderOf,
  shownAs,
  showTotal,
} from './model.ts';
import { SaveAsMetric } from './SaveMetric.tsx';
import {
  type CardField,
  type Dataset,
  type FunctionValue,
  type Groups,
  isBlend,
  isCalc,
  isFunction,
  isGroups,
  isMetric,
  isRecords,
  type Key,
  type Records,
  type Value,
} from './types.ts';
import { useLabels } from './useLabels.ts';
import { WholeNumber } from './WholeNumber.tsx';

export function Inspector({ onCalculate }: { readonly onCalculate: (index: number) => void }): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const { dataset } = store;
  const { selected } = store.state;
  if (dataset === undefined) return null;
  const entry = selected?.kind === 'chip' ? entriesOf(dataset, selected.place.shelf)[selected.place.index] : undefined;
  const filters = selected?.kind === 'filters' && !isBlend(dataset);
  return (
    <section
      data-testid="kn-report-builder-inspector"
      aria-label={t('blocks.reportBuilder.inspector.label')}
      className="flex min-w-0 flex-col gap-4"
    >
      {selected?.kind === 'chip' && entry !== undefined ? (
        <ChipSettings
          key={`${dataset.key}:${selected.place.shelf}:${entry.key}`}
          dataset={dataset}
          place={selected.place}
          onCalculate={onCalculate}
        />
      ) : filters ? (
        <FilterSettings />
      ) : (
        <DatasetSettings dataset={dataset} />
      )}
    </section>
  );
}

function FilterSettings(): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const { dataset, report } = store;
  if (report === null || dataset === undefined || isBlend(dataset)) return null;
  return (
    <>
      <ReaderControls />
      <h3 className="m-0 font-medium text-sm">{t('blocks.reportBuilder.shelf.filters')}</h3>
      <FilterEditor
        testId="kn-report-builder-filters"
        report={report}
        dataset={dataset.key}
        collection={dataset.collection}
        fields={store.fields()}
        asks
        change={(change, whole) => store.edit(change, { whole })}
      />
    </>
  );
}

interface ChipProps {
  readonly dataset: Dataset;
  readonly place: ChipPlace;
  readonly onCalculate: (index: number) => void;
}

/** A card field's type as the format editor names field types. */
const FIELD_TYPES: Readonly<Record<string, string>> = {
  money: 'MONEY',
  number: 'DOUBLE',
  date: 'DATE',
  datetime: 'DATETIME',
};

function ChipSettings({ dataset, place, onCalculate }: ChipProps): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const id = useId();
  const locale = useLocale();
  const labels = useLabels();
  const entry = entriesOf(dataset, place.shelf)[place.index] as
    | { key: string; label?: unknown; format?: ValueFormat }
    | undefined;
  if (entry === undefined) return null;
  const shape = store.shape(dataset.key);
  const column = [...(shape?.rowKeys ?? []), ...(shape?.columnKeys ?? []), ...(shape?.values ?? [])].find(
    ({ key }) => key === entry.key,
  );
  const fieldPath = (entry as { field?: string }).field;
  const field = store.fields().find(({ path }) => path === fieldPath);
  const isKey = place.shelf === 'rows' || place.shelf === 'columns';
  const set = (change: Readonly<Record<string, unknown>>, whole = true): void =>
    store.edit((report) => changeChip(report, dataset.key, place, change), { whole });
  const bucketed = isKey && (entry as Key).bucket !== undefined;
  const kinds = bucketed ? [] : formatKindsFor(FIELD_TYPES[column?.type ?? ''] ?? '');
  const name = labels.nameOf(place);
  return (
    <>
      <h3 className="m-0 truncate font-medium text-sm">{name}</h3>
      {place.shelf === 'values' ? (
        <Measure dataset={dataset} place={place} field={field} set={set} onCalculate={onCalculate} />
      ) : null}
      {isKey ? <Steps entry={entry as Key} field={field} set={set} /> : null}
      <Field id={`${id}-label`} label={t('blocks.reportBuilder.chip.label')}>
        {(aria) => (
          <Input
            {...aria}
            testId="kn-report-builder-label"
            maxLength={200}
            value={typeof entry.label === 'string' ? entry.label : ''}
            placeholder={column?.label ?? name}
            onChange={(event) => set({ label: event.target.value === '' ? undefined : event.target.value }, false)}
          />
        )}
      </Field>
      {kinds.length === 0 ? null : (
        <FormatControls
          id={`${id}-format`}
          testId="kn-report-builder-format"
          kinds={kinds}
          money={column?.type === 'money'}
          format={entry.format}
          locale={locale ?? 'en'}
          disabled={false}
          problem={null}
          onChange={(format) => set({ format })}
        />
      )}
      {isBlend(dataset) ? null : <Order dataset={dataset} by={entry.key} value={place.shelf === 'values'} />}
      {place.shelf === 'rows' && isGroups(dataset) ? <Keep dataset={dataset} index={place.index} /> : null}
      {place.shelf === 'values' && isGroups(dataset) && !isCalc(entry as Value) ? (
        <AlsoShowBoxes dataset={dataset} value={entry.key} />
      ) : null}
      {place.shelf === 'values' && isGroups(dataset) && isFunction(entry as Value) ? (
        <OwnFilter dataset={dataset} value={entry as FunctionValue} set={set} />
      ) : null}
      {place.shelf === 'values' ? <SaveAsMetric value={entry.key} label={name} /> : null}
      <Button
        size="sm"
        variant="ghost"
        className="self-start"
        testId="kn-report-builder-remove-chip"
        onClick={() => {
          if (takeAway(store, t, place, labels.nameOf)) store.select(null);
        }}
      >
        <Icon name="trash" />
        {t('blocks.reportBuilder.chip.remove')}
      </Button>
    </>
  );
}

type SetEntry = (change: Readonly<Record<string, unknown>>, whole?: boolean) => void;

function Measure({
  dataset,
  place,
  field,
  set,
  onCalculate,
}: ChipProps & { readonly field: CardField | undefined; readonly set: SetEntry }): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const id = useId();
  const { wordsOf } = useLabels();
  const entry = entriesOf(dataset, 'values')[place.index] as Value;
  if (isMetric(entry)) {
    const metric = store.catalog()?.card.metrics.find(({ name }) => name === entry.metric);
    return (
      <p className="m-0 text-muted-fg text-sm">
        {t('blocks.reportBuilder.measure.metric', { name: metric?.label ?? entry.metric })}
        {metric?.description === undefined ? null : ` ${metric.description}`}
      </p>
    );
  }
  if (isCalc(entry)) {
    const { calc } = entry;
    if ('expression' in calc) {
      return (
        <div className="flex flex-col items-start gap-2">
          <code className="break-all text-sm">{calc.expression}</code>
          <Button size="sm" variant="secondary" onClick={() => onCalculate(place.index)}>
            <Icon name="pencil" />
            {t('blocks.reportBuilder.calculated.edit')}
          </Button>
        </div>
      );
    }
    return (
      <>
        <p className="m-0 text-muted-fg text-sm">{wordsOf(place)}</p>
        {calc.fn === 'movingAverage' ? (
          <WholeNumber
            id={`${id}-window`}
            label={t('blocks.reportBuilder.measure.window')}
            value={calc.window}
            least={2}
            most={24}
            onChange={(window) => set({ calc: { ...calc, window } }, false)}
          />
        ) : null}
      </>
    );
  }
  if (!isFunction(entry)) return <p className="m-0 text-muted-fg text-sm">{wordsOf(place)}</p>;
  const offered = functionsFor(entry.field === undefined ? undefined : field);
  const functions = offered.includes(entry.fn) ? offered : [entry.fn, ...offered];
  return (
    <>
      <p className="m-0 text-muted-fg text-sm">
        {entry.field === undefined
          ? t('blocks.reportBuilder.measure.records')
          : t('blocks.reportBuilder.measure.field', { name: field?.label ?? entry.field })}
      </p>
      {functions.length < 2 ? null : (
        <Field id={`${id}-fn`} label={t('blocks.reportBuilder.measure.how')}>
          {(aria) => (
            <NativeSelect
              {...aria}
              testId="kn-report-builder-function"
              value={entry.fn}
              onChange={(event) => {
                const fn = event.target.value;
                set({ fn, p: fn === 'percentile' ? 90 : undefined });
              }}
            >
              {functions.map((fn) => (
                <option key={fn} value={fn}>
                  {t(`blocks.reportBuilder.fn.${field?.type.startsWith('date') ? `day.${fn}` : fn}`)}
                </option>
              ))}
            </NativeSelect>
          )}
        </Field>
      )}
      {entry.fn === 'percentile' ? (
        <WholeNumber
          id={`${id}-p`}
          label={t('blocks.reportBuilder.measure.percentile')}
          value={entry.p ?? 90}
          least={1}
          most={99}
          onChange={(p) => set({ p }, false)}
        />
      ) : null}
    </>
  );
}

const DAY_STEPS = ['day', 'week', 'month', 'quarter', 'year'] as const;
const TIME_STEPS = ['minute', 'hour', ...DAY_STEPS] as const;
const EVERY = 'every';

/** Rising numbers from a list as people write one; null when it is not one yet. */
export function edgesOf(text: string): readonly number[] | null {
  const parts = text
    .split(/[\s;,]+/)
    .filter(Boolean)
    .map(Number);
  const rising = parts.every((part, index) => Number.isFinite(part) && (index === 0 || part > (parts[index - 1] ?? 0)));
  return rising && parts.length <= 50 ? parts : null;
}

/** How a key is cut: a date by a step, a number by edges. */
function Steps({
  entry,
  field,
  set,
}: {
  readonly entry: Key;
  readonly field: CardField | undefined;
  readonly set: SetEntry;
}): ReactNode {
  const t = useBuilderT();
  const id = useId();
  const { bucket } = entry;
  const [typed, setTyped] = useState<string | null>(null);
  if (field?.type === 'date' || field?.type === 'datetime') {
    return (
      <Field id={id} label={t('blocks.reportBuilder.step.label')}>
        {(aria) => (
          <NativeSelect
            {...aria}
            testId="kn-report-builder-step"
            value={typeof bucket === 'string' ? bucket : EVERY}
            onChange={(event) => set({ bucket: event.target.value === EVERY ? undefined : event.target.value })}
          >
            {['auto', ...(field.type === 'date' ? DAY_STEPS : TIME_STEPS), EVERY].map((step) => (
              <option key={step} value={step}>
                {t(`blocks.reportBuilder.step.${step}`)}
              </option>
            ))}
          </NativeSelect>
        )}
      </Field>
    );
  }
  if (field?.type !== 'number' && field?.type !== 'money') return null;
  const edges = typeof bucket === 'object' ? bucket.edges : [];
  const text = typed ?? edges.join(', ');
  const wrong = typed !== null && edgesOf(typed) === null;
  return (
    <Field
      id={id}
      label={t('blocks.reportBuilder.step.edges')}
      description={t('blocks.reportBuilder.step.edgesHint')}
      {...(wrong ? { error: t('blocks.reportBuilder.step.edgesWrong') } : {})}
    >
      {(aria) => (
        <Input
          {...aria}
          testId="kn-report-builder-edges"
          value={text}
          onChange={(event) => {
            setTyped(event.target.value);
            const next = edgesOf(event.target.value);
            if (next !== null) set({ bucket: next.length === 0 ? undefined : { edges: next } }, false);
          }}
        />
      )}
    </Field>
  );
}

function Order({
  dataset,
  by,
  value,
}: {
  readonly dataset: Dataset;
  readonly by: string;
  readonly value: boolean;
}): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const id = useId();
  // Columns keep the order of their key; only what the rows can be put in order by is offered.
  if (!isRecords(dataset) && entriesOf(dataset, 'columns').some(({ key }) => key === by)) return null;
  const words = value ? 'value' : 'key';
  return (
    <Field id={id} label={t('blocks.reportBuilder.order.label')}>
      {(aria) => (
        <NativeSelect
          {...aria}
          testId="kn-report-builder-order"
          value={orderOf(dataset, by) ?? ''}
          onChange={(event) => {
            const dir = event.target.value === '' ? undefined : (event.target.value as Direction);
            store.edit((report) => orderBy(report, dataset.key, by, dir));
          }}
        >
          <option value="">{t('blocks.reportBuilder.order.none')}</option>
          <option value="asc">{t(`blocks.reportBuilder.order.${words}.asc`)}</option>
          <option value="desc">{t(`blocks.reportBuilder.order.${words}.desc`)}</option>
        </NativeSelect>
      )}
    </Field>
  );
}

const TOPS = [5, 10, 25, 50] as const;
const OWN_NUMBER = 'own';

/** How many groups stay, and whether the rest stand together (R13). */
function Keep({ dataset, index }: { readonly dataset: Groups; readonly index: number }): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const id = useId();
  const rows = dataset.rows?.length ?? 0;
  const { limit } = dataset;
  const listed = (TOPS as readonly number[]).includes(limit?.rows ?? 0);
  const [own, setOwn] = useState(limit !== undefined && !listed);
  const set = (next: Groups['limit'], whole = true): void =>
    store.edit((report) => changeDataset(report, dataset.key, { limit: next }), { whole });
  const kept = (count: number): NonNullable<Groups['limit']> => ({
    rows: count,
    ...(limit?.other === true ? { other: true } : {}),
  });
  return (
    <>
      {index > 0 ? null : (
        <>
          <Field id={`${id}-keep`} label={t('blocks.reportBuilder.keep.label')}>
            {(aria) => (
              <NativeSelect
                {...aria}
                testId="kn-report-builder-keep"
                value={own && limit !== undefined ? OWN_NUMBER : (limit?.rows ?? '')}
                onChange={(event) => {
                  const { value } = event.target;
                  setOwn(value === OWN_NUMBER);
                  if (value === '') set(undefined);
                  else set(kept(value === OWN_NUMBER ? (limit?.rows ?? 100) : Number(value)));
                }}
              >
                <option value="">{t('blocks.reportBuilder.keep.all')}</option>
                {TOPS.map((count) => (
                  <option key={count} value={count}>
                    {t('blocks.reportBuilder.keep.top', { count })}
                  </option>
                ))}
                <option value={OWN_NUMBER}>{t('blocks.reportBuilder.keep.own')}</option>
              </NativeSelect>
            )}
          </Field>
          {own && limit !== undefined ? (
            <WholeNumber
              id={`${id}-rows`}
              label={t('blocks.reportBuilder.keep.number')}
              testId="kn-report-builder-keep-number"
              value={limit.rows}
              least={1}
              most={1000}
              onChange={(count) => set(kept(count), false)}
            />
          ) : null}
          {limit === undefined ? null : (
            <Tick
              label={t('blocks.reportBuilder.keep.other')}
              testId="kn-report-builder-other"
              on={limit.other === true}
              onChange={(on) => set({ rows: limit.rows, ...(on ? { other: true } : {}) })}
            />
          )}
        </>
      )}
      {index < rows - 1 ? <Total dataset={dataset} total="subtotals" /> : null}
    </>
  );
}

function Tick({
  label,
  on,
  onChange,
  disabled = false,
  hint,
  testId,
}: {
  readonly label: string;
  readonly on: boolean;
  readonly onChange: (on: boolean) => void;
  readonly disabled?: boolean;
  readonly hint?: string | undefined;
  readonly testId: string;
}): ReactNode {
  const id = useId();
  return (
    <div className="flex items-start gap-2">
      <Checkbox
        id={id}
        testId={testId}
        checked={on}
        disabled={disabled}
        {...(hint === undefined ? {} : { 'aria-describedby': `${id}-hint` })}
        onCheckedChange={(checked) => onChange(checked === true)}
      />
      <div className="flex flex-col gap-0.5">
        <Label htmlFor={id}>{label}</Label>
        {hint === undefined ? null : (
          <span id={`${id}-hint`} className="text-muted-fg text-xs">
            {hint}
          </span>
        )}
      </div>
    </div>
  );
}

function Total({
  dataset,
  total,
}: {
  readonly dataset: Groups;
  readonly total: 'rows' | 'columns' | 'subtotals';
}): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const { report } = store;
  // A figure on the page shows this total: it goes when the figure does.
  const held = total !== 'subtotals' && report !== null && totalsShown(report).has(dataset.key);
  return (
    <Tick
      label={t(`blocks.reportBuilder.total.${total}`)}
      testId={`kn-report-builder-total-${total}`}
      on={dataset.totals?.includes(total) === true}
      disabled={held}
      hint={held ? t('blocks.reportBuilder.total.held') : undefined}
      onChange={(on) => store.edit((now) => showTotal(now, dataset.key, total, on))}
    />
  );
}

function AlsoShowBoxes({ dataset, value }: { readonly dataset: Groups; readonly value: string }): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const labels = useLabels();
  const values = entriesOf(dataset, 'values');
  const toggle = (form: AlsoShow, on: boolean): void => {
    const shown = shownAs(dataset, value, form);
    if (on) {
      store.attempt(
        (report) => alsoShow(report, dataset.key, value, form, true),
        t('blocks.reportBuilder.alsoShow.added', { name: t(`blocks.reportBuilder.alsoShow.${form}`) }),
      );
    } else if (shown !== undefined) {
      takeAway(store, t, { shelf: 'values', index: values.findIndex(({ key }) => key === shown.key) }, labels.nameOf);
    }
  };
  return (
    <fieldset data-testid="kn-report-builder-also-show" className="m-0 flex min-w-0 flex-col gap-1.5 border-0 p-0">
      <legend className="mb-1 font-medium text-sm">{t('blocks.reportBuilder.alsoShow.title')}</legend>
      {ALSO_SHOW.map((form) => (
        <Tick
          key={form}
          label={t(`blocks.reportBuilder.alsoShow.${form}`)}
          testId={`kn-report-builder-also-${form}`}
          on={shownAs(dataset, value, form) !== undefined}
          onChange={(on) => toggle(form, on)}
        />
      ))}
    </fieldset>
  );
}

function OwnFilter({
  dataset,
  value,
  set,
}: {
  readonly dataset: Groups;
  readonly value: FunctionValue;
  readonly set: SetEntry;
}): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const { report } = store;
  if (report === null) return null;
  const own = ownFilter(report, dataset.collection, value.filter);
  return (
    <details open={value.filter !== undefined}>
      <summary className="cursor-pointer font-medium text-sm">{t('blocks.reportBuilder.measure.only')}</summary>
      <div className="pt-2">
        <FilterEditor
          testId="kn-report-builder-own-filter"
          report={own}
          dataset={OWN}
          collection={dataset.collection}
          fields={store.fields()}
          asks={false}
          change={(change, whole) => set({ filter: filterOf(datasetAt(change(own), OWN)) }, whole)}
        />
      </div>
    </details>
  );
}

/** A list is cut at this many records unless the person says another number. */
const LIST_ROWS = 100;

/** What belongs to the data set and to no chip: its totals, or how long a list is. */
function DatasetSettings({ dataset }: { readonly dataset: Dataset }): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const id = useId();
  if (isRecords(dataset)) {
    const { limit } = dataset as Records;
    return (
      <>
        <h3 className="m-0 font-medium text-sm">{t('blocks.reportBuilder.list.title')}</h3>
        <WholeNumber
          id={id}
          label={t('blocks.reportBuilder.list.rows')}
          testId="kn-report-builder-list-rows"
          value={limit?.rows ?? LIST_ROWS}
          least={1}
          most={10_000}
          onChange={(rows) =>
            store.edit((report) => changeDataset(report, dataset.key, { limit: { rows } }), { whole: false })
          }
        />
      </>
    );
  }
  if (isBlend(dataset)) return <p className="m-0 text-muted-fg text-sm">{t('blocks.reportBuilder.inspector.blend')}</p>;
  if (!isGroups(dataset)) return null;
  const rows = (dataset.rows?.length ?? 0) > 0;
  const columns = (dataset.columns?.length ?? 0) > 0;
  return (
    <>
      <p className="m-0 text-muted-fg text-sm">{t('blocks.reportBuilder.inspector.hint')}</p>
      {rows || columns ? (
        <>
          <h3 className="m-0 font-medium text-sm">{t('blocks.reportBuilder.total.title')}</h3>
          {rows ? <Total dataset={dataset} total="rows" /> : null}
          {columns ? <Total dataset={dataset} total="columns" /> : null}
        </>
      ) : null}
    </>
  );
}
