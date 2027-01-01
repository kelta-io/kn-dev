// A report's page as its builder edits it (kn-dev spec p11/04 R21-R23). A block's settings speak of the
// data; the paths they stand for (reports spec R41) are written and read here and nowhere else.
import { BLOCKS, type BlockType } from './blocks.ts';
import { freeId } from './keys.ts';
import { changeDataset, datasetAt, entriesOf, layoutOf, patched } from './model.ts';
import { breaksAmong } from './paper.ts';
import {
  type Block,
  type Checked,
  type Column,
  type Dataset,
  isBlend,
  isGroups,
  isRecords,
  type Report,
  type ResultDataset,
  type Shape,
} from './types.ts';

type Props = Readonly<Record<string, unknown>>;
type Path = readonly (string | number)[];

const slotsOf = (block: Block): Readonly<Record<string, readonly Block[]>> =>
  (block.slots ?? {}) as Readonly<Record<string, readonly Block[]>>;

/** Every block, parents first. */
export function* blocksIn(blocks: readonly Block[]): Generator<Block> {
  for (const block of blocks) {
    yield block;
    for (const inner of Object.values(slotsOf(block))) yield* blocksIn(inner);
  }
}

const withSlots = (block: Block, slots: Readonly<Record<string, readonly Block[]>>): Block =>
  (Object.keys(slots).length === 0 ? patched(block, { slots: undefined }) : { ...block, slots }) as Block;

/**
 * The blocks with each changed by `change`, innermost first; one it takes out goes, and with `tidy` a
 * holder that held something and is left empty goes too.
 */
function mapped(blocks: readonly Block[], change: (block: Block) => Block | undefined): Block[] {
  return blocks.flatMap((block) => {
    const before = slotsOf(block);
    const slots = Object.fromEntries(
      Object.entries(before)
        .map(([name, inner]) => [name, mapped(inner, change)] as const)
        .filter(([, inner]) => inner.length > 0),
    );
    const emptied = Object.keys(before).length > 0 && Object.keys(slots).length === 0;
    if (emptied) return [];
    const next = change(block.slots === undefined ? block : withSlots(block, slots));
    return next === undefined ? [] : [next];
  });
}

export const setLayout = (report: Report, blocks: readonly Block[] | null): Report =>
  patched(report, { layout: blocks === null ? undefined : { ...report.layout, nodes: blocks } });

export const blockAt = (blocks: readonly Block[], id: string): Block | undefined => {
  for (const block of blocksIn(blocks)) if (block.id === id) return block;
  return undefined;
};

export function changeBlock(report: Report, id: string, change: Props): Report {
  const blocks = layoutOf(report);
  return blocks === null
    ? report
    : setLayout(
        report,
        mapped(blocks, (block) => (block.id === id ? { ...block, props: patched(block.props, change) } : block)),
      );
}

// ---- automatic (R21) ---------------------------------------------------------------------------

/** The automatic blocks of every data set, in the page's order. */
export const automaticBlocks = (report: Report, checked: Checked): readonly Block[] =>
  report.datasets.flatMap(({ key }) => (checked.blocks?.[key] ?? []) as unknown as Block[]);

/** What the stage edits: the report's own blocks, else the automatic ones. */
export const blocksOf = (report: Report, checked: Checked | null): readonly Block[] =>
  layoutOf(report) ?? (checked === null ? [] : automaticBlocks(report, checked));

interface PageNode {
  readonly id: string;
  readonly slots?: Readonly<Record<string, readonly PageNode[]>>;
}

/**
 * The page of a report with no layout, its blocks named as the automatic ones a first edit writes, so
 * what is selected stays selected. The server names the two apart; they have one shape.
 */
export function namedPage(page: unknown, blocks: readonly Block[]): unknown {
  const named = (nodes: readonly PageNode[], as: readonly Block[]): readonly PageNode[] =>
    nodes.length !== as.length
      ? nodes
      : nodes.map((node, index) => {
          const block = as[index] as Block;
          const slots = slotsOf(block);
          return {
            ...node,
            id: block.id,
            ...(node.slots === undefined
              ? {}
              : {
                  slots: Object.fromEntries(
                    Object.entries(node.slots).map(([name, inner]) => [name, named(inner, slots[name] ?? [])]),
                  ),
                }),
          };
        });
  const { layout } = page as { layout?: { nodes?: readonly PageNode[] } };
  return layout?.nodes === undefined
    ? page
    : { ...(page as object), layout: { ...layout, nodes: named(layout.nodes, blocks) } };
}

// ---- what a block reads --------------------------------------------------------------------------

interface Bound {
  readonly $source: string;
  readonly path: Path;
}
const isBound = (value: unknown): value is Bound => typeof value === 'object' && value !== null && '$source' in value;

/** The data set a block draws; none for text and for a block that holds others. */
export function datasetOf(block: Block): string | undefined {
  const { source, value } = block.props;
  return typeof source === 'string' ? source : isBound(value) ? value.$source : undefined;
}

const nameIn = (path: unknown): string | undefined => {
  if (!Array.isArray(path)) return undefined;
  const [first, second] = path as readonly unknown[];
  const name = first === 'previous' ? second : first;
  return typeof name === 'string' ? name : undefined;
};

/** The value a figure shows. */
export const figureOf = (block: Block): string | undefined =>
  isBound(block.props.value) ? nameIn(block.props.value.path.slice(1)) : undefined;

interface Measure {
  readonly value: Path;
  readonly label: string;
}
const measuresOf = (block: Block): readonly Measure[] => (block.props.measures as readonly Measure[] | undefined) ?? [];
const columnsOf = (block: Block): readonly { readonly path: Path; readonly label: string }[] =>
  (block.props.columns as readonly { path: Path; label: string }[] | undefined) ?? [];

export const acrossOf = (block: Block): string | undefined => nameIn(block.props.x);
export const seriesOf = (block: Block): string | undefined => nameIn(block.props.seriesBy);
export const valuesOf = (block: Block): readonly string[] =>
  measuresOf(block).flatMap(({ value }) => nameIn(value) ?? []);
export const shownColumns = (block: Block): readonly string[] =>
  columnsOf(block).flatMap(({ path }) => nameIn(path) ?? []);

// ---- the settings of a chart (R22, R23) ----------------------------------------------------------

export const CHART_KINDS = ['line', 'column', 'bar', 'area', 'share', 'scatter'] as const;
export type ChartKind = (typeof CHART_KINDS)[number];
/** What `kn.chart` takes at most. */
const MOST_MEASURES = 8;
/** What `kn.data-table` takes at most. */
const MOST_COLUMNS = 20;

export const chartKindOf = (block: Block): ChartKind => {
  const { kind, orientation } = block.props;
  return kind === 'bar' || kind === undefined ? (orientation === 'horizontal' ? 'bar' : 'column') : (kind as ChartKind);
};

const isTimed = (column: Column): boolean => typeof column.bucket === 'string';
export const keysIn = (shape: Shape): readonly Column[] => [...shape.rowKeys, ...shape.columnKeys];

const alike = (left: Column, right: Column): boolean =>
  left.type === right.type && (left.format?.kind ?? left.type) === (right.format?.kind ?? right.type);

/** What `suggest` is asked about a data set; the figures say how many groups there are. */
export function chartShape(shape: Shape, result?: ResultDataset | undefined) {
  const [first] = shape.values;
  const table = result?.status === 'ok' && result.kind !== 'records' ? result : undefined;
  const members = table?.rows.filter(({ kind }) => kind === 'group') ?? [];
  const labels = members.map(({ keys }) => keys.map((key) => ('label' in key ? (key.label ?? '') : '')).join(' '));
  return {
    rows: shape.rowKeys.length,
    columns: shape.columnKeys.length,
    time: shape.rowKeys[0] !== undefined && isTimed(shape.rowKeys[0]),
    columnTime: shape.columnKeys[0] !== undefined && isTimed(shape.columnKeys[0]),
    values: shape.values.length,
    oneAxis: first !== undefined && shape.values.every((value) => alike(value, first)),
    additive: first?.additive === true,
    withheld: table !== undefined && Object.values(table.hidden).some((count) => count > 0),
    longLabels: labels.some((label) => label.length > LONG_LABEL),
    negative: table?.cells.some((row) => row.some((cell) => isNegative(cell[0]?.value))) ?? false,
    ...(table === undefined
      ? {}
      : {
          groups: members.length,
          series:
            shape.columnKeys.length === 0
              ? shape.values.length
              : table.columns.filter(({ kind }) => kind === 'group').length,
        }),
  };
}

/** A name longer than this does not stand under a column. */
const LONG_LABEL = 14;

const isNegative = (datum: unknown): boolean => {
  const text = typeof datum === 'object' && datum !== null && 'amount' in datum ? datum.amount : datum;
  return typeof text === 'string' && text.startsWith('-');
};

const labelOf = (shape: Shape, key: string): string =>
  [...keysIn(shape), ...shape.values].find((column) => column.key === key)?.label ?? key;

const measure = (shape: Shape, key: string): Measure => ({ value: [key], label: labelOf(shape, key).slice(0, 200) });

/** What a chart reads, in one place: its key across, the key that splits it, and its values. */
export interface ChartData {
  readonly across: string;
  readonly series?: string | undefined;
  readonly values: readonly string[];
}

/** The props of a chart over `data`. Two keys make one line per group of the second, of one value. */
export function chartData(shape: Shape, data: ChartData, kind: ChartKind): Props {
  const series = data.series === data.across ? undefined : data.series;
  const most = kind === 'scatter' ? 2 : series !== undefined || kind === 'share' ? 1 : MOST_MEASURES;
  return {
    rows: ['rows'],
    x: [data.across, 'value'],
    xLabel: [data.across, 'label'],
    measures: data.values.slice(0, most).map((value) => measure(shape, value)),
    seriesBy: series === undefined ? undefined : [series, 'value'],
    seriesLabel: series === undefined ? undefined : [series, 'label'],
  };
}

/** The data a chart starts with: time across when there is some, and the other key as its lines. */
export function startData(shape: Shape): ChartData | undefined {
  const keys = keysIn(shape);
  const across = keys.find(isTimed) ?? keys[0];
  if (across === undefined || shape.values.length === 0) return undefined;
  const [first] = shape.values as [Column, ...Column[]];
  return {
    across: across.key,
    series: keys.find((key) => key !== across)?.key,
    values: shape.values.filter((value) => alike(value, first)).map(({ key }) => key),
  };
}

const STACKS: ReadonlySet<ChartKind> = new Set(['column', 'bar', 'area']);
const REFERS: ReadonlySet<ChartKind> = new Set(['line', 'column', 'bar', 'area']);
export const mayStack = (block: Block): boolean =>
  STACKS.has(chartKindOf(block)) && (seriesOf(block) !== undefined || measuresOf(block).length > 1);
export const mayRefer = (block: Block): boolean => REFERS.has(chartKindOf(block));

/** The change that draws a chart as `kind`: what the new kind has no use for goes. */
export function asKind(block: Block, kind: ChartKind, shape: Shape): Props {
  const across = acrossOf(block);
  const start = startData(shape);
  const scatter = kind === 'scatter';
  const values = scatter && valuesOf(block).length < 2 ? shape.values.map(({ key }) => key) : valuesOf(block);
  const series = kind === 'share' ? undefined : seriesOf(block);
  const data = across === undefined ? start : { across, series, values };
  return {
    kind: kind === 'column' ? 'bar' : kind,
    orientation: kind === 'bar' ? 'horizontal' : undefined,
    ...(data === undefined ? {} : chartData(shape, data, kind)),
    ...(STACKS.has(kind) ? {} : { stacked: undefined }),
    ...(REFERS.has(kind) ? {} : { reference: undefined, referenceLabel: undefined }),
  };
}

// ---- making blocks (R22) -------------------------------------------------------------------------

const made = (id: string, type: BlockType, props: Props, slots?: Readonly<Record<string, readonly Block[]>>): Block =>
  ({
    kind: 'component',
    id,
    type,
    componentVersion: BLOCKS[type].version,
    props: patched(props as object, {}),
    ...(slots === undefined ? {} : { slots }),
  }) as unknown as Block;

/** Words in a new text block: one paragraph. */
export const paragraph = (text: string): object => ({
  type: 'doc',
  version: 1,
  children: [{ type: 'paragraph', children: [{ type: 'text', text }] }],
});

export interface NewBlock {
  readonly type: BlockType;
  /** The data set it draws, as the last check read it. */
  readonly shape: Shape | undefined;
  /** Its heading, from the data set. */
  readonly title: string;
  readonly chart?: ChartKind | undefined;
  /** What a new text says, and the names of new tabs. */
  readonly words: { readonly text: string; readonly tab: (n: number) => string };
}

/** Which data blocks can draw a data set of this shape. */
export const drawable = (type: BlockType, shape: Shape | undefined): boolean => {
  switch (type) {
    case 'kn.stat':
      return shape !== undefined && shape.kind !== 'records' && shape.values.length > 0;
    case 'kn.chart':
      return shape !== undefined && shape.kind !== 'records' && startData(shape) !== undefined;
    case 'kn.data-table':
      return shape !== undefined;
    case 'kn.pivot':
      return shape !== undefined && shape.kind !== 'records';
    default:
      return true;
  }
};

const columnsFor = (shape: Shape): readonly object[] =>
  [...keysIn(shape), ...shape.values].slice(0, MOST_COLUMNS).map((column) => tableColumn(shape, column.key));

/** A table's column over a key, a value or a list's field. */
export function tableColumn(shape: Shape, key: string): object {
  const isValue = shape.kind !== 'records' && shape.values.some((value) => value.key === key);
  const column = shape.values.find((value) => value.key === key);
  // A list's numbers are drawn as numbers; everything else has its words.
  const path = isValue ? [key] : [key, column?.type === 'number' ? 'value' : 'label'];
  return { label: labelOf(shape, key).slice(0, 200), path };
}

/** A new block, with the blocks inside it. `taken` are the ids in use; the new ones join them. */
export function newBlock(what: NewBlock, taken: Set<string>): Block | undefined {
  const { type, shape, title, words } = what;
  const id = (): string => {
    const free = freeId(taken);
    taken.add(free);
    return free;
  };
  const text = (): Block => made(id(), 'kn.text', { content: paragraph(words.text) });
  if (!drawable(type, shape)) return undefined;
  switch (type) {
    case 'kn.stat': {
      const [value] = (shape as Shape).values as [Column];
      return made(id(), type, figure(shape as Shape, value.key));
    }
    case 'kn.chart': {
      const kind = what.chart ?? 'column';
      return made(id(), type, {
        title,
        source: shape?.key,
        kind: kind === 'column' ? 'bar' : kind,
        orientation: kind === 'bar' ? 'horizontal' : undefined,
        ...chartData(shape as Shape, startData(shape as Shape) as ChartData, kind),
      });
    }
    case 'kn.data-table':
      return made(id(), type, { label: title, source: shape?.key, columns: columnsFor(shape as Shape) });
    case 'kn.pivot':
      return made(id(), type, { title, source: shape?.key });
    case 'kn.text':
      return text();
    case 'kn.grid':
      return made(id(), type, {}, { children: [text(), text()] });
    case 'kn.card':
    case 'kn.section':
      return made(id(), type, { title }, { children: [text()] });
    case 'kn.tabs':
      return made(
        id(),
        type,
        { label: title },
        {
          tabs: [1, 2].map((n) =>
            made(id(), 'kn.tab', { key: `tab-${n}`, label: words.tab(n) }, { children: [text()] }),
          ),
        },
      );
    default:
      return undefined;
  }
}

/** A tab more, with a key its siblings do not have. */
export function newTab(tabs: Block, label: string, words: string, taken: Set<string>): Block {
  const keys = (slotsOf(tabs).tabs ?? []).map((tab) => String(tab.props.key));
  const id = freeId(taken);
  taken.add(id);
  return made(
    id,
    'kn.tab',
    { key: freeId(keys, 'tab'), label },
    {
      children: [made(freeId(taken), 'kn.text', { content: paragraph(words) })],
    },
  );
}

/** The props of a figure over `value`, with what it is compared to when the data set says so. */
export function figure(shape: Shape, value: string, compared = false): Props {
  return {
    label: labelOf(shape, value).slice(0, 200),
    value: { $source: shape.key, path: ['total', value] },
    compare: compared ? { $source: shape.key, path: ['total', 'previous', value] } : undefined,
  };
}

/** The change that has a block draw another data set; undefined when it cannot. */
export function overDataset(block: Block, shape: Shape, title: string, compared: boolean): Props | undefined {
  const type = block.type as BlockType;
  if (!drawable(type, shape)) return undefined;
  switch (type) {
    case 'kn.stat':
      return figure(shape, (shape.values[0] as Column).key, compared);
    case 'kn.chart':
      return { title, source: shape.key, ...chartData(shape, startData(shape) as ChartData, chartKindOf(block)) };
    case 'kn.data-table':
      return { label: title, source: shape.key, columns: columnsFor(shape) };
    case 'kn.pivot':
      return { title, source: shape.key };
    default:
      return undefined;
  }
}

// ---- keeping the page true to the data (R21) -----------------------------------------------------

/** What a data set's blocks may name. */
function namesOf(report: Report, dataset: Dataset): ReadonlySet<string> {
  const own = (['rows', 'columns', 'values', 'fields'] as const).flatMap((shelf) =>
    entriesOf(dataset, shelf).map(({ key }) => key),
  );
  const first = isBlend(dataset) ? datasetAt(report, dataset.of[0] ?? '') : undefined;
  return new Set([...own, ...(first === undefined ? [] : entriesOf(first, 'rows').map(({ key }) => key))]);
}

/**
 * The page after its data changed: a block names nothing that is gone. A block that lost what it is
 * made of becomes the whole data set, as the server draws it for a reader who may not see that part;
 * one whose data set is gone goes, and with it a holder left empty.
 */
export function fitted(report: Report): Report {
  const blocks = layoutOf(report);
  // A page break is a block's, so it goes with it.
  if (blocks === null) return breaksAmong(report, new Set());
  const next = mapped(blocks, (block) => {
    const key = datasetOf(block);
    if (key === undefined) return block;
    const dataset = datasetAt(report, key);
    return dataset === undefined ? undefined : fittedBlock(block, dataset, namesOf(report, dataset));
  });
  const same = JSON.stringify(next) === JSON.stringify(blocks);
  return breaksAmong(totalled(same ? report : setLayout(report, next)), idsIn(next));
}

function fittedBlock(block: Block, dataset: Dataset, names: ReadonlySet<string>): Block | undefined {
  const has = (path: unknown): boolean => {
    const name = nameIn(path);
    return name !== undefined && names.has(name);
  };
  const list = isRecords(dataset);
  const whole = (): Block => {
    const title = block.props.title ?? block.props.label;
    return list
      ? made(block.id, 'kn.data-table', {
          label: title,
          source: dataset.key,
          columns: entriesOf(dataset, 'fields')
            .slice(0, MOST_COLUMNS)
            .map((field) => ({ label: wordsOf(field), path: [field.key, 'label'] })),
        })
      : made(block.id, 'kn.pivot', { title, source: dataset.key });
  };
  switch (block.type) {
    case 'kn.stat': {
      const value = figureOf(block);
      if (value === undefined || !names.has(value)) return undefined;
      const compares = isGroups(dataset) && dataset.compare !== undefined;
      return compares || block.props.compare === undefined
        ? block
        : { ...block, props: patched(block.props, { compare: undefined }) };
    }
    case 'kn.chart': {
      const measures = measuresOf(block).filter(({ value }) => has(value));
      const least = block.props.kind === 'scatter' ? 2 : 1;
      const split = block.props.seriesBy;
      if (list || measures.length < least || !has(block.props.x) || (split !== undefined && !has(split)))
        return whole();
      return measures.length === measuresOf(block).length ? block : { ...block, props: { ...block.props, measures } };
    }
    case 'kn.data-table': {
      const columns = columnsOf(block).filter(({ path }) => has(path));
      if (columns.length === 0) return whole();
      return columns.length === columnsOf(block).length ? block : { ...block, props: { ...block.props, columns } };
    }
    case 'kn.pivot':
      return list ? whole() : block;
    default:
      return block;
  }
}

/** An author's name for an entry, else its key: the next check gives the real one. */
const wordsOf = (entry: { readonly key: string }): string => {
  const { label } = entry as { label?: unknown };
  return typeof label === 'string' ? label : entry.key;
};

/** The data sets whose totals a figure of the page shows. */
export function totalsShown(report: Report): ReadonlySet<string> {
  const shown = new Set<string>();
  for (const block of blocksIn(layoutOf(report) ?? [])) {
    if (block.type !== 'kn.stat') continue;
    const key = datasetOf(block);
    const dataset = key === undefined ? undefined : datasetAt(report, key);
    if (dataset === undefined) continue;
    for (const one of isBlend(dataset) ? dataset.of : [dataset.key]) shown.add(one);
  }
  return shown;
}

/** A figure shows a total of everything, so its data set works one out. */
function totalled(report: Report): Report {
  let next = report;
  for (const key of totalsShown(report)) {
    const dataset = datasetAt(next, key);
    if (dataset === undefined || !isGroups(dataset)) continue;
    const wanted = (['rows', 'columns'] as const).filter((shelf) => entriesOf(dataset, shelf).length > 0);
    const has = dataset.totals ?? [];
    const missing = wanted.filter((total) => !has.includes(total));
    if (missing.length > 0) next = changeDataset(next, key, { totals: [...has, ...missing] });
  }
  return next;
}

/** The ids in use. */
export const idsIn = (blocks: readonly Block[]): Set<string> => new Set([...blocksIn(blocks)].map(({ id }) => id));

/** The data sets of a report that no block of its own layout draws: their blocks wait for a check. */
export function undrawn(report: Report): readonly string[] {
  const blocks = layoutOf(report);
  if (blocks === null) return [];
  const drawn = new Set([...blocksIn(blocks)].map(datasetOf));
  return report.datasets.map(({ key }) => key).filter((key) => !drawn.has(key));
}

/** Adds a data set's automatic blocks at the end of the page (R21). */
export function withBlocks(report: Report, blocks: readonly Block[]): Report {
  const now = layoutOf(report);
  return now === null || blocks.length === 0 ? report : fitted(setLayout(report, [...now, ...blocks]));
}
