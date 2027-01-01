/** A block's settings, in the words of the data (kn-dev spec p11/04 R22, R23, R26–R29); the page's own when none is selected. */
import { Button, Checkbox, cn, Field, Icon, Input, Label, NativeSelect, Textarea } from '@kn/ui';
import { lazy, type ReactNode, Suspense, useContext, useId } from 'react';
import { EMPTY_DOCUMENT, isRichTextDocument } from '../richText.ts';
import { CoreRuntimeContext } from '../view-runtime/runtime.ts';
import { useBuilder, useBuilderT } from './context.tsx';
import { useDatasetName } from './DatasetMenu.tsx';
import {
  acrossOf,
  asKind,
  blockAt,
  CHART_KINDS,
  type ChartKind,
  changeBlock,
  chartData,
  chartKindOf,
  chartShape,
  datasetOf,
  figure,
  figureOf,
  idsIn,
  keysIn,
  mayRefer,
  mayStack,
  newTab,
  overDataset,
  seriesOf,
  shownColumns,
  tableColumn,
  valuesOf,
} from './layout.ts';
import { type Block, type Dataset, isGroups, type Shape } from './types.ts';

const RichTextEditor = lazy(async () => ({ default: (await import('../RichTextEditor.tsx')).RichTextEditor }));

type Props = Readonly<Record<string, unknown>>;
/** A change of the block's props; typing joins what was typed before. */
type Change = (props: Props, whole?: boolean) => void;

interface PartProps {
  readonly block: Block;
  readonly change: Change;
}

const textOf = (value: unknown): string => (typeof value === 'string' ? value : '');

export function BlockInspector(): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const { block: id } = store.state;
  const block = id === null ? undefined : blockAt(store.blocks, id);
  if (block === undefined) return <PageSettings />;
  const change: Change = (props, whole = true) =>
    store.arrange(
      (blocks) => {
        const held = { schemaVersion: 1, datasets: [], layout: { nodes: blocks } } as never;
        return (changeBlock(held, block.id, props) as { layout?: { nodes: readonly Block[] } }).layout?.nodes ?? blocks;
      },
      { whole },
    );
  return (
    <section
      key={block.id}
      data-testid="kn-report-builder-block-settings"
      aria-label={t('blocks.reportBuilder.block.settings')}
      className="flex min-w-0 flex-col gap-4"
    >
      <h3 className="m-0 font-medium text-sm">{t(`blocks.reportBuilder.block.${block.type.replace('kn.', '')}`)}</h3>
      <Settings block={block} change={change} />
    </section>
  );
}

function Settings({ block, change }: PartProps): ReactNode {
  const t = useBuilderT();
  switch (block.type) {
    case 'kn.stat':
      return (
        <>
          <Heading block={block} change={change} prop="label" />
          <Data block={block} change={change} />
          <Figure block={block} change={change} />
        </>
      );
    case 'kn.chart':
      return (
        <>
          <Heading block={block} change={change} prop="title" />
          <Data block={block} change={change} />
          <Chart block={block} change={change} />
        </>
      );
    case 'kn.data-table':
      return (
        <>
          <Heading block={block} change={change} prop="label" />
          <Data block={block} change={change} />
          <Columns block={block} change={change} />
        </>
      );
    case 'kn.pivot':
      return (
        <>
          <Heading block={block} change={change} prop="title" />
          <Data block={block} change={change} />
          <Choice
            label={t('blocks.reportBuilder.shading.label')}
            testId="kn-report-builder-shading"
            value={textOf(block.props.shading) || 'none'}
            options={['none', 'size', 'change'].map((value) => ({
              value,
              label: t(`blocks.reportBuilder.shading.${value}`),
            }))}
            onChange={(shading) => change({ shading: shading === 'none' ? undefined : shading })}
          />
        </>
      );
    case 'kn.text':
      return <Words block={block} change={change} />;
    case 'kn.card':
      return (
        <>
          <Heading block={block} change={change} prop="title" />
          <Text
            label={t('blocks.reportBuilder.description')}
            value={textOf(block.props.description)}
            most={500}
            onChange={(description) => change({ description }, false)}
          />
        </>
      );
    case 'kn.section':
      return <Heading block={block} change={change} prop="title" />;
    case 'kn.tabs':
      return <Tabs block={block} change={change} />;
    case 'kn.tab':
      return <Heading block={block} change={change} prop="label" needed />;
    default:
      return <p className="m-0 text-muted-fg text-sm">{t('blocks.reportBuilder.block.noSettings')}</p>;
  }
}

function Text({
  label,
  value,
  most,
  placeholder,
  testId,
  onChange,
}: {
  readonly label: string;
  readonly value: string;
  readonly most: number;
  readonly placeholder?: string;
  readonly testId?: string;
  readonly onChange: (value: string | undefined) => void;
}): ReactNode {
  const id = useId();
  return (
    <Field id={id} label={label}>
      {(aria) => (
        <Input
          {...aria}
          {...(testId === undefined ? {} : { testId })}
          maxLength={most}
          value={value}
          {...(placeholder === undefined ? {} : { placeholder })}
          onChange={(event) => onChange(event.target.value === '' ? undefined : event.target.value)}
        />
      )}
    </Field>
  );
}

function Heading({
  block,
  change,
  prop,
  needed = false,
}: PartProps & { readonly prop: 'title' | 'label'; readonly needed?: boolean }): ReactNode {
  const t = useBuilderT();
  return (
    <Text
      label={t('blocks.reportBuilder.title')}
      testId="kn-report-builder-block-title"
      most={200}
      value={textOf(block.props[prop])}
      onChange={(next) => {
        // A figure, a table and a tab are named by it: it is never empty.
        if (next !== undefined || !(needed || prop === 'label')) change({ [prop]: next }, false);
      }}
    />
  );
}

interface Option {
  readonly value: string;
  readonly label: string;
}

function Choice({
  label,
  value,
  options,
  testId,
  onChange,
}: {
  readonly label: string;
  readonly value: string;
  readonly options: readonly Option[];
  readonly testId: string;
  readonly onChange: (value: string) => void;
}): ReactNode {
  const id = useId();
  return (
    <Field id={id} label={label}>
      {(aria) => (
        <NativeSelect {...aria} testId={testId} value={value} onChange={(event) => onChange(event.target.value)}>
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

function Tick({
  label,
  on,
  testId,
  disabled = false,
  onChange,
}: {
  readonly label: string;
  readonly on: boolean;
  readonly testId?: string;
  readonly disabled?: boolean;
  readonly onChange: (on: boolean) => void;
}): ReactNode {
  const id = useId();
  return (
    <div className="flex items-center gap-2">
      <Checkbox
        id={id}
        {...(testId === undefined ? {} : { testId })}
        checked={on}
        disabled={disabled}
        onCheckedChange={(checked) => onChange(checked === true)}
      />
      <Label htmlFor={id}>{label}</Label>
    </div>
  );
}

/** The block's data set and its shape, as the last check read it. */
function useData(block: Block): { readonly dataset: Dataset | undefined; readonly shape: Shape | undefined } {
  const store = useBuilder();
  const key = datasetOf(block);
  return {
    dataset: store.report?.datasets.find((one) => one.key === key),
    shape: key === undefined ? undefined : store.shape(key),
  };
}

const compares = (dataset: Dataset | undefined): boolean =>
  dataset !== undefined && isGroups(dataset) && dataset.compare !== undefined;

function Data({ block, change }: PartProps): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const nameOf = useDatasetName();
  const datasets = store.report?.datasets ?? [];
  if (datasets.length < 2) return null;
  return (
    <Choice
      label={t('blocks.reportBuilder.dataset.label')}
      testId="kn-report-builder-block-dataset"
      value={datasetOf(block) ?? ''}
      options={datasets.map((one) => ({ value: one.key, label: nameOf(one) }))}
      onChange={(key) => {
        const dataset = datasets.find((one) => one.key === key);
        const shape = store.shape(key);
        const props =
          dataset === undefined || shape === undefined
            ? undefined
            : overDataset(block, shape, nameOf(dataset), compares(dataset));
        if (props === undefined) {
          const name = t(`blocks.reportBuilder.block.${block.type.replace('kn.', '')}`);
          store.warn(t('blocks.reportBuilder.cannotDraw', { name }));
        } else change(props);
      }}
    />
  );
}

function Figure({ block, change }: PartProps): ReactNode {
  const t = useBuilderT();
  const { dataset, shape } = useData(block);
  if (shape === undefined) return null;
  const compared = compares(dataset);
  const value = figureOf(block) ?? '';
  return (
    <>
      <Choice
        label={t('blocks.reportBuilder.figure.value')}
        testId="kn-report-builder-figure-value"
        value={value}
        options={shape.values.map(({ key, label }) => ({ value: key, label }))}
        onChange={(next) => change(figure(shape, next, compared))}
      />
      {compared ? (
        <>
          <Tick
            label={t('blocks.reportBuilder.figure.compare')}
            on={block.props.compare !== undefined}
            onChange={(on) => change({ compare: on ? figure(shape, value, true).compare : undefined })}
          />
          <Choice
            label={t('blocks.reportBuilder.figure.good')}
            testId="kn-report-builder-figure-good"
            value={textOf(block.props.goodDirection) || 'up'}
            options={['up', 'down', 'none'].map((way) => ({
              value: way,
              label: t(`blocks.reportBuilder.figure.good.${way}`),
            }))}
            onChange={(goodDirection) => change({ goodDirection })}
          />
        </>
      ) : null}
    </>
  );
}

const ICONS: Readonly<Record<ChartKind, string>> = {
  line: 'chart-line',
  column: 'chart-column',
  bar: 'chart-bar',
  area: 'chart-area',
  share: 'chart-pie',
  scatter: 'chart-scatter',
};
const NONE = '';

function Chart({ block, change }: PartProps): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const runtime = useContext(CoreRuntimeContext);
  const { shape } = useData(block);
  if (shape === undefined) return null;
  const kind = chartKindOf(block);
  const { figures } = store.state.runs;
  const result =
    figures?.dataset === shape.key ? figures.result.datasets.find(({ key }) => key === shape.key) : undefined;
  const asked = chartShape(shape, result);
  const suggestion = runtime === null ? null : runtime.chartSuggest(asked as never);
  const offers = new Map(suggestion?.offers.map((offer) => [offer.kind as string, offer.why]) ?? []);
  const best = suggestion?.offers.find(({ why }) => why === null)?.kind;
  const keys = keysIn(shape);
  const across = acrossOf(block) ?? keys[0]?.key ?? '';
  const series = seriesOf(block);
  const values = valuesOf(block);
  const set = (next: { across?: string; series?: string | undefined; values?: readonly string[] }): void =>
    change(chartData(shape, { across, series, values, ...next }, kind));
  const single = kind === 'share' || (kind !== 'scatter' && series !== undefined);
  const { stacked, reference } = block.props;
  const why = offers.get(kind) ?? null;
  return (
    <>
      <fieldset data-testid="kn-report-builder-kinds" className="m-0 flex flex-col gap-2 border-0 p-0">
        <legend className="mb-1 font-medium text-sm">{t('blocks.reportBuilder.chart.kind')}</legend>
        <div className="grid grid-cols-3 gap-1.5">
          {CHART_KINDS.map((one) => {
            const off = offers.get(one) ?? null;
            return (
              <Button
                key={one}
                size="sm"
                variant={one === kind ? 'primary' : 'secondary'}
                aria-pressed={one === kind}
                disabled={off !== null && one !== kind}
                testId={`kn-report-builder-kind-${one}`}
                className="h-auto flex-col gap-1 py-1.5"
                {...(off === null ? {} : { title: t(`blocks.reportBuilder.chart.why.${off}`) })}
                onClick={() => change(asKind(block, one, shape))}
              >
                <Icon name={ICONS[one]} />
                {t(`blocks.reportBuilder.chart.${one}`)}
              </Button>
            );
          })}
        </div>
        {best === undefined || suggestion === null ? null : (
          <p data-testid="kn-report-builder-best" className="m-0 text-muted-fg text-xs">
            {t(
              asked.groups === undefined
                ? 'blocks.reportBuilder.chart.fits'
                : `blocks.reportBuilder.chart.best.${suggestion.reason}`,
              {
                kind: t(`blocks.reportBuilder.chart.${best}`),
                groups: asked.groups ?? 0,
                series: asked.series ?? 0,
                across: keys[0]?.label ?? '',
              },
            )}
          </p>
        )}
        <OffKinds offers={offers} />
        {why === null ? null : <p className="m-0 text-danger text-xs">{t(`blocks.reportBuilder.chart.why.${why}`)}</p>}
      </fieldset>
      {kind === 'scatter' ? (
        [0, 1].map((place) => (
          <Choice
            key={place}
            label={t(place === 0 ? 'blocks.reportBuilder.chart.valueAcross' : 'blocks.reportBuilder.chart.valueUp')}
            testId={`kn-report-builder-scatter-${place}`}
            value={values[place] ?? ''}
            options={shape.values.map(({ key, label }) => ({ value: key, label }))}
            onChange={(next) => {
              const other = values[1 - place] ?? '';
              // Choosing the other's value trades places.
              const own = next === other ? (values[place] ?? '') : other;
              set({ values: place === 0 ? [next, own] : [own, next] });
            }}
          />
        ))
      ) : (
        <Choice
          label={t('blocks.reportBuilder.chart.across')}
          testId="kn-report-builder-across"
          value={across}
          options={keys.map(({ key, label }) => ({ value: key, label }))}
          onChange={(next) => set({ across: next, series: next === series ? across : series })}
        />
      )}
      {kind === 'share' || keys.length < 2 ? null : (
        <Choice
          label={t(kind === 'scatter' ? 'blocks.reportBuilder.chart.color' : 'blocks.reportBuilder.chart.onePer')}
          testId="kn-report-builder-series"
          value={series ?? NONE}
          options={[
            { value: NONE, label: t('blocks.reportBuilder.chart.noSeries') },
            ...keys.filter(({ key }) => key !== across).map(({ key, label }) => ({ value: key, label })),
          ]}
          onChange={(next) => set({ series: next === NONE ? undefined : next })}
        />
      )}
      {kind === 'scatter' ? null : single ? (
        <Choice
          label={t('blocks.reportBuilder.figure.value')}
          testId="kn-report-builder-chart-value"
          value={values[0] ?? ''}
          options={shape.values.map(({ key, label }) => ({ value: key, label }))}
          onChange={(next) => set({ values: [next] })}
        />
      ) : (
        <fieldset data-testid="kn-report-builder-chart-values" className="m-0 flex flex-col gap-1.5 border-0 p-0">
          <legend className="mb-1 font-medium text-sm">{t('blocks.reportBuilder.shelf.values')}</legend>
          {shape.values.map(({ key, label }) => (
            <Tick
              key={key}
              label={label}
              on={values.includes(key)}
              // The last one stays: a chart of nothing draws nothing.
              disabled={values.length === 1 && values[0] === key}
              onChange={(on) =>
                set({
                  values: shape.values.map((one) => one.key).filter((one) => (one === key ? on : values.includes(one))),
                })
              }
            />
          ))}
        </fieldset>
      )}
      {mayStack(block) ? (
        <Choice
          label={t('blocks.reportBuilder.stack.label')}
          testId="kn-report-builder-stacked"
          value={stacked === 'percent' ? 'percent' : stacked === true ? 'on' : 'off'}
          options={['off', 'on', 'percent'].map((value) => ({
            value,
            label: t(`blocks.reportBuilder.stack.${value}`),
          }))}
          onChange={(next) => change({ stacked: next === 'percent' ? 'percent' : next === 'on' ? true : undefined })}
        />
      ) : null}
      {mayRefer(block) ? <Reference reference={reference} label={block.props.referenceLabel} change={change} /> : null}
      <Choice
        label={t('blocks.reportBuilder.height.label')}
        testId="kn-report-builder-height"
        value={textOf(block.props.height) || 'md'}
        options={['sm', 'md', 'lg'].map((value) => ({ value, label: t(`blocks.reportBuilder.height.${value}`) }))}
        onChange={(height) => change({ height: height === 'md' ? undefined : height })}
      />
      <Choice
        label={t('blocks.reportBuilder.drill.label')}
        testId="kn-report-builder-drill"
        value={block.props.drill === true ? 'records' : 'nothing'}
        options={['records', 'nothing'].map((value) => ({ value, label: t(`blocks.reportBuilder.drill.${value}`) }))}
        onChange={(next) => change({ drill: next === 'records' ? true : undefined })}
      />
    </>
  );
}

/** Why a kind is off, in text: a disabled button is not reached with the keyboard (R23). */
function OffKinds({ offers }: { readonly offers: ReadonlyMap<string, string | null> }): ReactNode {
  const t = useBuilderT();
  const off = CHART_KINDS.flatMap((kind) => {
    const why = offers.get(kind) ?? null;
    return why === null ? [] : [{ kind, why }];
  });
  if (off.length === 0) return null;
  return (
    <ul data-testid="kn-report-builder-off" className="m-0 flex list-none flex-col gap-0.5 p-0 text-muted-fg text-xs">
      {off.map(({ kind, why }) => (
        <li key={kind}>
          {t('blocks.reportBuilder.chart.off', {
            kind: t(`blocks.reportBuilder.chart.${kind}`),
            why: t(`blocks.reportBuilder.chart.why.${why}`),
          })}
        </li>
      ))}
    </ul>
  );
}

function Reference({
  reference,
  label,
  change,
}: {
  readonly reference: unknown;
  readonly label: unknown;
  readonly change: Change;
}): ReactNode {
  const t = useBuilderT();
  const id = useId();
  const mode = reference === 'average' ? 'average' : typeof reference === 'number' ? 'number' : 'none';
  return (
    <>
      <Choice
        label={t('blocks.reportBuilder.reference.label')}
        testId="kn-report-builder-reference"
        value={mode}
        options={['none', 'average', 'number'].map((value) => ({
          value,
          label: t(`blocks.reportBuilder.reference.${value}`),
        }))}
        onChange={(next) =>
          change({
            reference: next === 'average' ? 'average' : next === 'number' ? 0 : undefined,
            ...(next === 'none' ? { referenceLabel: undefined } : {}),
          })
        }
      />
      {mode === 'number' ? (
        <Field id={id} label={t('blocks.reportBuilder.reference.at')}>
          {(aria) => (
            <Input
              {...aria}
              type="number"
              step="any"
              testId="kn-report-builder-reference-at"
              value={reference as number}
              onChange={(event) => change({ reference: Number(event.target.value) || 0 }, false)}
            />
          )}
        </Field>
      ) : null}
      {mode === 'none' ? null : (
        <Text
          label={t('blocks.reportBuilder.reference.name')}
          most={200}
          value={textOf(label)}
          onChange={(referenceLabel) => change({ referenceLabel }, false)}
        />
      )}
    </>
  );
}

function Columns({ block, change }: PartProps): ReactNode {
  const t = useBuilderT();
  const { shape } = useData(block);
  if (shape === undefined) return null;
  const all = [...keysIn(shape), ...shape.values];
  const shown = shownColumns(block);
  return (
    <fieldset className="m-0 flex flex-col gap-1.5 border-0 p-0">
      <legend className="mb-1 font-medium text-sm">{t('blocks.reportBuilder.shelf.fields')}</legend>
      {all.map(({ key, label }) => (
        <Tick
          key={key}
          label={label}
          on={shown.includes(key)}
          disabled={shown.length === 1 && shown[0] === key}
          onChange={(on) => {
            const kept = (block.props.columns as readonly { readonly path: readonly string[] }[]) ?? [];
            change({
              columns: on
                ? all
                    .filter((one) => one.key === key || shown.includes(one.key))
                    .map((one) => kept.find(({ path }) => path[0] === one.key) ?? tableColumn(shape, one.key))
                : kept.filter(({ path }) => path[0] !== key),
            });
          }}
        />
      ))}
    </fieldset>
  );
}

function Words({ block, change }: PartProps): ReactNode {
  const t = useBuilderT();
  const id = useId();
  const { content } = block.props;
  return (
    <Field id={id} label={t('blocks.reportBuilder.words.label')} description={t('blocks.reportBuilder.words.note')}>
      {(aria) => (
        <Suspense fallback={null}>
          <RichTextEditor
            aria={aria}
            testId="kn-report-builder-words"
            value={isRichTextDocument(content) ? content : EMPTY_DOCUMENT}
            disabled={false}
            onBlur={undefined}
            onChange={(next) => change({ content: next }, false)}
          />
        </Suspense>
      )}
    </Field>
  );
}

function Tabs({ block, change }: PartProps): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const tabs = (block.slots?.tabs ?? []) as readonly Block[];
  const add = (): void => {
    const label = t('blocks.reportBuilder.newTab', { n: tabs.length + 1 });
    const tab = newTab(block, label, t('blocks.reportBuilder.newText'), idsIn(store.blocks));
    const into = (blocks: readonly Block[]): readonly Block[] =>
      blocks.map((one) => {
        const slots = (one.slots ?? {}) as Readonly<Record<string, readonly Block[]>>;
        if (one.id === block.id) return { ...one, slots: { ...slots, tabs: [...(slots.tabs ?? []), tab] } } as Block;
        if (one.slots === undefined) return one;
        return {
          ...one,
          slots: Object.fromEntries(Object.entries(slots).map(([name, inner]) => [name, into(inner)])),
        } as Block;
      });
    store.arrange(into, { say: t('blocks.reportBuilder.stage.added', { name: label }) });
  };
  return (
    <>
      <Heading block={block} change={change} prop="label" />
      <ol className="m-0 flex list-none flex-col gap-1 p-0">
        {tabs.map((tab) => (
          <li key={tab.id}>
            <Button size="sm" variant="ghost" onClick={() => store.choose(tab.id)}>
              <Icon name="pencil" />
              {textOf(tab.props.label)}
            </Button>
          </li>
        ))}
      </ol>
      <Button size="sm" variant="secondary" className="self-start" testId="kn-report-builder-add-tab" onClick={add}>
        <Icon name="plus" />
        {t('blocks.reportBuilder.addTab')}
      </Button>
    </>
  );
}

/** What belongs to the page and to no block: the model's summary (kn-dev spec p11/03 R29). */
function PageSettings(): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const id = useId();
  const summary = store.report?.summary;
  const on = summary?.enabled === true;
  const set = (next: unknown, whole = true): void =>
    store.edit((report) => ({ ...report, summary: next }) as typeof report, { whole });
  return (
    <section aria-label={t('blocks.reportBuilder.page.title')} className="flex flex-col gap-4">
      <p className="m-0 text-muted-fg text-sm">{t('blocks.reportBuilder.page.hint')}</p>
      <h3 className={cn('m-0 font-medium text-sm')}>{t('blocks.reportBuilder.page.title')}</h3>
      <Tick
        label={t('blocks.reportBuilder.page.summary')}
        testId="kn-report-builder-summary"
        on={on}
        onChange={(next) => set({ ...summary, enabled: next })}
      />
      {on ? (
        <Field id={id} label={t('blocks.reportBuilder.page.instructions')}>
          {(aria) => (
            <Textarea
              {...aria}
              rows={3}
              maxLength={500}
              value={summary?.instructions ?? ''}
              onChange={(event) => {
                const { instructions: _, ...rest } = { ...summary, enabled: true } as Record<string, unknown>;
                set({ ...rest, ...(event.target.value === '' ? {} : { instructions: event.target.value }) }, false);
              }}
            />
          )}
        </Field>
      ) : null}
    </section>
  );
}
