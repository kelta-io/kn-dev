import type { CollectionSchema, CollectionSchemaField } from '@kn/sdk';
import { describe, expect, it } from 'vitest';
import { ALL_ALLOWED, AUDIT, field, PEOPLE } from '../testing/fixtures.ts';
import {
  type Accept,
  completionOf,
  type Definitions,
  type FieldRow,
  fieldSet,
  pathLabel,
  resolvePath,
  SEARCH_TARGETS,
  searchRows,
  treeRows,
  WINDOW_FROM,
  windowOf,
  wordAt,
} from './model.ts';

const to = (target: string): Partial<CollectionSchemaField> => ({
  reference: { target, targetField: 'id', relationshipType: 'LOOKUP', relationshipName: null },
});
const schema = (name: string, fields: readonly CollectionSchemaField[]): CollectionSchema => ({
  ...PEOPLE,
  name,
  displayName: name,
  fields: [...AUDIT, ...fields],
});
const ORDERS = schema('orders', [
  field('title', 'STRING'),
  field('stage', 'PICKLIST'),
  field('account', 'LOOKUP', to('accounts')),
  field('secret', 'STRING', { writeOnly: true }),
]);
const ACCOUNTS = schema('accounts', [
  field('name', 'STRING'),
  field('region', 'PICKLIST', { displayName: 'Sales region' }),
  field('owner', 'LOOKUP', to('people')),
  field('parent', 'LOOKUP', { displayName: 'Parent account', ...to('accounts') }),
]);
const read = (...schemas: readonly CollectionSchema[]): Definitions =>
  new Map(schemas.map((one) => [one.name, fieldSet(one, ALL_ALLOWED)]));
const own: Accept = { hops: 0 };
const two: Accept = { hops: 2 };
const ids = (rows: readonly FieldRow[]) => rows.map((row) => row.id).filter((id) => !/(At|By)$/.test(id));

describe('the field binder’s model (kn-dev spec p8/40 R9–R14)', () => {
  it('rows: definition order, nothing hidden or write-only, reasons', () => {
    const permissions = { ...ALL_ALLOWED, fieldPermissions: { orders: { stage: 'HIDDEN' as const } } };
    const hidden: Definitions = new Map([['orders', fieldSet(ORDERS, permissions)]]);
    expect(ids(treeRows('orders', hidden, own, new Set()).rows)).toEqual(['title', 'account']);

    const rows = treeRows('orders', read(ORDERS), { hops: 0, types: ['PICKLIST'] }, new Set()).rows;
    expect(rows.find((row) => row.path === 'stage')?.reason).toBeNull();
    expect(rows.find((row) => row.path === 'title')?.reason).toEqual({ key: 'types', types: ['PICKLIST'] });
    const references = treeRows('orders', read(ORDERS), { hops: 0, reference: true }, new Set()).rows;
    expect(references.filter((row) => row.reason === null).map((row) => row.path)).toEqual(['account']);
    const sorts = treeRows('orders', read(ORDERS), { hops: 0, refuse: () => 'a.message' }, new Set()).rows;
    expect(sorts[0]?.reason).toEqual({ key: 'use', message: 'a.message' });
  });

  it('a collection the caller cannot read is not offered', () => {
    const permissions = {
      ...ALL_ALLOWED,
      objectPermissions: { accounts: { canCreate: false, canRead: false, canEdit: false, canDelete: false } },
    };
    const definitions: Definitions = new Map([
      ['orders', fieldSet(ORDERS, permissions)],
      ['accounts', fieldSet(ACCOUNTS, permissions)],
    ]);
    const account = treeRows('orders', definitions, two, new Set(['account'])).rows.filter((row) =>
      row.path.startsWith('account'),
    );
    expect(account).toHaveLength(1);
    expect(account[0]?.expandable).toBe(false);
  });

  it('hops: a relationship opens while one is left, its link first; below the last it is a plain field', () => {
    const none = treeRows('orders', read(ORDERS, ACCOUNTS), own, new Set(['account'])).rows;
    expect(none.some((row) => row.expandable)).toBe(false);

    const unread = treeRows('orders', read(ORDERS), two, new Set(['account']));
    expect(unread.needs).toEqual(['accounts']);
    expect(unread.rows.find((row) => row.path === 'account')).toMatchObject({ expanded: true, loading: true });

    const open = treeRows('orders', read(ORDERS, ACCOUNTS), two, new Set(['account', 'account.parent'])).rows;
    expect(ids(open)).toEqual([
      'title',
      'stage',
      'account',
      'account@link',
      'account.name',
      'account.region',
      'account.owner',
      'account.parent',
      'account.parent.name',
      'account.parent.region',
      'account.parent.owner',
      'account.parent.parent',
    ]);
    const at = (path: string) => open.find((row) => row.id === path);
    expect(at('account.region')?.level).toBe(2);
    // A path ends on a field, not on a relationship: only a formula reads a related reference's id.
    expect(at('account.owner')).toMatchObject({ expandable: true, reason: { key: 'link' } });
    expect(at('account.parent.parent')).toMatchObject({ expandable: false, reason: { key: 'link' } });
    const formula = treeRows('orders', read(ORDERS, ACCOUNTS), { hops: 1, linkPaths: true }, new Set(['account'])).rows;
    expect(formula.find((row) => row.path === 'account.owner')).toMatchObject({ expandable: false, reason: null });
  });

  it('search: labels and names, whole paths below a relationship, what fits first', () => {
    const first = searchRows('REGION', 'orders', read(ORDERS), two);
    expect(first.rows).toEqual([]);
    expect(first.needs).toEqual(['accounts']);
    const found = searchRows('region', 'orders', read(ORDERS, ACCOUNTS), two);
    expect(ids(found.rows)).toEqual(['account.region', 'account.parent.region']);
    expect(pathLabel('account.region', 'orders', read(ORDERS, ACCOUNTS))).toBe('Account › Sales region');
    const typed = searchRows('a', 'orders', read(ORDERS), { hops: 0, types: ['PICKLIST'] }).rows;
    expect(typed[0]?.path).toBe('stage');
    expect(typed.slice(1).every((row) => row.reason !== null)).toBe(true);
    // The first search reads at most ten direct targets.
    const wide = schema(
      'wide',
      Array.from({ length: 14 }, (_, n) => field(`r${n}`, 'LOOKUP', to(`t${n}`))),
    );
    expect(searchRows('x', 'wide', read(wide), two).needs).toHaveLength(SEARCH_TARGETS);
    expect(searchRows('x', 'wide', read(wide), own).needs).toEqual([]);
  });

  it('typed paths: a target’s fields, read when entered; an exact path is picked', () => {
    expect(searchRows('account.', 'orders', read(ORDERS), two)).toMatchObject({ rows: [], needs: ['accounts'] });
    const all = read(ORDERS, ACCOUNTS);
    expect(ids(searchRows('account.reg', 'orders', all, two).rows)).toEqual(['account.region']);
    expect(searchRows('account.region', 'orders', all, two).exact?.path).toBe('account.region');
    expect(searchRows('title', 'orders', all, two).exact?.path).toBe('title');
    // Names are typed, not labels, and no hop is left below the limit.
    expect(searchRows('account.region', 'orders', all, own).rows).toEqual([]);
    expect(searchRows('account.parent.parent.name', 'orders', all, two).exact).toBeNull();
  });

  it('completion: a relationship adds its dot', () => {
    const rows = searchRows('acc', 'orders', read(ORDERS), two).rows;
    expect(completionOf(rows[0] as FieldRow)).toBe('account.');
    const leaf = searchRows('account.reg', 'orders', read(ORDERS, ACCOUNTS), two).rows;
    expect(completionOf(leaf[0] as FieldRow)).toBe('account.region');
  });

  it('a stored path: known, still read, or unknown', () => {
    expect(resolvePath('account.region', 'orders', read(ORDERS))).toEqual({ state: 'pending', needs: 'accounts' });
    expect(resolvePath('gone', 'orders', read(ORDERS)).state).toBe('unknown');
    expect(resolvePath('title.name', 'orders', read(ORDERS)).state).toBe('unknown');
    expect(resolvePath('secret', 'orders', read(ORDERS)).state).toBe('unknown');
  });

  it('draws only the rows near the viewport of a long tree', () => {
    expect(windowOf(WINDOW_FROM, 0, 320, 32)).toEqual({ start: 0, end: WINDOW_FROM });
    expect(windowOf(1000, 3200, 320, 32)).toEqual({ start: 90, end: 120 });
    expect(windowOf(1000, 0, 320, 32)).toEqual({ start: 0, end: 30 });
  });

  it('finds the word at the cursor, outside a string', () => {
    expect(wordAt('amount + acc', 12)).toEqual({ start: 9, word: 'acc' });
    expect(wordAt('account.reg', 11)).toEqual({ start: 0, word: 'account.reg' });
    expect(wordAt('amount + ', 9)).toBeNull();
    expect(wordAt('stage = "op', 11)).toBeNull();
    expect(wordAt('IF(stage = "x", na', 18)).toEqual({ start: 16, word: 'na' });
  });
});
