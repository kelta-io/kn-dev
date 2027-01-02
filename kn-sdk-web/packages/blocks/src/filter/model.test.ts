import { describe, expect, it } from 'vitest';
import {
  conditionOn,
  conditionsIn,
  controlFor,
  edited,
  type FilterCondition,
  type FilterField,
  type FilterPath,
  type FilterTree,
  fieldOf,
  finished,
  listOf,
  modeOf,
  movedDay,
  partAt,
  roomFor,
  standing,
  standOf,
  standsFor,
  takesList,
  withOperator,
} from './model.ts';

const ORDERED = ['eq', 'neq', 'gt', 'gte', 'lt', 'lte', 'isnull', 'in'];
const TEXTS = ['eq', 'neq', 'isnull', 'contains', 'icontains', 'ieq', 'in'];
const of = (path: string, type: FilterField['type'], operators: readonly string[], more = {}): FilterField => ({
  path,
  label: path,
  type,
  operators,
  ...more,
});
const PLACED = of('placedAt', 'datetime', [...ORDERED, 'within']);
const REGION = of('region', 'picklist', TEXTS, { options: [{ value: 'north', label: 'North' }] });
const TAGS = of('tags', 'picklist', ['eq', 'neq', 'isnull', 'contains', 'containsAny', 'containsAll'], {
  many: true,
});
const AMOUNT = of('amount', 'money', ORDERED);
const QUANTITY = of('quantity', 'number', ORDERED);
const PARENT = of('parent', 'reference', ['eq', 'neq', 'isnull', 'in', 'ancestorsOf', 'descendantOf'], {
  target: 'areas',
});
const OWNER = of('owner', 'reference', ['eq', 'neq', 'isnull', 'in'], { target: 'users', reader: 'id' });
const FIELDS = [PLACED, REGION, TAGS, AMOUNT, QUANTITY, PARENT, OWNER];

const START: FilterTree = { all: [{ field: 'placedAt', op: 'within', value: { preset: 'this-year' } }] };
const at = (filter: FilterTree | undefined, ...path: number[]): FilterCondition =>
  partAt(filter, path) as FilterCondition;
const add = (filter: FilterTree | undefined, path: FilterPath, field: FilterField): FilterTree =>
  edited(filter, { kind: 'add', path, field }) as FilterTree;

describe('a filter (spec p11/04 R16)', () => {
  const nested = add(edited(START, { kind: 'group', path: [], field: QUANTITY }), [1], REGION);

  it('is one group with groups inside it', () => {
    expect(conditionsIn(nested)).toBe(3);
    const any = edited(nested, { kind: 'mode', path: [1], mode: 'any' });
    expect(modeOf(partAt(any, [1]) as FilterTree)).toBe('any');
    expect(modeOf(any as FilterTree)).toBe('all');
  });

  it('loses a group with its last condition, and is gone with its own last', () => {
    const remove = (filter: FilterTree | undefined, path: FilterPath) => edited(filter, { kind: 'remove', path });
    const one = remove(remove(nested, [1, 0]), [1, 0]);
    expect(one).toEqual(START);
    expect(remove(one, [0])).toBeUndefined();
  });

  it('nests three deep and holds fifty conditions', () => {
    expect(roomFor(nested, 'group', [1])).toBe(true);
    expect(roomFor(nested, 'group', [1, 0])).toBe(false);
    expect(roomFor({ all: Array.from({ length: 50 }, () => conditionOn(QUANTITY)) }, 'condition', [])).toBe(false);
  });

  it('is sent without what nobody finished', () => {
    expect(finished(nested)).toEqual(START);
    expect(finished({ any: [{ field: '', op: '', value: 'x' }] })).toBeUndefined();
    expect(finished({ all: [{ field: 'paid', op: 'eq', value: false }] })).toEqual({
      all: [{ field: 'paid', op: 'eq', value: false }],
    });
  });
});

describe('a condition', () => {
  it.each(FIELDS.flatMap((field) => field.operators.map((op) => [field, op] as const)))(
    '$path: every served comparison has a control (spec p8/45 R11)',
    (field, op) => {
      expect(controlFor(field, op)).toBeTruthy();
      const condition = withOperator(conditionOn(field), field, op);
      expect(standOf(field, condition, false)).not.toBe('kept');
    },
  );

  it('begins with the usual comparison where the field is served it, else with the first', () => {
    expect([PLACED, REGION, QUANTITY].map((field) => conditionOn(field).op)).toEqual(['within', 'in', 'eq']);
    expect(conditionOn(of('a', 'date', ['gte', 'lt'])).op).toBe('gte');
  });

  it('on money is about its amount, but whether it is empty is about the whole', () => {
    const condition = conditionOn(AMOUNT);
    expect(condition.field).toBe('amount.amount');
    expect(withOperator(condition, AMOUNT, 'isnull')).toEqual({ field: 'amount', op: 'isnull', value: true });
    expect(fieldOf(FIELDS, 'amount.amount')).toBe(AMOUNT);
  });

  it('keeps its value under another operator that is written the same way', () => {
    expect(withOperator({ field: 'quantity', op: 'gt', value: 5 }, QUANTITY, 'lte').value).toBe(5);
    const chosen = { field: 'region', op: 'in', value: ['north', 'south'] };
    const not = withOperator(chosen, REGION, 'neq');
    expect(not.value).toBe('north');
    expect(withOperator(not, REGION, 'in').value).toEqual(['north']);
    expect(withOperator(at(START, 0), PLACED, 'gte').value).toEqual({ $today: 'P0D' });
    expect(withOperator({ field: 'placedAt', op: 'gte', value: { $today: 'P3D' } }, PLACED, 'lt').value).toEqual({
      $today: 'P3D',
    });
  });

  it('takes a list for "any of", and for "is" on a field that holds several', () => {
    expect([takesList(TAGS, 'eq'), takesList(TAGS, 'contains'), takesList(REGION, 'eq')]).toEqual([true, false, false]);
    expect(listOf(QUANTITY, '1, 2, x,')).toEqual([1, 2, 'x']);
    expect(listOf(REGION, '1, ')).toEqual(['1']);
  });
});

describe('how a value is given', () => {
  const on = (field: FilterField, op: string, value: unknown): FilterCondition => ({ field: field.path, op, value });

  it('counts from today, names the reader, or is written out', () => {
    expect(standOf(PLACED, on(PLACED, 'gte', { $today: '-P30D' }), false)).toBe('today');
    expect(standOf(OWNER, on(OWNER, 'eq', { $user: 'id' }), false)).toBe('me');
    expect(standOf(PLACED, on(PLACED, 'gte', '2026-12-31'), false)).toBe('literal');
    expect(standsFor(OWNER, on(OWNER, 'in', []), false)).toEqual(['literal', 'me']);
    expect(standing(OWNER, on(OWNER, 'in', []), 'me')).toEqual({ value: { $user: 'id' }, op: 'eq' });
    expect(standsFor(PARENT, on(PARENT, 'in', []), false)).toEqual(['literal']);
  });

  it('is kept as it is stored where no control writes it (spec p8/45 R13)', () => {
    for (const value of [{ $today: 'P1M' }, { $now: '-PT6H' }, '2026-12-31T10:00:00Z', ['2026-12-31']]) {
      const condition = on(PLACED, 'gte', value);
      expect(standOf(PLACED, condition, false)).toBe('kept');
      expect(standsFor(PLACED, condition, false)).toEqual(['literal', 'today', 'kept']);
      expect(standing(PLACED, condition, 'kept')).toEqual({ value });
    }
    expect(standOf(QUANTITY, on(QUANTITY, 'gt', 'many'), false)).toBe('kept');
    expect(standOf(QUANTITY, on(QUANTITY, 'gt', { $state: 'least' }), false)).toBe('kept');
    expect(standOf(QUANTITY, on(QUANTITY, 'gt', { $state: 'least' }), true)).toBe('binding');
  });
});

it('moves a day over a month and a year', () => {
  expect(movedDay('2026-12-31', 1)).toBe('2027-01-01');
  expect(movedDay('2028-03-01T10:00:00Z', -1)).toBe('2028-02-29');
  expect(movedDay('', 1)).toBe('');
});
