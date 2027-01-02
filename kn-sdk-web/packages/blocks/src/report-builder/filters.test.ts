import { describe, expect, it } from 'vitest';
import type { FilterCondition, FilterEdit, FilterField, FilterTree } from '../filter/model.ts';
import { conditionsIn, partAt } from '../filter/model.ts';
import { ORDERS, START } from '../testing/reportBuilder.ts';
import {
  addCondition,
  changeParameter,
  editedFilter,
  editFilter,
  filterField,
  filterOf,
  mayAsk,
  moveParameter,
  readerToken,
  sendable,
} from './filters.ts';
import { datasetAt } from './model.ts';
import type { CardField, Filter, Report } from './types.ts';

const card = (path: string): CardField => ORDERS.fields.find((one) => one.path === path) as CardField;
const field = (path: string): FilterField => filterField(card(path));
const filter = (report: Report): FilterTree => filterOf(datasetAt(report, 'orders')) as FilterTree;
const at = (report: Report, ...path: number[]): FilterCondition => partAt(filter(report), path) as FilterCondition;
const edit = (report: Report, change: FilterEdit): Report => editFilter(report, 'orders', change, 'orders');
const ask = (report: Report, place: number, path: string, on = true): Report =>
  edit(report, { kind: 'ask', path: [place], field: field(path), on });

describe('the filter of a data set', () => {
  it('is asked about without what nobody finished', () => {
    const unfinished = addCondition(addCondition(START, 'orders', card('region')), 'orders', card('number'));
    expect(conditionsIn(filter(unfinished))).toBe(3);
    expect(filter(sendable(unfinished))).toEqual(filter(START));
  });

  it('leaves the definition with its last condition', () => {
    expect(datasetAt(edit(START, { kind: 'remove', path: [0] }), 'orders')).not.toHaveProperty('filter');
  });

  it('offers what the card serves, and nothing on a field that is not for filters', () => {
    expect(field('placedAt').operators).toEqual(card('placedAt').operators);
    expect(filterField({ ...card('number'), use: ['value'] }).operators).toEqual([]);
    expect(filterField({ path: 'a', label: 'A', type: 'text', use: ['filter'] }).operators).toEqual([]);
  });
});

describe('a value the reader chooses (R16)', () => {
  const asked = ask(START, 0, 'placedAt');

  it('begins with the present one, and going back keeps it', () => {
    expect(asked.parameters).toEqual([
      { key: 'placedAt', type: 'dateRange', label: 'Placed at', default: { preset: 'this-year' } },
    ]);
    expect(at(asked, 0).value).toEqual({ param: 'placedAt' });
    expect(ask(asked, 0, 'placedAt', false)).toEqual(START);
  });

  it('of a picklist names its field, and takes several when the condition does', () => {
    const added = addCondition(START, 'orders', card('region'));
    const chosen = edit(added, { kind: 'value', path: [1], value: ['north'] });
    expect(ask(chosen, 1, 'region').parameters).toEqual([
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
    expect(edit(asked, { kind: 'remove', path: [0] })).not.toHaveProperty('parameters');
    const value = { preset: 'last-year' };
    expect(edit(asked, { kind: 'value', path: [0], value })).not.toHaveProperty('parameters');
  });

  it('is not offered for what is worked out from today, nor for "is" on several values', () => {
    const placed = field('placedAt');
    expect(mayAsk(START, at(START, 0), placed)).toBe(true);
    expect(mayAsk(START, { field: 'placedAt', op: 'gte', value: { $today: 'P0D' } }, placed)).toBe(false);
    const tags = { ...field('region'), many: true };
    expect(mayAsk(START, { field: 'region', op: 'eq', value: ['north'] }, tags)).toBe(false);
    expect(mayAsk(START, { field: 'region', op: 'containsAny', value: ['north'] }, tags)).toBe(true);
  });

  it('is renamed and put in another order', () => {
    const two = ask(addCondition(asked, 'orders', card('paid')), 1, 'paid');
    expect(moveParameter(two, 'paid', -1).parameters?.map(({ key }) => key)).toEqual(['paid', 'placedAt']);
    expect(moveParameter(two, 'placedAt', -1)).toBe(two);
    expect(changeParameter(two, 'paid', { label: 'Paid?' }).parameters?.[1]).toMatchObject({ label: 'Paid?' });
  });
});

it('the reader is named only where the field refers to one', () => {
  expect([readerToken('users'), readerToken('org-nodes'), readerToken('accounts')]).toEqual([
    'id',
    'orgNode',
    undefined,
  ]);
});

it("a value's own filter takes the same edits, and what is unfinished in it is not sent", () => {
  const own = editedFilter(START, undefined, { kind: 'add', path: [], field: field('region') }) as Filter;
  expect(own).toEqual({ all: [{ field: 'region', op: 'in', value: [] }] });
  const value = { key: 'amount', fn: 'sum', field: 'amount', filter: own };
  const report = { ...START, datasets: [{ ...START.datasets[0], values: [value] }] } as unknown as Report;
  expect(sendable(report).datasets[0]).toMatchObject({ values: [{ key: 'amount' }] });
  expect((sendable(report).datasets[0] as unknown as { values: object[] }).values[0]).not.toHaveProperty('filter');
});
