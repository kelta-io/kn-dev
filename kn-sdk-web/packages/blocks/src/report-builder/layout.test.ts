import { describe, expect, it } from 'vitest';
import { checkedOf, ORDERS, pivot, resultOf, START, shapeOf } from '../testing/reportBuilder.ts';
import {
  asKind,
  blockAt,
  blocksIn,
  blocksOf,
  CHART_KINDS,
  chartKindOf,
  chartShape,
  datasetOf,
  fitted,
  idsIn,
  namedPage,
  newBlock,
  newTab,
  overDataset,
  seriesOf,
  setLayout,
  shownColumns,
  valuesOf,
  withBlocks,
} from './layout.ts';
import {
  addDataset,
  addField,
  changeDataset,
  datasetAt,
  type Edit,
  layoutOf,
  removeChip,
  switchKind,
} from './model.ts';
import type { Block, CardField, Groups, Report, Shape } from './types.ts';

const done = (edit: Edit): Report => (edit as { report: Report }).report;
const field = (path: string): CardField => ORDERS.fields.find((one) => one.path === path) as CardField;
const shape = (report: Report = START, at = 0): Shape => shapeOf(report, report.datasets[at] as Groups);
const words = { text: 'Write here', tab: (n: number) => `Tab ${n}` };
const make = (type: Parameters<typeof newBlock>[0]['type'], of: Shape | undefined = shape(), chart?: never): Block =>
  newBlock({ type, shape: of, title: 'Orders', words, chart }, new Set()) as Block;
const page = (report: Report, ...blocks: Block[]): Report => setLayout(report, blocks);
const grouped = (report: Report): Groups => datasetAt(report, 'orders') as Groups;

describe('a new block (R22)', () => {
  it('draws the data set: time across, the other key as its lines', () => {
    expect(make('kn.chart').props).toEqual({
      title: 'Orders',
      source: 'orders',
      kind: 'bar',
      rows: ['rows'],
      x: ['placedAt', 'value'],
      xLabel: ['placedAt', 'label'],
      seriesBy: ['region', 'value'],
      seriesLabel: ['region', 'label'],
      measures: [{ value: ['amount'], label: 'Amount' }],
    });
    expect(make('kn.data-table').props.columns).toEqual([
      { label: 'Region', path: ['region', 'label'] },
      { label: 'Placed at', path: ['placedAt', 'label'] },
      { label: 'Amount', path: ['amount'] },
    ]);
    expect(make('kn.stat').props.value).toEqual({ $source: 'orders', path: ['total', 'amount'] });
  });

  it('that holds others has words in it, so it shows', () => {
    for (const type of ['kn.grid', 'kn.card', 'kn.section', 'kn.tabs'] as const) {
      const all = [...blocksIn([make(type)])];
      expect(all.at(-1)?.type).toBe('kn.text');
      expect(new Set(all.map(({ id }) => id)).size).toBe(all.length);
    }
    const tabs = make('kn.tabs');
    const more = newTab(tabs, 'Tab 3', 'Write here', idsIn([tabs]));
    expect(more.props.key).toBe('tab-3');
  });

  it('is none for a data set it cannot draw', () => {
    const list = shape(switchKind(START, 'orders', 'records', ORDERS, ''));
    expect(newBlock({ type: 'kn.chart', shape: list, title: '', words }, new Set())).toBeUndefined();
    expect(newBlock({ type: 'kn.stat', shape: undefined, title: '', words }, new Set())).toBeUndefined();
    expect(make('kn.data-table', list).props.columns).toHaveLength(5);
  });
});

describe('the kind of a chart (R22, R26)', () => {
  const two = done(addField(START, 'orders', field('quantity')));
  const chart = make('kn.chart', shape(two));

  it.each(CHART_KINDS)('%s reads back as it was chosen', (kind) => {
    const props = { ...chart.props, ...asKind(chart, kind, shape(two)) };
    expect(chartKindOf({ ...chart, props } as Block)).toBe(kind);
  });

  it('scatter takes two values, share one and no lines', () => {
    expect(valuesOf({ ...chart, props: { ...chart.props, ...asKind(chart, 'scatter', shape(two)) } } as Block)).toEqual(
      ['amount', 'quantity'],
    );
    const share = { ...chart, props: { ...chart.props, ...asKind(chart, 'share', shape(two)) } } as Block;
    expect(seriesOf(share)).toBeUndefined();
    expect(valuesOf(share)).toEqual(['amount']);
  });

  it('drops a reference line and stacking where there are none', () => {
    const lined = { ...chart, props: { ...chart.props, reference: 5, stacked: true } } as Block;
    expect(asKind(lined, 'share', shape(two))).toMatchObject({ reference: undefined, stacked: undefined });
    expect(asKind(lined, 'column', shape(two))).not.toHaveProperty('stacked');
  });
});

it('what fits a data set is asked with its figures (R23)', () => {
  expect(chartShape(shape())).toMatchObject({ rows: 1, columns: 1, time: false, columnTime: true, values: 1 });
  const { datasets } = resultOf(START, 'orders');
  expect(chartShape(shape(), datasets[0])).toMatchObject({
    groups: 2,
    series: 3,
    longLabels: false,
    negative: false,
    withheld: false,
    oneAxis: true,
    additive: true,
  });
  const mixed = done(addField(START, 'orders', field('quantity')));
  expect(chartShape(shape(mixed)).oneAxis).toBe(false);
});

describe('a page nobody arranged (R21)', () => {
  const checked = checkedOf(START);

  it('is the automatic blocks, and its page takes their names', () => {
    const blocks = blocksOf(START, checked);
    expect(blocks.map(({ id }) => id)).toEqual(['block-1']);
    const named = namedPage(checked.page, blocks) as { layout: { nodes: Block[] } };
    expect(named.layout.nodes.map(({ id }) => id)).toEqual(['block-1']);
    expect(namedPage(checked.page, [])).toEqual(checked.page);
    expect(blocksOf(START, null)).toEqual([]);
  });
});

describe('a page whose data changes (R21)', () => {
  const chart = make('kn.chart');

  it('has a chart without the values that are gone, then the whole data set', () => {
    const two = done(addField(START, 'orders', field('quantity')));
    const plain = { ...chart, props: { ...chart.props, measures: [{ value: ['amount'] }, { value: ['quantity'] }] } };
    const less = fitted(
      done(removeChip(page(two, plain as unknown as Block), 'orders', { shelf: 'values', index: 1 })),
    );
    expect(valuesOf(layoutOf(less)?.[0] as Block)).toEqual(['amount']);
    const gone = fitted(done(removeChip(page(START, chart), 'orders', { shelf: 'columns', index: 0 })));
    expect(layoutOf(gone)?.[0]).toMatchObject({ id: chart.id, type: 'kn.pivot', props: { source: 'orders' } });
  });

  it('has a table without the columns that are gone, and a list as a table', () => {
    const table = make('kn.data-table');
    const less = fitted(done(removeChip(page(START, table), 'orders', { shelf: 'rows', index: 0 })));
    expect(shownColumns(layoutOf(less)?.[0] as Block)).toEqual(['placedAt', 'amount']);
    const list = fitted(switchKind(page(START, pivot('p', 'orders')), 'orders', 'records', ORDERS, ''));
    expect(layoutOf(list)?.[0]?.type).toBe('kn.data-table');
  });

  it('loses a data set with its blocks and the holder they leave empty', () => {
    const second = addDataset(START, START);
    const card = {
      kind: 'component',
      id: 'card',
      type: 'kn.card',
      componentVersion: '2.2.0',
      props: {},
      slots: { children: [pivot('inner', 'orders_2')] },
    } as unknown as Block;
    const both = page(done(second), pivot('p', 'orders'), card);
    const left = fitted({ ...both, datasets: both.datasets.slice(0, 1) as Report['datasets'] });
    expect([...idsIn(layoutOf(left) ?? [])]).toEqual(['p']);
  });

  it('works out the totals a figure shows, and drops what it is no more compared to', () => {
    const bare = changeDataset(START, 'orders', { totals: undefined });
    expect(grouped(fitted(page(bare, make('kn.stat')))).totals).toEqual(['rows', 'columns']);
    expect(fitted(page(START, chart))).toEqual(page(START, chart));
    const compared = make('kn.stat');
    const props = overDataset(compared, shape(), 'Orders', true);
    const after = fitted(page(START, { ...compared, props } as unknown as Block));
    expect(layoutOf(after)?.[0]?.props).not.toHaveProperty('compare');
  });

  it('takes the blocks of a new data set at its end, and stays automatic when it is', () => {
    const own = page(START, chart);
    expect(layoutOf(withBlocks(own, [pivot('new', 'orders')]))?.map(({ id }) => id)).toEqual([chart.id, 'new']);
    expect(withBlocks(START, [pivot('new', 'orders')])).toBe(START);
  });
});

it('another data set is drawn by the same block', () => {
  const two = done(addDataset(START, START));
  const chart = make('kn.chart');
  const props = overDataset(chart, shape(two, 1), 'More', false);
  expect(datasetOf({ ...chart, props } as unknown as Block)).toBe('orders_2');
  expect(blockAt([chart], chart.id)).toBe(chart);
});
