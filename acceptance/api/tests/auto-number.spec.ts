/** P2.27 extraction: auto-number contract (specs/p2/27-rollup-auto-number.md). Not a deployed pass. */
import { expect, test } from '@playwright/test';
import { createUserCollection, deleteCollection, postField, tenantA, uniqueName, type UserCollection } from '../support/collections';
import { readAttributes } from '../support/field-types';
import { createRecord, patchRecord, postRecord } from '../support/records';
import { call, errorsOf, resourceOf, tenantB } from '../support/tenancy';
import { forSlice } from '../support/slices';

const ACCESS = { recordAccess: { canRead: true, canCreate: true, canEdit: true } };
const autoNumber = (attributes: Record<string, unknown> = {}) => ({ prefix: 'INV-', padding: 4, startValue: 1, ...attributes });

test.describe('P2.27 auto-number', forSlice('p2/27'), () => {
  let collection: UserCollection;
  test.beforeEach(async ({ request }) => {
    collection = await createUserCollection(request, tenantA, [
      { name: 'title', type: 'STRING' },
      { name: 'invoiceNumber', type: 'AUTO_NUMBER', autoNumber: autoNumber() },
    ], { name: uniqueName('acc_p227_n') }, ACCESS);
  });
  test.afterEach(async ({ request }) => {
    if (collection) await deleteCollection(request, tenantA, collection);
  });

  test('numbers follow prefix, padding and start, and survive an update', async ({ request }) => {
    const first = await createRecord(request, tenantA, collection.name, { title: 'first' });
    const second = await createRecord(request, tenantA, collection.name, { title: 'second' });
    expect(first.attributes.invoiceNumber).toBe('INV-0001');
    expect(second.attributes.invoiceNumber).toBe('INV-0002');
    expect((await patchRecord(request, tenantA, collection.name, first.id, { title: 'edited' })).status).toBe(200);
    expect((await readAttributes(request, tenantA, collection.name, first.id)).invoiceNumber).toBe('INV-0001');
    const wide = await postField(request, tenantA, collection.id, { name: 'wide', type: 'AUTO_NUMBER', autoNumber: { padding: 1, startValue: 98 } });
    expect(wide.status, JSON.stringify(wide.body)).toBe(201);
    const numbers = [];
    for (let i = 0; i < 3; i += 1) numbers.push((await createRecord(request, tenantA, collection.name, {})).attributes.wide);
    expect(numbers).toEqual(['98', '99', '100']);
  });

  test('concurrent creates get distinct, contiguous numbers', async ({ request }) => {
    // Eight in flight at a time: under the tenant's request limit (`tenancy.request-concurrency`,
    // 10 per process), which answers `503 TENANT_CONCURRENCY_LIMIT` past it.
    const created: Awaited<ReturnType<typeof createRecord>>[] = [];
    let next = 0;
    await Promise.all(Array.from({ length: 8 }, async () => {
      for (let i = next++; i < 30; i = next++) created.push(await createRecord(request, tenantA, collection.name, { title: `r${i}` }));
    }));
    const numbers = created.map((r) => Number(String(r.attributes.invoiceNumber).slice('INV-'.length))).sort((a, b) => a - b);
    expect(numbers).toEqual(Array.from({ length: 30 }, (_, i) => i + 1));
  });

  test('tenants count separately', async ({ request }) => {
    expect(tenantB, 'selected milestone requires tenant B credentials').not.toBeNull();
    await createRecord(request, tenantA, collection.name, {});
    const there = await createUserCollection(request, tenantB!, [{ name: 'invoiceNumber', type: 'AUTO_NUMBER', autoNumber: autoNumber() }], { name: collection.name }, ACCESS);
    try {
      expect((await createRecord(request, tenantB!, there.name, {})).attributes.invoiceNumber).toBe('INV-0001');
      expect((await createRecord(request, tenantA, collection.name, {})).attributes.invoiceNumber).toBe('INV-0002');
    } finally {
      await deleteCollection(request, tenantB!, there);
    }
  });

  test('a refused write takes no number', async ({ request }) => {
    const rule = await call(request, tenantA, 'POST', '/api/validation-rules', { data: { type: 'validation-rules',
      attributes: { name: 'no-bad', errorConditionFormula: "title = 'bad'", errorMessage: 'No' },
      relationships: { collectionId: { data: { type: 'collections', id: collection.id } } } } });
    expect(rule.status, JSON.stringify(rule.body)).toBe(201);
    await createRecord(request, tenantA, collection.name, { title: 'one' });
    expect((await postRecord(request, tenantA, collection.name, { title: 'bad' })).status).toBe(422);
    expect((await createRecord(request, tenantA, collection.name, { title: 'two' })).attributes.invoiceNumber).toBe('INV-0002');
  });

  test('adding the field leaves existing records unnumbered', async ({ request }) => {
    const existing = await createRecord(request, tenantA, collection.name, {});
    const added = await postField(request, tenantA, collection.id, { name: 'late', type: 'AUTO_NUMBER', autoNumber: { startValue: 1 } });
    expect(added.status, JSON.stringify(added.body)).toBe(201);
    expect((await readAttributes(request, tenantA, collection.name, existing.id)).late).toBeNull();
    expect((await patchRecord(request, tenantA, collection.name, existing.id, { title: 'x' })).status).toBe(200);
    expect((await readAttributes(request, tenantA, collection.name, existing.id)).late).toBeNull();
    expect((await createRecord(request, tenantA, collection.name, {})).attributes.late).toBe('000001');
  });

  test('a caller cannot supply or change a number', async ({ request }) => {
    const sent = await postRecord(request, tenantA, collection.name, { invoiceNumber: 'INV-9999' });
    expect(sent.status).toBe(400);
    expect(errorsOf(sent)[0]).toMatchObject({ code: 'systemMaintained', source: { pointer: '/data/attributes/invoiceNumber' } });
    const item = await createRecord(request, tenantA, collection.name, {});
    expect((await patchRecord(request, tenantA, collection.name, item.id, { invoiceNumber: 'INV-9999' })).status).toBe(400);
  });

  test('a definition that does not fit is refused', async ({ request }) => {
    for (const bad of [{ padding: 0 }, { padding: 11 }, { startValue: -1 }, { prefix: 'x'.repeat(61) }, { unknown: true }]) {
      const reply = await postField(request, tenantA, collection.id, { name: uniqueName('bad'), type: 'AUTO_NUMBER', autoNumber: autoNumber(bad) });
      expect(reply.status, JSON.stringify(bad)).toBe(400);
      expect(errorsOf(reply)[0]).toMatchObject({ code: 'AUTO_NUMBER_INVALID', source: { pointer: '/data/attributes/autoNumber' } });
    }
    const id = collection.fieldIds.invoiceNumber;
    const start = await call(request, tenantA, 'PATCH', `/api/fields/${id}`, { data: { type: 'fields', id, attributes: { autoNumber: autoNumber({ startValue: 50 }) } } });
    expect(start.status).toBe(400);
    const prefix = await call(request, tenantA, 'PATCH', `/api/fields/${id}`, { data: { type: 'fields', id, attributes: { autoNumber: autoNumber({ prefix: 'NEW-' }) } } });
    expect(prefix.status, JSON.stringify(prefix.body)).toBe(200);
    expect(resourceOf(prefix).attributes).toMatchObject({ autoNumber: autoNumber({ prefix: 'NEW-' }) });
  });
});
