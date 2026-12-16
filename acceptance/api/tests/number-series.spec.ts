/**
 * P10.04 — number series: a scope per counter and gapless retention (spec p10/04 R24-R28).
 * Written, not run locally (no stack): CI's acceptance job runs it. `assignWhen` (R26) and the
 * limits (R30) wait for the rest of the slice. Kelta Next suite. Environment: ../support/collections.ts.
 */
import { expect, test } from '@playwright/test';
import {
  createUserCollection,
  deleteCollection,
  errorsOf,
  postRecord,
  show,
  tenantA,
  type UserCollection,
} from '../support/collections';
import { call } from '../support/tenancy';
import { forSlice } from '../support/slices';

test.describe('P10.04 number series', forSlice('p10/04'), () => {
  let docs: UserCollection | undefined;
  test.afterEach(async ({ request }) => {
    if (docs) await deleteCollection(request, tenantA, docs);
    docs = undefined;
  });

  async function series(request: Parameters<typeof createUserCollection>[0], gapless: boolean): Promise<UserCollection> {
    const collection = await createUserCollection(request, tenantA, [{ name: 'entity', type: 'STRING' }], {}, {
      recordAccess: { canRead: true, canCreate: true, canDelete: true },
    });
    const field = await call(request, tenantA, 'POST', '/api/fields', {
      data: {
        type: 'fields',
        attributes: {
          name: 'number',
          fieldType: 'AUTO_NUMBER',
          autoNumber: { prefix: 'D-', padding: 3, gapless, scope: { field: 'entity' } },
        },
        relationships: { collectionId: { data: { type: 'collections', id: collection.id } } },
      },
    });
    expect(field.status, show(field)).toBe(201);
    docs = collection;
    return collection;
  }

  test('scopes count independently; an empty scope is 400; a numbered record keeps its scope', async ({ request }) => {
    const c = await series(request, false);
    const number = async (entity: string) => {
      const r = await postRecord(request, tenantA, c.name, { entity });
      expect(r.status, show(r)).toBe(201);
      return (r.body.data as { attributes: { number: string } }).attributes.number;
    };
    expect(await number('a')).toBe('D-001');
    expect(await number('b')).toBe('D-001');
    expect(await number('a')).toBe('D-002');
    const missing = await postRecord(request, tenantA, c.name, {});
    expect(missing.status, show(missing)).toBe(400);
    expect(errorsOf(missing)[0]?.code).toBe('seriesScopeRequired');
    expect(await number('a')).toBe('D-003');
  });

  test('gapless: a numbered record cannot be deleted', async ({ request }) => {
    const c = await series(request, true);
    const made = await postRecord(request, tenantA, c.name, { entity: 'a' });
    const id = (made.body.data as { id: string }).id;
    const del = await call(request, tenantA, 'DELETE', `/api/${c.name}/${id}`);
    expect(del.status, show(del)).toBe(409);
    expect(errorsOf(del)[0]?.code).toBe('NUMBER_RETAINED');
  });
});
