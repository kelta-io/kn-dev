import { describe, expect, it } from 'vitest';
import { routeNames } from './params';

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
