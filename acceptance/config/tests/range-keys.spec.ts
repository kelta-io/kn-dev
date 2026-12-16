/** P2/48 range keys in the config tree (R11, R15). Real Next HTTP against a stack. */
import { expect, test } from '@playwright/test';
import { call, show } from '../support/api';
import { createCollection, createField, dropCollection, fieldKey, type Built } from '../support/fixtures';
import { applyTree, authored, exportTree, fileOf, plan, withItem } from '../support/tree';
import { forSlice } from '../support/slices';

const KEY = [{ key: ['title'], from: 'startsOn', to: 'endsOn', scope: 'node' }];

test.describe('range keys in the config tree', forSlice('p2/48'), () => {
  let built: Built;

  test.beforeAll(async ({ request }) => {
    built = await createCollection(request, ['title']);
    const starts = await createField(request, built, 'startsOn', 'DATE');
    await call(request, 'PATCH', `/api/fields/${starts}`, { data: { type: 'fields', id: starts, attributes: { required: true } } });
    await createField(request, built, 'endsOn', 'DATE');
  });
  test.afterAll(async ({ request }) => {
    await dropCollection(request, built);
  });

  test('a range key travels in the tree and a plan lists its DDL', async ({ request }) => {
    const set = await call(request, 'PATCH', `/api/collections/${built.id}`, {
      data: { type: 'collections', id: built.id, attributes: { rangeKeys: KEY } },
    });
    expect(set.status, show(set)).toBe(200);

    // The collection item carries the key (R15); an exported tree plans nothing.
    const files = authored(await exportTree(request));
    const stored = JSON.parse(fileOf(files, 'collections', built.name).content) as Record<string, unknown>;
    expect(stored.rangeKeys).toEqual(KEY);
    expect((await plan(request, files, { mode: 'full' })).empty).toBe(true);

    // Dropping it in the file is a collection update whose DDL is not destructive (R11).
    const without = withItem(files, 'collections', built.name, (item) => {
      item.rangeKeys = [];
    });
    const planned = await plan(request, without, { mode: 'full' });
    const found = planned.steps.find((entry) => entry.type === 'collections' && entry.key === built.name);
    expect(found?.action).toBe('update');
    expect(found?.destructive).not.toBe(true);
    expect(found?.ddl?.length).toBe(1);
    const applied = await applyTree(request, without);
    expect(applied.status, show(applied)).toBe(201);
    expect(fieldKey(built.name, 'startsOn')).toBeTruthy();

    // And back: applying the file with the key creates the constraint again.
    const restored = await applyTree(request, files);
    expect(restored.status, show(restored)).toBe(201);
    const row = await call(request, 'GET', `/api/collections/${built.id}`);
    expect((row.body.data as { attributes: Record<string, unknown> }).attributes.rangeKeys).toEqual(KEY);
  });
});
