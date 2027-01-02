/** A value made a metric of the workspace (kn-dev spec p11/07 R14), by whoever may write its setup. */
import { classifyError, fieldErrors, isApiError } from '@kn/sdk';
import { Button, Dialog, Field, Icon, Input, Textarea, useLocale } from '@kn/ui';
import { type ReactNode, useEffect, useId, useRef, useState } from 'react';
import { useBlocks } from '../context.tsx';
import { controlFor, fieldOf, movedDay } from '../filter/model.ts';
import { RecordName } from '../filter/Value.tsx';
import { formatValue } from '../format/value.ts';
import { useBuilder, useBuilderT } from './context.tsx';
import { operatorWords } from './Filters.tsx';
import { filterField } from './filters.ts';
import {
  LONGEST_NAME,
  METRIC_NAME,
  type Measured,
  type MetricAttempt,
  metricFrom,
  metricName,
  withMetric,
} from './metric-from-value.ts';
import { errorsOf, spotOf } from './problems.ts';
import type { CardField, Condition } from './types.ts';

type Made = Extract<MetricAttempt, { readonly metric: unknown }>;

/** Saves the value `value` of the open data set as a metric; off, with why, where it cannot be one. */
export function SaveAsMetric({ value, label }: { readonly value: string; readonly label: string }): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const { permissions } = useBlocks();
  const id = useId();
  const [open, setOpen] = useState<{ readonly made: Made; readonly label: string } | null>(null);
  const { dataset, report } = store;
  const may = permissions.systemPermissions.CUSTOMIZE_APPLICATION === true;
  if (!may || dataset === undefined || report === null) return null;
  // A blend has no collection, so no card to wait for.
  if (dataset.kind !== 'blend' && store.catalog() === null) return null;
  const attempt = metricFrom(report, dataset.key, value, store.fields());
  // What the checker finds wrong in the data set would be wrong in the metric.
  const wrong = errorsOf(store.checked?.problems ?? []).some(({ pointer }) => {
    const spot = spotOf(report, pointer);
    return 'dataset' in spot && spot.dataset === dataset.key;
  });
  const why = attempt.refused ?? (wrong ? 'problems' : undefined);
  const close = (): void => {
    setOpen(null);
    // To the value, not this button: that is off once the metric is used.
    requestAnimationFrame(() =>
      document.querySelector<HTMLElement>(`[data-chip="${CSS.escape(value)}"] [data-main]`)?.focus(),
    );
  };
  return (
    <div className="flex flex-col items-start gap-1">
      <Button
        size="sm"
        variant="ghost"
        testId="kn-report-builder-save-metric"
        disabled={why !== undefined}
        {...(why === undefined ? {} : { 'aria-describedby': `${id}-why` })}
        onClick={() => {
          if (attempt.refused !== undefined) return;
          setOpen({ made: attempt, label });
        }}
      >
        <Icon name="plus" />
        {t('blocks.reportBuilder.metric.save')}
      </Button>
      {why === undefined ? null : (
        <p id={`${id}-why`} data-testid="kn-report-builder-save-metric-why" className="m-0 text-muted-fg text-xs">
          {t(`blocks.reportBuilder.metric.no.${why}`)}
        </p>
      )}
      {open === null ? null : <MetricDialog dataset={dataset.key} value={value} {...open} onClose={close} />}
    </div>
  );
}

interface Wrong {
  readonly name?: string | undefined;
  readonly displayName?: string | undefined;
  readonly description?: string | undefined;
  /** What belongs to none of the three. */
  readonly rest?: string | undefined;
}

function MetricDialog({
  dataset,
  value,
  made,
  label: start,
  onClose,
}: {
  readonly dataset: string;
  readonly value: string;
  readonly made: Made;
  readonly label: string;
  readonly onClose: () => void;
}): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const id = useId();
  const taken = store.catalog()?.card.metrics.map(({ name }) => name) ?? [];
  const [label, setLabel] = useState(start);
  /** What the person wrote; until then the name follows the label. */
  const [own, setOwn] = useState<string | null>(null);
  const [description, setDescription] = useState('');
  const [saving, setSaving] = useState(false);
  const [wrong, setWrong] = useState<Wrong>({});
  const [saved, setSaved] = useState<string | null>(null);
  const use = useRef<HTMLButtonElement>(null);
  const name = own ?? metricName(label, taken);
  const misnamed = !METRIC_NAME.test(name);
  const ready = !saving && !misnamed && label.trim() !== '';
  useEffect(() => {
    if (saved !== null) use.current?.focus();
  }, [saved]);

  const save = async (): Promise<void> => {
    if (!ready) return;
    setSaving(true);
    setWrong({});
    const about = description.trim();
    try {
      await store.saveMetric({
        ...made.metric,
        name,
        displayName: label.trim(),
        ...(about === '' ? {} : { description: about }),
      });
      setSaved(name);
    } catch (error) {
      setWrong(wrongOf(error, t('blocks.reportBuilder.metric.taken'), t('blocks.reportBuilder.metric.failed')));
    } finally {
      setSaving(false);
    }
  };

  if (saved !== null) {
    return (
      <Dialog
        open
        onOpenChange={onClose}
        testId="kn-report-builder-metric"
        title={t('blocks.reportBuilder.metric.saved')}
        description={t('blocks.reportBuilder.metric.savedHint', { name: label.trim() })}
        footer={
          <>
            <Button variant="secondary" testId="kn-report-builder-metric-keep" onClick={onClose}>
              {t('blocks.reportBuilder.metric.keep')}
            </Button>
            <Button
              ref={use}
              testId="kn-report-builder-metric-use"
              onClick={() => {
                store.edit((report) => withMetric(report, dataset, value, saved), {
                  say: t('blocks.reportBuilder.metric.used', { name: label.trim() }),
                });
                onClose();
              }}
            >
              {t('blocks.reportBuilder.metric.use')}
            </Button>
          </>
        }
      />
    );
  }
  return (
    <Dialog
      open
      onOpenChange={onClose}
      testId="kn-report-builder-metric"
      title={t('blocks.reportBuilder.metric.save')}
      description={t('blocks.reportBuilder.metric.hint')}
      footer={
        <>
          <Button variant="secondary" onClick={onClose}>
            {t('blocks.reportBuilder.cancel')}
          </Button>
          <Button
            testId="kn-report-builder-metric-save"
            disabled={!ready}
            aria-busy={saving || undefined}
            onClick={() => void save()}
          >
            {t('blocks.reportBuilder.save')}
          </Button>
        </>
      }
    >
      <form
        className="flex flex-col gap-3"
        onSubmit={(event) => {
          event.preventDefault();
          void save();
        }}
      >
        <Field id={`${id}-label`} label={t('blocks.reportBuilder.chip.label')} required error={wrong.displayName}>
          {(aria) => (
            <Input
              {...aria}
              testId="kn-report-builder-metric-label"
              maxLength={255}
              value={label}
              onChange={(event) => setLabel(event.target.value)}
            />
          )}
        </Field>
        <Field
          id={`${id}-name`}
          label={t('blocks.reportBuilder.metric.name')}
          description={t('blocks.reportBuilder.metric.nameHint')}
          required
          error={misnamed ? t('blocks.reportBuilder.metric.nameWrong') : wrong.name}
        >
          {(aria) => (
            <Input
              {...aria}
              testId="kn-report-builder-metric-name"
              maxLength={LONGEST_NAME}
              value={name}
              onChange={(event) => {
                setOwn(event.target.value);
                setWrong(({ name: _, ...others }) => others);
              }}
            />
          )}
        </Field>
        <Field id={`${id}-description`} label={t('blocks.reportBuilder.description')} error={wrong.description}>
          {(aria) => (
            <Textarea
              {...aria}
              rows={2}
              maxLength={2000}
              value={description}
              onChange={(event) => setDescription(event.target.value)}
            />
          )}
        </Field>
        <Said made={made} />
        {wrong.rest === undefined ? null : (
          <p role="alert" data-testid="kn-report-builder-metric-failed" className="m-0 text-danger text-sm">
            {wrong.rest}
          </p>
        )}
        {/* Enter saves from a field; the button that does stands in the footer. */}
        <button type="submit" hidden disabled={!ready} />
      </form>
    </Dialog>
  );
}

/** A refusal where it belongs: a name that is taken at the name, the server's words at their field. */
function wrongOf(error: unknown, taken: string, failed: string): Wrong {
  if (classifyError(error) === 'unique-violation') return { name: taken };
  if (!isApiError(error) || error.errors.length === 0) return { rest: failed };
  const { fields, summary } = fieldErrors(error);
  const { name, displayName, description, ...others } = fields;
  const said = (texts: readonly string[] | undefined): string | undefined =>
    texts === undefined || texts.length === 0 ? undefined : texts.join(' ');
  const rest = [...Object.values(others).flat(), ...summary].filter((text) => text !== '');
  const wrong = {
    name: said(name),
    displayName: said(displayName),
    description: said(description),
    rest: said(rest),
  };
  return Object.values(wrong).every((text) => text === undefined) ? { rest: failed } : wrong;
}

/** What the metric will hold, in words: nothing of it is changed here. */
function Said({ made: { metric, measured, conditions, period } }: { readonly made: Made }): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const fields = store.fields();
  const nameOf = (path: string): string => fields.find((field) => field.path === path)?.label ?? path;
  return (
    <dl data-testid="kn-report-builder-metric-said" className="m-0 flex flex-col gap-2 rounded-md bg-muted p-3 text-sm">
      <Row title={t('blocks.reportBuilder.metric.measure')}>
        {measured.map((one, index) => (
          // biome-ignore lint/suspicious/noArrayIndexKey: the two sides of a ratio may be equal; their place is their identity.
          <div key={index}>
            {index === 0 ? null : <div>{t('blocks.reportBuilder.metric.dividedBy')}</div>}
            <MeasuredWords {...one} fields={fields} />
          </div>
        ))}
      </Row>
      <Row title={t('blocks.reportBuilder.metric.filter')}>
        {conditions.length === 0 ? (
          t('blocks.reportBuilder.metric.noFilter')
        ) : (
          <Conditions conditions={conditions} fields={fields} />
        )}
      </Row>
      <Row title={t('blocks.reportBuilder.metric.date')}>
        {metric.timeField === undefined ? t('blocks.reportBuilder.metric.noDate') : nameOf(metric.timeField)}
        {period ? <p className="m-0 text-muted-fg text-xs">{t('blocks.reportBuilder.metric.period')}</p> : null}
      </Row>
      <Row title={t('blocks.reportBuilder.metric.dimensions')}>
        {metric.dimensions.length === 0
          ? t('blocks.reportBuilder.metric.noDimensions')
          : metric.dimensions.map(({ field }) => nameOf(field)).join(', ')}
      </Row>
    </dl>
  );
}

const Row = ({ title, children }: { readonly title: string; readonly children: ReactNode }): ReactNode => (
  <div>
    <dt className="text-muted-fg text-xs">{title}</dt>
    <dd className="m-0">{children}</dd>
  </div>
);

function MeasuredWords({
  value: { fn, field: path },
  conditions,
  fields,
}: Measured & { readonly fields: readonly CardField[] }): ReactNode {
  const t = useBuilderT();
  const field = path === undefined ? undefined : fieldOf(fields, path);
  const how = t(`blocks.reportBuilder.fn.${field?.type.startsWith('date') ? `day.${fn}` : fn}`);
  return (
    <>
      {path === undefined ? how : t('blocks.reportBuilder.metric.of', { how, name: field?.label ?? path })}
      {conditions.length === 0 ? null : <Conditions conditions={conditions} fields={fields} />}
    </>
  );
}

function Conditions({
  conditions,
  fields,
}: {
  readonly conditions: readonly Condition[];
  readonly fields: readonly CardField[];
}): ReactNode {
  return (
    <ul className="m-0 list-disc ps-4">
      {conditions.map((condition) => (
        <ConditionWords
          key={JSON.stringify(condition)}
          condition={condition}
          field={fieldOf(fields, condition.field)}
        />
      ))}
    </ul>
  );
}

function ConditionWords({
  condition: { field: path, op, value },
  field,
}: {
  readonly condition: Condition;
  readonly field: CardField | undefined;
}): ReactNode {
  const t = useBuilderT();
  const locale = useLocale() ?? 'en';
  const known = field === undefined ? { type: 'text' as const } : filterField(field);
  const control = controlFor(known, op);
  // An instant is said in UTC, the zone it is kept in; a day has none.
  const moment = (text: string): string =>
    formatValue(text, { kind: text.length > 10 ? 'datetime' : 'date' }, { locale, timeZone: 'UTC' });
  const words = (): ReactNode => {
    if (control === 'boolean') return t(`blocks.filterBuilder.${String(value)}`);
    if (control === 'range') {
      const { from, to } = value as unknown as { readonly from: string; readonly to: string };
      // A range ends before its `to`; a person names its last day.
      return t('blocks.reportBuilder.metric.between', {
        first: moment(from),
        last: moment(to.length > 10 ? to : movedDay(to, -1)),
      });
    }
    const given = (Array.isArray(value) ? value : [value]).map(String);
    if (control === 'reference' && field?.target !== undefined) {
      const { target } = field;
      return given.map((one, index) => (
        <span key={one}>
          {index === 0 ? null : ', '}
          <RecordName target={target} id={one} />
        </span>
      ));
    }
    const said = (one: string): string =>
      control === 'moment' ? moment(one) : (field?.options?.find((option) => option.value === one)?.label ?? one);
    return given.map(said).join(', ');
  };
  return (
    <li>
      {field?.label ?? path}{' '}
      {control === 'flag' ? (
        t(`blocks.reportBuilder.flag.${String(value)}`)
      ) : (
        <>
          {t(operatorWords(op, known))} {words()}
        </>
      )}
    </li>
  );
}
