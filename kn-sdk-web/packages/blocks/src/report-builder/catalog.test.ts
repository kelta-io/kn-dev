import { describe, expect, it } from 'vitest';
import { ACCOUNTS, ORDERS, START } from '../testing/reportBuilder.ts';
import { type CatalogState, depthOf, knownFields, missingCards, rowsOf, windowOf } from './catalog.ts';
import type { Dataset } from './types.ts';

const state = (change: Partial<CatalogState> = {}): CatalogState => ({
  card: ORDERS,
  cards: new Map(),
  opened: new Set(),
  search: '',
  depth: 3,
  ...change,
});
const dataset = START.datasets[0];
const ids = (given: CatalogState, of: Dataset | undefined = dataset) => rowsOf(given, of).map(({ id }) => id);

describe('what there is (R10)', () => {
  it('is the metrics, then the fields, with what is used marked', () => {
    const rows = rowsOf(state(), dataset);
    expect(ids(state())).toEqual([
      'heading:metrics',
      'metric:revenue',
      'heading:fields',
      ...['placedAt', 'region', 'amount', 'quantity', 'number', 'paid', 'account'].map((path) => `field:${path}`),
    ]);
    expect(rows.filter((row) => 'used' in row && row.used).map(({ id }) => id)).toEqual([
      'field:placedAt',
      'field:region',
      'field:amount',
    ]);
  });

  it('opens a reference into its target, whose card is read when it is needed', () => {
    const one = state({ opened: new Set(['account']) });
    expect(ids(one).slice(-2)).toEqual(['field:account', 'field:account.name']);
    const two = state({ opened: new Set(['account', 'account.owner']), cards: new Map([['accounts', ACCOUNTS]]) });
    expect(missingCards(one)).toEqual([]);
    const bare = {
      ...ORDERS,
      fields: ORDERS.fields.filter(({ path }) => path !== 'account.name'),
    };
    expect(missingCards({ ...one, card: bare })).toEqual(['accounts']);
    expect(rowsOf({ ...one, card: bare }, dataset).at(-1)).toMatchObject({ kind: 'loading', level: 1 });
    expect(missingCards({ ...two, card: bare })).toEqual(['users']);
    expect(knownFields({ ...two, card: bare }).map(({ path }) => path)).toContain('account.owner');
  });

  it('opens no further than the setting lets a path go', () => {
    const shallow = state({ depth: depthOf(0) });
    expect(rowsOf(shallow, dataset).at(-1)).toMatchObject({ id: 'field:account', open: null });
    expect(depthOf(undefined)).toBe(3);
  });

  it('is found by its name, its description and its other names', () => {
    expect(ids(state({ search: 'SALES' }))).toEqual(['heading:metrics', 'metric:revenue']);
    expect(ids(state({ search: 'tax' }))).toEqual([
      'heading:metrics',
      'metric:revenue',
      'heading:fields',
      'field:amount',
    ]);
    expect(ids(state({ search: 'account n' }))).toEqual(['heading:fields', 'field:account.name']);
    expect(ids(state({ search: 'zzz' }))).toEqual([]);
  });

  it('has no metrics for a list', () => {
    expect(ids(state(), { ...dataset, kind: 'records', fields: [] } as unknown as Dataset)[0]).toBe('heading:fields');
  });
});

describe('a long list', () => {
  it('draws all of 200 rows, and of more only those near the view', () => {
    expect(windowOf(200, 900, 400, 32)).toEqual({ from: 0, to: 200 });
    expect(windowOf(500, 0, 320, 32)).toEqual({ from: 0, to: 18 });
    expect(windowOf(500, 3200, 320, 32)).toEqual({ from: 92, to: 118 });
    expect(windowOf(500, 15900, 320, 32).to).toBe(500);
  });
});
