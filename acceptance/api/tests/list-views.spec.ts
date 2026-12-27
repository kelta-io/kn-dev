/** P8.36 list views: the split mode (specs/p8/36-workbench.md R21, R23, C2). Kelta Next only. */
import { expect, test } from '@playwright/test';
import { createUserCollection, deleteCollection, tenantA, uniqueName, type UserCollection } from '../support/collections';
import { call, errorsOf, resourceOf } from '../support/tenancy';
import { forSlice } from '../support/slices';

test.describe('P8.36 list views', forSlice('p8/36'), () => {
  let collection: UserCollection | undefined;
  test.afterEach(async ({ request }) => {
    if (collection !== undefined) await deleteCollection(request, tenantA, collection);
    collection = undefined;
  });

  test('split is a mode and needs no field', async ({ request }) => {
    // Text fields only: no board, calendar or gallery is possible here.
    const own = await createUserCollection(request, tenantA,
      ['title', 'owner', 'region', 'notes'].map((name) => ({ name, type: 'STRING' })), { name: uniqueName('acc_p836_lv') });
    collection = own;
    const save = (extra: Record<string, unknown>) => call(request, tenantA, 'POST', '/api/list-views', { data: { type: 'list-views',
      attributes: { name: uniqueName('split').replaceAll('_', '-'), displayName: 'Split', columns: ['title', 'owner'], mode: 'split', ...extra },
      relationships: { collectionId: { data: { type: 'collections', id: own.id } } } } });

    const plain = await save({});
    expect(plain.status, JSON.stringify(plain.body)).toBe(201);
    expect(resourceOf(plain).attributes.mode).toBe('split');
    const lines = await save({ modeConfig: { split: { lineFields: ['owner', 'region'] } } });
    expect(lines.status, JSON.stringify(lines.body)).toBe(201);
    expect(resourceOf(lines).attributes.modeConfig).toMatchObject({ split: { lineFields: ['owner', 'region'] } });

    const unknown = await save({ modeConfig: { split: { lineFields: ['owner', 'nope'] } } });
    expect(unknown.status, JSON.stringify(unknown.body)).toBe(400);
    expect(errorsOf(unknown).map((error) => error.source)).toContainEqual(
      expect.objectContaining({ pointer: '/data/attributes/modeConfig/split/lineFields/1' }));
    const four = await save({ modeConfig: { split: { lineFields: ['title', 'owner', 'region', 'notes'] } } });
    expect(four.status, 'three at most').toBe(400);
  });
});
