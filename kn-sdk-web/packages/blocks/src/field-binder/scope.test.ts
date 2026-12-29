import { describe, expect, it } from 'vitest';
import { fieldRefOf, resolveScope, type ScopeLevel } from './scope.ts';

const level = (properties: ScopeLevel['properties'], values: ScopeLevel['values']): ScopeLevel => ({
  properties,
  values,
});

describe('a field prop’s scope (kn-dev spec p8/40 R2)', () => {
  it('record, prop and target scopes; unresolved keeps the value', () => {
    expect(resolveScope('record', [], { record: 'tasks' })).toEqual({ state: 'collection', collection: 'tasks' });
    expect(resolveScope('record', [], {})).toEqual({ state: 'unresolved', prop: null });

    const list = level({ collection: { title: 'Collection' } }, { collection: 'deals' });
    expect(resolveScope({ prop: 'collection' }, [list], {})).toEqual({ state: 'collection', collection: 'deals' });

    const card = level(
      { field: { title: 'Reference', 'x-kn-field': { of: 'record', reference: true } } },
      { field: 'owner' },
    );
    expect(resolveScope({ target: 'field' }, [card], { record: 'tasks' })).toEqual({
      state: 'target',
      collection: 'tasks',
      field: 'owner',
    });

    // A binding or an empty sibling names nothing: the answer says which prop to fill first.
    for (const values of [{}, { collection: '' }, { collection: { $route: 'collection' } }]) {
      expect(
        resolveScope({ prop: 'collection' }, [level({ collection: { title: 'Collection' } }, values)], {}),
      ).toEqual({
        state: 'unresolved',
        prop: 'Collection',
      });
    }
    expect(resolveScope({ target: 'field' }, [level(card.properties, {})], { record: 'tasks' })).toEqual({
      state: 'unresolved',
      prop: 'Reference',
    });
    expect(resolveScope({ target: 'field' }, [card], {})).toEqual({ state: 'unresolved', prop: null });
  });

  it('a prop that names a source gives the collection the source reads', () => {
    const chart = level({ source: { title: 'Data', 'x-kn-source': true } }, { source: 'main' });
    const sources = { main: { kind: 'query', collection: 'deals' }, route: { kind: 'module-route' } };
    expect(resolveScope({ prop: 'source' }, [chart], { sources })).toEqual({
      state: 'collection',
      collection: 'deals',
    });
    const other = level(chart.properties, { source: 'route' });
    expect(resolveScope({ prop: 'source' }, [other], { sources })).toEqual({ state: 'unresolved', prop: 'Data' });
  });

  it('a nested member looks beside itself first, then at the component’s props', () => {
    const outer = level({ collection: {} }, { collection: 'deals' });
    const plain = level({ field: {} }, { field: 'stage' });
    const own = level({ collection: {} }, { collection: 'people' });
    expect(resolveScope({ prop: 'collection' }, [plain, outer], {})).toMatchObject({ collection: 'deals' });
    expect(resolveScope({ prop: 'collection' }, [own, outer], {})).toMatchObject({ collection: 'people' });
  });

  it('reads an annotation leniently', () => {
    expect(fieldRefOf({ 'x-kn-field': { of: 'record', hops: 2 } })).toEqual({ of: 'record', hops: 2 });
    expect(fieldRefOf({ 'x-kn-field': { of: 'elsewhere' } })).toBeUndefined();
    expect(fieldRefOf({})).toBeUndefined();
  });
});
