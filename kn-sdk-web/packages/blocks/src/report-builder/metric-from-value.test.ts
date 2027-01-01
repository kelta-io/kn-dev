// What a value becomes as a metric, and what none can hold (kn-dev spec p11/07 R14).
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { Ajv2020 } from 'ajv/dist/2020.js';
import { describe, expect, it } from 'vitest';
import { ORDERS } from '../testing/reportBuilder.ts';
import {
  LONGEST_NAME,
  METRIC_NAME,
  type MetricDraft,
  metricFrom,
  metricName,
  NO_METRIC,
  type NoMetric,
  withMetric,
} from './metric-from-value.ts';
import { reportBuilderMessages } from './ReportBuilder.messages.ts';
import type { CardField, Groups, Report } from './types.ts';

const field = (path: string, type: CardField['type'], use: string[] = ['key', 'value', 'filter']): CardField =>
  ({ path, label: path, type, use }) as unknown as CardField;
const FIELDS: readonly CardField[] = [
  ...ORDERS.fields,
  field('dueOn', 'date'),
  field('tags', 'picklist', ['filter', 'column']),
  field('account.size', 'number'),
  ...Array.from({ length: 21 }, (_, n) => field(`f${n}`, 'number')),
];

const COUNT = { key: 'n', fn: 'count' };
const report = (values: readonly object[], more: object = {}): Report =>
  ({
    schemaVersion: 1,
    datasets: [{ key: 'orders', title: 'Orders', collection: 'orders', values, ...more }],
  }) as unknown as Report;
const all = (...parts: readonly object[]) => ({ filter: { all: parts } });
const is = (path: string, op: string, value: unknown) => ({ field: path, op, value });

const schema = JSON.parse(
  readFileSync(
    join(import.meta.dirname, '../../../../../kn-protocol/schemas/metadata/metric-definition.v1.schema.json'),
    'utf8',
  ),
) as { properties: { format: object }; $defs: { format: object } };
// The format is the value's own, checked with the report it comes from; its schema is another file.
const valid = new Ajv2020({ strict: false }).compile({ ...schema, $defs: { ...schema.$defs, format: {} } });

const valuesOf = (made: Report) => (made.datasets[0] as Groups).values;
const firstOf = (made: Report): string => valuesOf(made)[0]?.key ?? '';

/** The metric made of the first value; what the server's schema would refuse fails the test. */
function metric(made: Report, value = firstOf(made)): MetricDraft {
  const attempt = metricFrom(made, 'orders', value, FIELDS);
  if (attempt.refused !== undefined) throw new Error(`refused: ${attempt.refused}`);
  expect(valid({ ...attempt.metric, name: 'a', displayName: 'A' }), JSON.stringify(valid.errors)).toBe(true);
  return attempt.metric;
}
const filterOf = (...parts: readonly object[]) => metric(report([COUNT], all(...parts))).filter;

describe('a value as a metric', () => {
  it('each kind', () => {
    expect(metric(report([COUNT]))).toEqual({
      collection: 'orders',
      measure: { kind: 'count' },
      dimensions: [],
      goodDirection: 'up',
      defaultRange: 'this-month',
      active: true,
    });
    for (const fn of ['sum', 'avg', 'min', 'max']) {
      const made = metric(report([{ key: 'q', fn, field: 'quantity' }]));
      expect(made.measure).toEqual({ kind: fn, field: 'quantity' });
    }
    const paid = { ...COUNT, key: 'paid', ...all(is('paid', 'eq', true)) };
    for (const expression of ['paid / n', '(paid)/(n)']) {
      const made = metric(report([{ key: 'r', calc: { expression } }, paid, COUNT]));
      expect(made.measure).toEqual({
        kind: 'ratio',
        numerator: { kind: 'count', filter: { paid: { eq: true } } },
        denominator: { kind: 'count' },
      });
      expect(made.format).toEqual({ kind: 'number' });
    }
  });

  it('a first or last date prints as a date, and a format of its own stays', () => {
    expect(metric(report([{ key: 'd', fn: 'max', field: 'dueOn' }])).format).toEqual({ kind: 'date' });
    const format = { kind: 'integer' };
    expect(metric(report([{ ...COUNT, format }])).format).toEqual(format);
  });

  it("holds the data set's filter and the value's own together", () => {
    const own = { ...COUNT, ...all(is('region', 'in', ['north', 'south'])) };
    const both = report([own], { filter: { all: [is('paid', 'eq', true), { all: [is('quantity', 'gte', 2)] }] } });
    expect(metric(both).filter).toEqual({
      paid: { eq: true },
      quantity: { gte: 2 },
      region: { in: 'north,south' },
    });
    // The same condition twice is one; "any of" one condition is that condition.
    const same = { any: [is('paid', 'eq', true)] };
    expect(metric(report([{ ...COUNT, filter: same }], { filter: same })).filter).toEqual({ paid: { eq: true } });
  });

  it('writes each value as the filter takes it', () => {
    expect(filterOf(is('quantity', 'gt', 1.5))).toEqual({ quantity: { gt: '1.5' } });
    expect(filterOf(is('number', 'isnull', false))).toEqual({ number: { isnull: false } });
    expect(filterOf(is('tags', 'containsAny', ['a', 'b,c']))).toEqual({ tags: { containsAny: '["a","b,c"]' } });
    // A range on a value alone is part of what it measures, not the data set's period.
    const own = { ...COUNT, ...all(is('dueOn', 'within', { from: '2026-01-01', to: '2026-02-01' })) };
    expect(metric(report([own])).filter).toEqual({ dueOn: { gte: '2026-01-01', lt: '2026-02-01' } });
    expect(filterOf(is('placedAt', 'gte', '2026-01-01T00:00:00Z'))).toEqual({
      placedAt: { gte: '2026-01-01T00:00:00Z' },
    });
  });

  it('leaves out a condition nobody finished', () => {
    expect(filterOf(is('number', 'ieq', ''))).toBeUndefined();
  });

  it('can be split by the groups that are fields of the collection', () => {
    const made = metric(
      report([COUNT], {
        rows: [
          { key: 'region', field: 'region' },
          { key: 'name', field: 'account.name' },
          { key: 'size', field: 'quantity', bucket: { size: 10 } },
        ],
        columns: [{ key: 'placedAt', field: 'placedAt', bucket: 'month' }],
      }),
    );
    expect(made.dimensions).toEqual([{ field: 'region' }]);
    expect(made.timeField).toBe('placedAt');
  });

  it('has the date of its period before one it is grouped by', () => {
    const made = report([COUNT], {
      ...all(is('dueOn', 'within', { from: '2026-01-01', to: '2026-02-01' })),
      rows: [{ key: 'placedAt', field: 'placedAt' }],
    });
    expect(metric(made).timeField).toBe('dueOn');
  });

  it("leaves the data set's one period in the report", () => {
    const asked = {
      parameters: [{ key: 'when', label: 'When', type: 'dateRange' as const }],
    };
    const ranges = [
      { preset: 'this-year' },
      { from: '2026-01-01', to: '2026-02-01' },
      { from: '2026-01-01T00:00:00Z', to: '2026-02-01T00:00:00Z' },
      { param: 'when' },
    ];
    for (const path of ['placedAt', 'dueOn'])
      for (const range of ranges) {
        const paid = { ...COUNT, key: 'paid', ...all(is('paid', 'eq', true)) };
        const given = { ...report([paid, COUNT], all(is(path, 'within', range), is('quantity', 'gt', 1))), ...asked };
        const made = metric(given);
        expect(made.timeField).toBe(path);
        expect(made.filter).toEqual({ quantity: { gt: 1 }, paid: { eq: true } });
        expect(metricFrom(given, 'orders', 'paid', FIELDS)).toMatchObject({ period: true });
      }
    expect(metricFrom(report([COUNT]), 'orders', 'n', FIELDS)).toMatchObject({ period: false });
  });
});

it('refused with a reason', () => {
  const own = (...parts: readonly object[]) => report([{ ...COUNT, ...all(...parts) }]);
  const given = (...parts: readonly object[]) => report([COUNT], all(...parts));
  const calc = (expression: string, ...others: readonly object[]) =>
    report([{ key: 'c', calc: { expression } }, COUNT, { key: 'm', metric: 'revenue' }, ...others]);
  const cases: readonly (readonly [NoMetric, Report])[] = [
    ['metric', report([{ key: 'm', metric: 'revenue' }])],
    ['metric', calc('n / m')],
    ['function', report([{ key: 'p', fn: 'median', field: 'quantity' }])],
    ['function', report([{ key: 'p', fn: 'countDistinct', field: 'region' }])],
    ['function', calc('p / n', { key: 'p', fn: 'median', field: 'quantity' })],
    ['formula', calc('n * 2')],
    ['formula', calc('n / 2')],
    ['formula', calc('n / n / n')],
    ['formula', calc('n / d', { key: 'd', calc: { expression: 'n + 1' } })],
    ['formula', report([{ key: 's', calc: { share: 'n', of: 'total' } }, COUNT])],
    ['path', report([{ key: 's', fn: 'sum', field: 'account.size' }])],
    ['money', report([{ key: 's', fn: 'sum', field: 'amount' }])],
    ['money', calc('s / n', { key: 's', fn: 'sum', field: 'amount' })],
    ['field', report([{ key: 's', fn: 'max', field: 'region' }])],
    ['field', report([{ key: 's', fn: 'sum', field: 'gone' }])],
    ['filterAny', report([COUNT], { filter: { any: [is('paid', 'eq', true), is('quantity', 'gt', 1)] } })],
    ['filterAny', given({ any: [is('paid', 'eq', true), is('quantity', 'gt', 1)] })],
    ['filterPath', given(is('account.name', 'ieq', 'x'))],
    ['filterPath', given(is('amount.currency', 'eq', 'USD'))],
    ['filterDate', own(is('placedAt', 'within', { preset: 'this-year' }))],
    ['filterDate', given({ all: [is('placedAt', 'within', { preset: 'this-year' })] })],
    ['filterDate', given(is('placedAt', 'within', { preset: 'this-year' }), is('dueOn', 'gte', { $today: -7 }))],
    ['filterDate', report([COUNT], { filter: { any: [is('placedAt', 'within', { preset: 'this-year' })] } })],
    [
      'filterAny',
      report([COUNT], { filter: { any: [is('placedAt', 'within', { preset: 'this-year' }), is('paid', 'eq', true)] } }),
    ],
    [
      'filterPeriods',
      given(is('placedAt', 'within', { preset: 'this-year' }), is('dueOn', 'within', { preset: 'this-month' })),
    ],
    ['filterAsked', own(is('placedAt', 'within', { param: 'when' }))],
    ['filterDate', own(is('placedAt', 'gte', { $today: -7 }))],
    ['filterReader', given(is('account', 'in', { $user: 'id' }))],
    ['filterAsked', given(is('region', 'in', { param: 'region' }))],
    ['filterZone', given(is('placedAt', 'gte', '2026-01-01'))],
    ['filterZone', own(is('placedAt', 'within', { from: '2026-01-01', to: '2026-02-01' }))],
    ['filterOperator', given(is('account', 'descendantOf', 'a1'))],
    ['filterOperator', given(is('gone', 'eq', 'a'))],
    ['filterValue', given(is('region', 'in', ['a,b']))],
    ['filterValue', given(is('region', 'in', [' a']))],
    ['filterValue', given(is('number', 'ieq', '$5'))],
    ['filterValue', given(is('quantity', 'gt', 1e21))],
    ['filterTwice', given(is('region', 'neq', 'north'), is('region', 'neq', 'south'))],
    ['filterTwice', report([{ ...COUNT, ...all(is('region', 'in', ['north'])) }], all(is('region', 'in', ['south'])))],
    ['filterTwice', calc('a / n', { ...COUNT, key: 'a', ...all(is('quantity', 'gt', 1), is('quantity', 'gt', 2)) })],
    ['filterMany', given(...Array.from({ length: 21 }, (_, n) => is(`f${n}`, 'gt', 1)))],
    [
      'blend',
      {
        schemaVersion: 1,
        datasets: [{ key: 'orders', title: 'Both', kind: 'blend', of: ['a', 'b'], values: [COUNT] }],
      } as unknown as Report,
    ],
  ];
  for (const [reason, made] of cases) {
    const key = firstOf(made);
    expect([metricFrom(made, 'orders', key, FIELDS).refused, JSON.stringify(made)]).toEqual([
      reason,
      JSON.stringify(made),
    ]);
  }
  expect(new Set(cases.map(([reason]) => reason))).toEqual(new Set(NO_METRIC));
  // The items' texts are asked for by a built key, which the package's own check cannot follow.
  const said = Object.keys(reportBuilderMessages);
  for (const reason of [...NO_METRIC, 'problems']) expect(said).toContain(`blocks.reportBuilder.metric.no.${reason}`);
});

it('a ratio holds no field under one operator on both its own side and the data set', () => {
  const side = { ...COUNT, key: 'a', ...all(is('quantity', 'gt', 2)) };
  const made = report([{ key: 'r', calc: { expression: 'a / n' } }, side, COUNT], all(is('quantity', 'gt', 1)));
  expect(metricFrom(made, 'orders', 'r', FIELDS).refused).toBe('filterTwice');
});

it('its name comes from the label, in the grammar, and is not one that is taken', () => {
  expect(metricName('Paid orders (%)', [])).toBe('paid-orders');
  expect(metricName('2026 Été', [])).toBe('ete');
  expect(metricName('数', [])).toBe('metric');
  expect(metricName('Revenue', ['revenue', 'revenue-2'])).toBe('revenue-3');
  const long = metricName('a'.repeat(300), []);
  expect(long.length).toBeLessThanOrEqual(LONGEST_NAME);
  expect(long).toMatch(METRIC_NAME);
});

it('the metric stands where the value was, under its key', () => {
  const made = report([
    { ...COUNT, label: 'Orders' },
    { key: 'twice', calc: { expression: 'n * 2' } },
  ]);
  expect(valuesOf(withMetric(made, 'orders', 'n', 'orders'))).toEqual([
    { key: 'n', metric: 'orders' },
    { key: 'twice', calc: { expression: 'n * 2' } },
  ]);
});
