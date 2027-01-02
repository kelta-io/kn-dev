/** What the report builder's tests and stories stand on: a source card, a definition and a server. */
import type { BuilderPort, Loaded } from '../report-builder/port.ts';
import type { RunTimers } from '../report-builder/run.ts';
import {
  type Block,
  type Card,
  type Checked,
  type Column,
  type Dataset,
  isBlend,
  isCalc,
  isGroups,
  isMetric,
  isRecords,
  type Report,
  type Result,
  type Shape,
} from '../report-builder/types.ts';

const SAME = ['eq', 'neq', 'isnull', 'in'];
const ORDERED = ['eq', 'neq', 'gt', 'gte', 'lt', 'lte', 'isnull', 'in'];
const TEXT = [...ORDERED.slice(0, -1), 'contains', 'starts', 'ends', 'icontains', 'istarts', 'iends', 'ieq', 'in'];
/** As the source card serves them, in its order (kn-dev spec p8/45 R12). */
const OPERATORS: Partial<Record<Card['fields'][number]['type'], string[]>> = {
  text: TEXT,
  picklist: TEXT,
  number: ORDERED,
  money: ORDERED,
  date: [...ORDERED, 'within'],
  datetime: [...ORDERED, 'within'],
};

const field = (path: string, label: string, type: Card['fields'][number]['type'], more: object = {}) => ({
  path,
  label,
  type,
  operators: OPERATORS[type] ?? SAME,
  use: (type === 'number' || type === 'money'
    ? ['value', 'filter', 'column']
    : ['key', 'value', 'filter', 'column']) as Card['fields'][number]['use'],
  ...more,
});

export const START: Report = {
  schemaVersion: 1,
  datasets: [
    {
      key: 'orders',
      collection: 'orders',
      title: 'Orders',
      filter: { all: [{ field: 'placedAt', op: 'within', value: { preset: 'this-year' } }] },
      rows: [{ key: 'region', field: 'region' }],
      columns: [{ key: 'placedAt', field: 'placedAt', bucket: 'auto' }],
      values: [{ key: 'amount', fn: 'sum', field: 'amount' }],
      totals: ['rows', 'columns'],
    },
  ],
} as unknown as Report;

export const ORDERS: Card = {
  collection: 'orders',
  label: 'Orders',
  description: 'What customers bought.',
  dateFields: ['placedAt'],
  fields: [
    field('placedAt', 'Placed at', 'datetime'),
    field('region', 'Region', 'picklist', {
      options: [
        { value: 'north', label: 'North' },
        { value: 'south', label: 'South' },
      ],
    }),
    field('amount', 'Amount', 'money', { currency: 'USD', help: 'Without tax.' }),
    field('quantity', 'Quantity', 'number'),
    field('number', 'Number', 'text'),
    field('paid', 'Paid', 'boolean'),
    field('account', 'Account', 'reference', { target: 'accounts' }),
    field('account.name', 'Account name', 'text'),
  ],
  metrics: [
    {
      name: 'revenue',
      label: 'Revenue',
      description: 'Paid orders, without tax.',
      synonyms: ['sales'],
      timeField: 'placedAt',
      dimensions: [{ field: 'region', label: 'Region' }],
      start: START as unknown as Record<string, unknown>,
    },
  ],
  start: START as unknown as Record<string, unknown>,
};

export const ACCOUNTS: Card = {
  collection: 'accounts',
  label: 'Accounts',
  dateFields: [],
  fields: [field('name', 'Name', 'text'), field('owner', 'Owner', 'reference', { target: 'users' })],
  metrics: [],
};

const LABELS: Readonly<Record<string, Card['fields'][number]>> = Object.fromEntries(
  ORDERS.fields.map((one) => [one.path, one]),
);

function column(key: string, path: string | undefined, label: unknown, value: boolean): Column {
  const known = path === undefined ? undefined : LABELS[path];
  const type = value ? (known?.type === 'money' ? 'money' : 'number') : (known?.type ?? 'text');
  return {
    key,
    label: typeof label === 'string' ? label : (known?.label ?? key),
    type,
    ...(type === 'datetime' ? { bucket: 'month' as const } : {}),
    ...(value ? { additive: true } : {}),
  };
}

/** What the check says a data set is, near enough for the builder. */
export function shapeOf(report: Report, dataset: Dataset): Shape {
  if (isRecords(dataset)) {
    const values = dataset.fields.map((one) => column(one.key, one.field, one.label, false));
    return { key: dataset.key, kind: 'records', rowKeys: [], columnKeys: [], values };
  }
  const keys = (of: Dataset, shelf: 'rows' | 'columns'): Column[] =>
    isGroups(of) ? (of[shelf] ?? []).map((one) => column(one.key, one.field, one.label, false)) : [];
  const first = isBlend(dataset) ? report.datasets.find(({ key }) => key === dataset.of[0]) : dataset;
  const values = (dataset.values as { key: string; field?: string; label?: unknown }[]).map((one) => ({
    ...column(one.key, one.field, one.label, true),
    additive: !isCalc(one) && !isMetric(one),
  }));
  return {
    key: dataset.key,
    kind: isBlend(dataset) ? 'blend' : 'groups',
    rowKeys: first === undefined ? [] : keys(first, 'rows'),
    columnKeys: keys(dataset, 'columns'),
    values,
  };
}

export const pivot = (id: string, source: string, title = source): Block =>
  ({
    kind: 'component',
    id,
    type: 'kn.pivot',
    componentVersion: '1.0.0',
    props: { title, source },
  }) as unknown as Block;

/** The blocks as the served page has them: each reads a source, not a data set. */
function served(blocks: readonly Block[], named: ReadonlyMap<string, string>): readonly object[] {
  const of = (value: unknown): unknown => {
    if (Array.isArray(value)) return value.map(of);
    if (typeof value !== 'object' || value === null) return value;
    return Object.fromEntries(
      Object.entries(value).map(([name, inner]) => [
        name,
        (name === 'source' || name === '$source') && typeof inner === 'string'
          ? (named.get(inner) ?? inner)
          : of(inner),
      ]),
    );
  };
  return blocks.map((block) => ({
    ...block,
    props: of(block.props),
    events: {},
    slots: Object.fromEntries(
      Object.entries(block.slots ?? {}).map(([name, inner]) => [name, served(inner as readonly Block[], named)]),
    ),
  }));
}

export function checkedOf(report: Report, change: Partial<Checked> = {}): Checked {
  const blocks = Object.fromEntries(
    report.datasets.map(({ key }, index) => [key, [pivot(`block-${index + 1}`, key)]]),
  ) as unknown as Checked['blocks'];
  const nodes = report.layout?.nodes ?? report.datasets.map(({ key }, index) => pivot(`automatic-${index}`, key));
  const named = new Map(report.datasets.map(({ key }, index) => [key, `d${index}`]));
  return {
    valid: true,
    problems: [],
    datasets: report.datasets.map((dataset) => shapeOf(report, dataset)),
    blocks,
    reading: report.datasets.map((dataset, index) => ({
      key: dataset.key,
      title: dataset.title ?? dataset.key,
      rows: isBlend(dataset)
        ? []
        : [{ kind: 'period', text: 'Placed at this year', pointer: `/datasets/${index}/filter/all/0` }],
    })),
    page: {
      title: '',
      parameters: [],
      datasets: report.datasets.map((dataset) => ({
        key: dataset.key,
        title: dataset.title ?? dataset.key,
        kind: shapeOf(report, dataset).kind,
        status: 'ok',
        source: named.get(dataset.key),
        drill: false,
      })),
      layout: {
        schemaVersion: 1,
        state: {},
        actions: {},
        sources: Object.fromEntries([...named].map(([dataset, source]) => [source, { kind: 'report', dataset }])),
        nodes: served(nodes as readonly Block[], named),
      },
      actions: [],
    },
    ...change,
  } as unknown as Checked;
}

const REGIONS = ['North', 'South'];
const MONTHS = ['2026-10', '2026-11', '2026-12'];

export function resultOf(report: Report, key: string): Result {
  const dataset = report.datasets.find((one) => one.key === key) as Dataset;
  const shape = shapeOf(report, dataset);
  const groups = (labels: readonly string[], keys: readonly Column[]) =>
    keys.length === 0
      ? [{ kind: 'total', keys: [] }]
      : labels.map((label) => ({ kind: 'group', keys: keys.map(() => ({ value: label.toLowerCase(), label })) }));
  const rows = groups(REGIONS, shape.rowKeys);
  const columns = groups(MONTHS, shape.columnKeys);
  const body =
    shape.kind === 'records'
      ? {
          kind: 'records',
          fields: shape.values,
          rows: [{ id: 'r1', cells: shape.values.map(({ label }) => ({ value: label, label })) }],
          more: false,
        }
      : {
          kind: shape.kind,
          rowKeys: shape.rowKeys,
          columnKeys: shape.columnKeys,
          values: shape.values,
          rows,
          columns,
          cells: rows.map((_, row) =>
            columns.map((_, place) => shape.values.map(() => ({ value: String(100 * (row + 1) + place) }))),
          ),
        };
  return {
    schemaVersion: 1,
    datasets: [{ key, status: 'ok', hidden: { rows: 0, columns: 0, values: 0 }, notes: [], ...body }],
    parameters: {},
    ranAt: '2026-12-31T10:00:00Z',
    timeZone: 'UTC',
  } as unknown as Result;
}

/** Time that a test moves. */
export class FakeTimers implements RunTimers {
  private at = 1000;
  private next = 1;
  private readonly waiting = new Map<number, { readonly run: () => void; readonly at: number }>();

  now(): number {
    return this.at;
  }

  set(run: () => void, ms: number): number {
    this.next += 1;
    this.waiting.set(this.next, { run, at: this.at + ms });
    return this.next;
  }

  clear(handle: unknown): void {
    this.waiting.delete(handle as number);
  }

  /** Moves the clock, and lets what it set off answer. */
  async pass(ms: number): Promise<void> {
    this.at += ms;
    for (const [handle, { run, at }] of [...this.waiting]) {
      if (at > this.at || !this.waiting.delete(handle)) continue;
      run();
    }
    await settle();
  }
}

export async function settle(): Promise<void> {
  for (let n = 0; n < 12; n += 1) await Promise.resolve();
}

export const loadedOf = (definition: Report, change: Partial<Loaded> = {}): Loaded => ({
  id: 'rpt_1',
  etag: '"1"',
  written: { title: 'Orders by region', description: null, definition },
  actions: ['edit', 'copy'],
  shared: false,
  ...change,
});

/** A server that says yes; a test replaces what it is about. */
export function fakePort(change: Partial<BuilderPort> = {}): BuilderPort {
  return {
    check: async (definition) => checkedOf(definition),
    preview: async (definition, dataset) => resultOf(definition, dataset),
    paper: async (_, pages) => ({
      pageCount: 7,
      maxPages: 100,
      pages: pages
        .filter((number) => number <= 7)
        .map((number) => ({ number, width: 595, height: 842, image: 'data:image/png;base64,AAAA' })),
    }),
    sources: async () => [
      { name: 'orders', label: 'Orders', description: 'What customers bought.', metrics: ORDERS.metrics },
      { name: 'accounts', label: 'Accounts', metrics: [] },
    ],
    card: async (collection) => (collection === 'orders' ? ORDERS : ACCOUNTS),
    load: async () => loadedOf(START),
    create: async (written) => loadedOf(written.definition, { id: 'rpt_2', written }),
    update: async (id, _etag, written) => ({ id, etag: '"2"', written }),
    versions: async () => [
      { id: 'rpv_2', number: 2, savedByName: 'Ada Park', savedAt: '2026-12-02T10:00:00Z', present: true },
      { id: 'rpv_1', number: 1, savedByName: null, savedAt: '2026-12-01T10:00:00Z', present: false },
    ],
    version: async () => ({ title: 'Older', description: null, definition: START }),
    mayAsk: async () => true,
    ask: async (question) => ({ id: 'rpd_1', status: 'running', question }),
    stop: async () => undefined,
    createMetric: async () => undefined,
    draft: async (id) => ({ id, status: 'completed', question: 'By month', title: 'By month', definition: START }),
    ...change,
  };
}

/** A tab's storage. */
export function fakeStorage(): Pick<Storage, 'getItem' | 'setItem' | 'removeItem'> & {
  readonly kept: Map<string, string>;
} {
  const kept = new Map<string, string>();
  return {
    kept,
    getItem: (key) => kept.get(key) ?? null,
    setItem: (key, value) => void kept.set(key, value),
    removeItem: (key) => void kept.delete(key),
  };
}
