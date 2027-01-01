import { describe, expect, it } from 'vitest';
import { ORDERS, START } from '../testing/reportBuilder.ts';
import {
  addPart,
  askReader,
  changeCondition,
  changeParameter,
  conditionOn,
  conditionsIn,
  controlFor,
  daysFromToday,
  daysOf,
  fieldOf,
  filterOf,
  mayAsk,
  modeOf,
  movedDay,
  moveParameter,
  operatorsFor,
  ownFilter,
  partAt,
  readerToken,
  removePart,
  roomFor,
  sendable,
  setMode,
  stopAsking,
  withOperator,
} from './filters.ts';
import { datasetAt } from './model.ts';
import type { CardField, Condition, Filter, Report } from './types.ts';

const field = (path: string): CardField => ORDERS.fields.find((one) => one.path === path) as CardField;
const filter = (report: Report): Filter => filterOf(datasetAt(report, 'orders')) as Filter;
const at = (report: Report, ...path: number[]): Condition => partAt(filter(report), path) as Condition;

describe('a filter', () => {
  const nested = addPart(START, 'orders', [], {
    any: [conditionOn(field('paid')), conditionOn(field('number'))],
  } as Filter);

  it('is one group with groups inside it', () => {
    expect(conditionsIn(filter(nested))).toBe(3);
    expect(modeOf(partAt(filter(setMode(nested, 'orders', [1], 'all')), [1]) as Filter)).toBe('all');
    expect(modeOf(filter(nested))).toBe('all');
  });

  it('loses a group with its last condition, and is gone with its own last', () => {
    const one = removePart(removePart(nested, 'orders', [1, 0]), 'orders', [1, 0]);
    expect(filter(one)).toEqual(filter(START));
    expect(datasetAt(removePart(one, 'orders', [0]), 'orders')).not.toHaveProperty('filter');
  });

  it('nests three deep and holds fifty conditions', () => {
    expect(roomFor(filter(nested), 'group', [1])).toBe(true);
    expect(roomFor(filter(nested), 'group', [1, 0])).toBe(false);
    const many = { all: Array.from({ length: 50 }, () => conditionOn(field('paid'))) } as unknown as Filter;
    expect(roomFor(many, 'condition', [])).toBe(false);
  });

  it('is asked about without what nobody finished', () => {
    const unfinished = addPart(addPart(START, 'orders', [], conditionOn(field('region'))), 'orders', [], {
      any: [conditionOn(field('number'))],
    } as Filter);
    expect(conditionsIn(filter(unfinished))).toBe(3);
    expect(filter(sendable(unfinished))).toEqual(filter(START));
  });
});

describe('a condition (R16)', () => {
  it.each(ORDERS.fields.map((one) => [one.path, one] as const))(
    'on %s has operators, each with a control',
    (_, one) => {
      for (const op of operatorsFor(one.type)) expect(controlFor(one.type, op)).toBeTruthy();
      expect(conditionOn(one).op).toBe(operatorsFor(one.type)[0]);
    },
  );

  it('on money is about its amount, but whether it is empty is about the whole', () => {
    const condition = conditionOn(field('amount'));
    expect(condition.field).toBe('amount.amount');
    expect(withOperator(condition, field('amount'), 'isnull')).toEqual({ field: 'amount', op: 'isnull', value: true });
    expect(fieldOf(ORDERS.fields, 'amount.amount')?.path).toBe('amount');
  });

  it('keeps its value under another operator that is written the same way', () => {
    const above = { field: 'quantity', op: 'gt', value: 5 } as Condition;
    expect(withOperator(above, field('quantity'), 'lte').value).toBe(5);
    const chosen = { field: 'region', op: 'in', value: ['north', 'south'] } as unknown as Condition;
    expect(withOperator(chosen, field('region'), 'neq').value).toBe('north');
    expect(withOperator(withOperator(chosen, field('region'), 'neq'), field('region'), 'in').value).toEqual(['north']);
    const period = at(START, 0);
    expect(withOperator(period, field('placedAt'), 'gte').value).toEqual({ $today: 'P0D' });
  });
});

describe('a value the reader chooses (R16)', () => {
  const asked = askReader(START, 'orders', [0], field('placedAt'), 'orders');

  it('begins with the present one, and going back keeps it', () => {
    expect(asked.parameters).toEqual([
      { key: 'placedAt', type: 'dateRange', label: 'Placed at', default: { preset: 'this-year' } },
    ]);
    expect(at(asked, 0).value).toEqual({ param: 'placedAt' });
    expect(stopAsking(asked, 'orders', [0], field('placedAt'))).toEqual(START);
  });

  it('of a picklist names its field, and takes several when the condition does', () => {
    const chosen = addPart(START, 'orders', [], {
      field: 'region',
      op: 'in',
      value: ['north'],
    } as unknown as Condition);
    expect(askReader(chosen, 'orders', [1], field('region'), 'orders').parameters).toEqual([
      {
        key: 'region',
        type: 'choice',
        label: 'Region',
        multiple: true,
        field: { collection: 'orders', field: 'region' },
        default: ['north'],
      },
    ]);
  });

  it('goes with the last condition that asks for it', () => {
    expect(removePart(asked, 'orders', [0])).not.toHaveProperty('parameters');
    expect(changeCondition(asked, 'orders', [0], { value: { preset: 'last-year' } })).not.toHaveProperty('parameters');
  });

  it('is not offered for what is worked out from today', () => {
    expect(mayAsk(START, conditionOn(field('placedAt')), field('placedAt'))).toBe(true);
    const today = { field: 'placedAt', op: 'gte', value: { $today: {} } } as unknown as Condition;
    expect(mayAsk(START, today, field('placedAt'))).toBe(false);
  });

  it('is renamed and put in another order', () => {
    const two = askReader(
      addPart(asked, 'orders', [], conditionOn(field('paid'))),
      'orders',
      [1],
      field('paid'),
      'orders',
    );
    expect(moveParameter(two, 'paid', -1).parameters?.map(({ key }) => key)).toEqual(['paid', 'placedAt']);
    expect(moveParameter(two, 'placedAt', -1)).toBe(two);
    expect(changeParameter(two, 'paid', { label: 'Paid?' }).parameters?.[1]).toMatchObject({ label: 'Paid?' });
  });
});

describe('relative values (R16)', () => {
  it('count days from today, before and after', () => {
    for (const days of [-30, 0, 7]) expect(daysOf(daysFromToday(days))).toBe(days);
    expect(daysFromToday(-30)).toEqual({ $today: '-P30D' });
    expect(daysOf({ $today: 'P1M' })).toBeUndefined();
    expect(daysOf('2026-12-31')).toBeUndefined();
  });

  it('move a day over a month and a year', () => {
    expect(movedDay('2026-12-31', 1)).toBe('2027-01-01');
    expect(movedDay('2028-03-01T10:00:00Z', -1)).toBe('2028-02-29');
    expect(movedDay('', 1)).toBe('');
  });

  it('name the reader only where the field refers to one', () => {
    expect([readerToken('users'), readerToken('org-nodes'), readerToken('accounts')]).toEqual([
      'id',
      'orgNode',
      undefined,
    ]);
  });
});

it("a value's own filter is edited as a data set's, and what is unfinished in it is not sent", () => {
  const own = ownFilter(START, 'orders', undefined);
  const added = addPart(own, 'own', [], conditionOn(field('region')));
  expect(filterOf(datasetAt(added, 'own'))).toMatchObject({ all: [{ field: 'region' }] });
  const value = { key: 'amount', fn: 'sum', field: 'amount', filter: filterOf(datasetAt(added, 'own')) };
  const report = { ...START, datasets: [{ ...START.datasets[0], values: [value] }] } as unknown as Report;
  expect(sendable(report).datasets[0]).toMatchObject({ values: [{ key: 'amount' }] });
  expect((sendable(report).datasets[0] as unknown as { values: object[] }).values[0]).not.toHaveProperty('filter');
});
