import { describe, expect, it } from 'vitest';
import { fixedFilters, routeNames } from './params';

describe('routeNames', () => {
  it('keeps every named sibling route', () => {
    expect(routeNames({ list: 'a.list', detail: 'a.detail', new: 'a.new', edit: 'a.edit' })).toEqual({
      list: 'a.list',
      detail: 'a.detail',
      new: 'a.new',
      edit: 'a.edit',
    });
  });

  it('leaves a missing new or edit route undefined, so the block shows no control for it', () => {
    const routes = routeNames({ list: 'a.list', detail: 'a.detail' });
    expect(routes).toEqual({ list: 'a.list', detail: 'a.detail' });
    expect(routes?.new).toBeUndefined();
    expect(routes?.edit).toBeUndefined();
  });

  it('refuses routes without a list or a detail name', () => {
    expect(routeNames({ list: 'a.list' })).toBeNull();
    expect(routeNames({ detail: 'a.detail' })).toBeNull();
    expect(routeNames('a.list')).toBeNull();
  });
});

describe('fixedFilters', () => {
  it('keeps scalar and list values as the row wrote them', () => {
    const filters = [
      { field: 'category', op: 'eq', value: 'sign-in' },
      { field: 'active', op: 'eq', value: true },
      { field: 'size', op: 'gte', value: 3 },
      { field: 'kind', op: 'in', value: ['a', 'b'] },
    ];
    expect(fixedFilters(filters)).toEqual(filters);
  });

  it('is undefined when the row has none', () => {
    expect(fixedFilters(undefined)).toBeUndefined();
  });

  it.each([
    ['not a list', { field: 'a', op: 'eq', value: 'b' }],
    ['an entry that is not an object', ['category']],
    ['no field', [{ op: 'eq', value: 'b' }]],
    ['no operator', [{ field: 'a', value: 'b' }]],
    ['no value', [{ field: 'a', op: 'eq' }]],
    ['a null value', [{ field: 'a', op: 'eq', value: null }]],
    ['an object value', [{ field: 'a', op: 'eq', value: { b: 1 } }]],
    ['a list holding a non-string', [{ field: 'a', op: 'in', value: ['b', 1] }]],
  ])('refuses the whole list for %s: a skipped entry would widen the page', (_name, value) => {
    expect(fixedFilters(value)).toBeNull();
  });

  it('refuses the whole list when one of its entries does not fit', () => {
    expect(fixedFilters([{ field: 'a', op: 'eq', value: 'b' }, { field: 'c' }])).toBeNull();
  });
});
