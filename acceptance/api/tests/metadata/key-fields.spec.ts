/**
 * P8.23 key fields (specs/p8/23-record-page-work-surface.md, R8-R10): a collection names the
 * fields its default record page's header shows. A name must be an active field that is not of a
 * long type and not protected; it is served as written (limited to what the caller may read).
 */
import { expect, test } from '@playwright/test';
import {
  call,
  createUserCollection,
  definitionOf,
  deleteCollection,
  errorAtPointer,
  patch,
  show,
  tenantA,
  type UserCollection,
} from '../../support/collections';
import { forSlice } from '../../support/slices';

test.describe('P8.23 key fields', forSlice('p8/23'), () => {
  const made: UserCollection[] = [];
  test.afterEach(async ({ request }) => {
    for (const collection of made.splice(0).reverse()) await deleteCollection(request, tenantA, collection);
  });

  test('none by default; named fields are served in order; the details still hold every field', async ({ request }) => {
    const collection = await createUserCollection(request, tenantA, [
      { name: 'title', type: 'STRING' },
      { name: 'amount', type: 'INTEGER' },
      { name: 'status', type: 'STRING' },
    ]);
    made.push(collection);
    const before = await call(request, tenantA, 'GET', `/api/collection-definitions/${collection.name}`);
    expect(definitionOf(before).keyFields).toEqual([]);

    const saved = await patch(request, tenantA, 'collections', collection.id, { keyFields: ['status', 'amount'] });
    expect(saved.status, show(saved)).toBe(200);
    const after = await call(request, tenantA, 'GET', `/api/collection-definitions/${collection.name}`);
    const attributes = definitionOf(after);
    expect(attributes.keyFields).toEqual(['status', 'amount']);
    // A key field is not removed from the field list (R10).
    const names = (attributes.fields as { name: string }[]).map((field) => field.name);
    expect(names).toEqual(expect.arrayContaining(['title', 'amount', 'status']));
  });

  test('an unknown, long-typed, repeated or seventh name is refused at its pointer', async ({ request }) => {
    const collection = await createUserCollection(request, tenantA, [
      { name: 'title', type: 'STRING' },
      { name: 'body', type: 'TEXT' },
      { name: 'off', type: 'STRING' },
    ]);
    made.push(collection);
    const deactivated = await patch(request, tenantA, 'fields', collection.fieldIds.off, { active: false });
    expect(deactivated.status, show(deactivated)).toBe(200);
    const save = (keyFields: string[]) => patch(request, tenantA, 'collections', collection.id, { keyFields });

    const unknown = await save(['title', 'nope']);
    expect(unknown.status, show(unknown)).toBe(400);
    errorAtPointer(unknown, '/data/attributes/keyFields/1', 'keyFieldInvalid');
    errorAtPointer(await save(['body']), '/data/attributes/keyFields/0', 'keyFieldInvalid');
    errorAtPointer(await save(['off']), '/data/attributes/keyFields/0', 'keyFieldInvalid');
    expect((await save(['title', 'title'])).status).toBe(400);
    expect((await save(['a', 'b', 'c', 'd', 'e', 'f', 'g'])).status).toBe(400);
  });
});
