import { describe, expect, it } from 'vitest';
import { ORDERS, START, shapeOf } from '../testing/reportBuilder.ts';
import { freeKey, namesIn } from './keys.ts';
import {
  addBlend,
  addCalculated,
  addDataset,
  addField,
  addMetric,
  alsoShow,
  blendable,
  changeChip,
  copyDataset,
  dataPart,
  datasetAt,
  dependants,
  type Edit,
  entriesOf,
  matchesOf,
  mayMatch,
  moveChip,
  orderBy,
  orderOf,
  removeChip,
  removeDataset,
  type Shelf,
  shownAs,
  showTotal,
  switchKind,
  usualShelf,
} from './model.ts';
import type { CardField, CardMetric, Dataset, Groups, Report } from './types.ts';

const field = (path: string): CardField => ORDERS.fields.find((one) => one.path === path) as CardField;
const done = (edit: Edit): Report => {
  if (edit.refused !== undefined) throw new Error(edit.refused);
  return edit.report;
};
const orders = (report: Report): Groups => datasetAt(report, 'orders') as Groups;
const keys = (report: Report, shelf: Shelf, key = 'orders'): readonly string[] =>
  entriesOf(datasetAt(report, key) as Dataset, shelf).map((one) => one.key);

describe('names', () => {
  it('are free, plain and at most 40 letters', () => {
    expect(freeKey([], 'Order total (USD)')).toBe('order_total_USD_');
    expect(freeKey(['region'], 'region')).toBe('region_2');
    expect(freeKey([], '2026')).toBe('item');
    const long = 'a'.repeat(60);
    expect(freeKey([long.slice(0, 40)], long)).toBe(`${'a'.repeat(38)}_2`);
  });

  it('of a formula leave out its functions and texts', () => {
    expect(namesIn('IF(amount > 3, ROUND(cost / amount, 2), "amount due")')).toEqual(['amount', 'cost']);
  });
});

describe('a click on a field (R11)', () => {
  const dataset = orders(START);

  it.each([
    ['amount', 'values'],
    ['quantity', 'values'],
    ['placedAt', 'columns'],
    ['region', 'rows'],
    ['number', 'rows'],
  ])('puts %s on %s', (path, shelf) => {
    expect(usualShelf(field(path), dataset)).toBe(shelf);
  });

  it('measures an amount as its sum and groups a date by a step that fits', () => {
    const added = done(addField(done(addField(START, 'orders', field('quantity'))), 'orders', field('placedAt')));
    expect(orders(added).values.at(-1)).toEqual({ key: 'quantity', fn: 'sum', field: 'quantity' });
    expect(orders(added).columns?.at(-1)).toEqual({ key: 'placedAt_2', field: 'placedAt', bucket: 'auto' });
  });

  it('refuses a shelf that cannot hold it, and says why', () => {
    expect(addField(START, 'orders', field('amount'), 'rows')).toEqual({ refused: 'notKey' });
    expect(addField(START, 'orders', field('region'), 'fields')).toEqual({ refused: 'notColumn' });
    const full = ['region', 'number', 'paid'].reduce(
      (report, path) => done(addField(report, 'orders', field(path), 'rows')),
      START,
    );
    expect(addField(full, 'orders', field('region'), 'rows')).toEqual({ refused: 'full' });
  });
});

describe('chips', () => {
  const two = done(addField(START, 'orders', field('number'), 'rows'));
  const fieldOf = (path: string) => ORDERS.fields.find((one) => one.path === path);

  it('move along a shelf and between rows and columns with their settings', () => {
    const moved = done(moveChip(two, 'orders', { shelf: 'rows', index: 1 }, { shelf: 'rows', index: 0 }, fieldOf));
    expect(keys(moved, 'rows')).toEqual(['number', 'region']);
    const across = done(
      moveChip(START, 'orders', { shelf: 'columns', index: 0 }, { shelf: 'rows', index: 0 }, fieldOf),
    );
    expect(orders(across).rows?.[0]).toEqual({ key: 'placedAt', field: 'placedAt', bucket: 'auto' });
    expect(orders(across).columns).toBeUndefined();
    // No columns are left to total.
    expect(orders(across).totals).toEqual(['rows']);
  });

  it('become a value when a key moves there, and a refused move changes nothing', () => {
    const counted = done(moveChip(two, 'orders', { shelf: 'rows', index: 1 }, { shelf: 'values', index: 1 }, fieldOf));
    expect(orders(counted).values.at(-1)).toEqual({ key: 'number', fn: 'countDistinct', field: 'number' });
    expect(moveChip(START, 'orders', { shelf: 'values', index: 0 }, { shelf: 'rows', index: 0 }, fieldOf)).toEqual({
      refused: 'notKey',
    });
  });

  it('take their order, their limit and their totals with them', () => {
    const sorted = {
      ...START,
      datasets: [{ ...orders(START), sort: [{ by: 'region', dir: 'asc' }], limit: { rows: 5, other: true } }],
    } as unknown as Report;
    const left = orders(done(removeChip(sorted, 'orders', { shelf: 'rows', index: 0 })));
    expect(left).not.toHaveProperty('sort');
    expect(left).not.toHaveProperty('limit');
    expect(left).not.toHaveProperty('rows');
    expect(left.totals).toEqual(['columns']);
  });

  it('lose a setting that is set to nothing', () => {
    const labelled = changeChip(START, 'orders', { shelf: 'values', index: 0 }, { label: 'Sold' });
    expect(orders(labelled).values[0]).toMatchObject({ label: 'Sold' });
    expect(orders(changeChip(labelled, 'orders', { shelf: 'values', index: 0 }, { label: undefined }))).toEqual(
      orders(START),
    );
  });
});

describe('what is worked out from a value (R14, R15)', () => {
  const shared = done(alsoShow(START, 'orders', 'amount', 'shareOfColumn', true));
  const both = done(addCalculated(shared, 'orders', 'amount_shareOfColumn * 2', 'Twice'));

  it('stands right after it, and a change brings the period to compare with', () => {
    expect(keys(both, 'values')).toEqual(['amount', 'amount_shareOfColumn', 'twice']);
    const changed = orders(done(alsoShow(START, 'orders', 'amount', 'change', true)));
    expect(changed.compare).toBe('previous');
    expect(shownAs(changed, 'amount', 'change')).toBeDefined();
  });

  it('goes with it, and with what is worked out from that', () => {
    expect(dependants(orders(both), 'amount')).toEqual(['amount_shareOfColumn', 'twice']);
    expect(keys(done(alsoShow(both, 'orders', 'amount', 'shareOfColumn', false)), 'values')).toEqual(['amount']);
    expect(keys(done(removeChip(both, 'orders', { shelf: 'values', index: 0 })), 'values')).toEqual([]);
  });
});

describe('data sets (R17)', () => {
  const second = addDataset(START, START);
  const two = done(second);

  it('come under a name of their own, and the last one stays', () => {
    expect(second.key).toBe('orders_2');
    expect(copyDataset(START, 'orders', 'Copy').key).toBe('orders_2');
    expect(removeDataset(START, 'orders')).toEqual({ refused: 'onlyOne' });
  });

  it('become a list and totals again with their filter', () => {
    const list = switchKind(START, 'orders', 'records', ORDERS, 'Orders');
    expect(datasetAt(list, 'orders')).toMatchObject({ kind: 'records', title: 'Orders', filter: orders(START).filter });
    expect(keys(list, 'fields')).toEqual(['placedAt', 'region', 'amount', 'quantity', 'number']);
    const back = orders(switchKind(list, 'orders', 'groups', ORDERS, 'Number of orders'));
    expect(back.values).toEqual([{ key: 'count', fn: 'count', label: 'Number of orders' }]);
    expect(back.filter).toEqual(orders(START).filter);
  });

  it('are combined on rows of one type, each matched once, and lose what is gone', () => {
    const plain = {
      ...two,
      datasets: two.datasets.map((one) => ({ ...one, columns: undefined })),
    } as unknown as Report;
    expect(blendable(two)).toHaveLength(0);
    expect(blendable(plain)).toHaveLength(2);
    const shapes = plain.datasets.map((one) => shapeOf(plain, one));
    const matches = matchesOf(plain, shapes, ['orders', 'orders_2']);
    expect(matches).toEqual([{ keys: ['region', 'region'], label: 'Region' }]);
    const blend = addBlend(
      plain,
      ['orders', 'orders_2'],
      matches.map((one) => one.keys),
      'first',
      'Both',
    );
    const all = done(blend);
    expect(keys(all, 'values', 'combined')).toEqual(['orders_amount', 'orders_2_amount']);
    const without = done(removeChip(all, 'orders', { shelf: 'values', index: 0 }));
    expect(keys(without, 'values', 'combined')).toEqual(['orders_2_amount']);
    expect(done(removeDataset(all, 'orders')).datasets.map(({ key }) => key)).toEqual(['orders_2']);
  });

  it('run again only when what they read changed', () => {
    const titled = { ...START, layout: { nodes: [] } } as unknown as Report;
    expect(dataPart(titled, 'orders')).toBe(dataPart(START, 'orders'));
    expect(dataPart(two, 'orders')).toBe(dataPart(START, 'orders'));
    const metric = done(addMetric(START, 'orders', ORDERS.metrics[0] as CardMetric));
    expect(dataPart(metric, 'orders')).not.toBe(dataPart(START, 'orders'));
  });
});

describe('each setting writes one edit (R13, R14)', () => {
  const of = (report: Report) => datasetAt(report, 'orders') as never as { sort?: unknown; totals?: unknown };

  it('the last order chosen comes first, and none leaves nothing behind', () => {
    const first = orderBy(START, 'orders', 'amount', 'desc');
    const both = orderBy(first, 'orders', 'region', 'asc');
    expect(orderOf(datasetAt(both, 'orders') as never, 'amount')).toBe('desc');
    expect(orderOf(datasetAt(both, 'orders') as never, 'region')).toBe('asc');
    const none = orderBy(orderBy(both, 'orders', 'region', undefined), 'orders', 'amount', undefined);
    expect(of(none)).not.toHaveProperty('sort');
  });

  it('a total is shown once, and the last one leaves nothing behind', () => {
    const without = showTotal(showTotal(START, 'orders', 'rows', false), 'orders', 'columns', false);
    expect(of(without)).not.toHaveProperty('totals');
    const twice = showTotal(showTotal(without, 'orders', 'rows', true), 'orders', 'rows', true);
    expect(of(twice).totals).toEqual(['rows']);
  });
});

it('rows may be matched only with rows of their own type', () => {
  const shape = (key: string, types: readonly string[]) => ({
    key,
    kind: 'groups',
    columnKeys: [],
    values: [],
    rowKeys: types.map((type) => ({ key: `${key}-${type}`, label: type, type })),
  });
  const shapes = [shape('a', ['text']), shape('b', ['date', 'text'])] as never;
  expect(mayMatch(shapes, 'a', 'a-text', 'b').map(({ key }) => key)).toEqual(['b-text']);
  expect(mayMatch(shapes, 'a', 'gone', 'b')).toEqual([]);
});
