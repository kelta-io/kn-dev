/** P10.08 erasure contract (specs/p10/08-erasure-retention-legal-hold.md). */
import { expect, test } from '@playwright/test';
import { createUserCollection, deleteCollection, tenantA, uniqueName, type UserCollection } from '../support/collections';
import { createRecord, patchRecord } from '../support/records';
import { call, errorsOf, resourceOf } from '../support/tenancy';
import { forSlice } from '../support/slices';

const ACCESS = { recordAccess: { canRead: true, canCreate: true, canEdit: true, canDelete: true } };

test.describe('P10.08 erasure', forSlice('p10/08'), () => {
  let collection: UserCollection;
  test.beforeEach(async ({ request }) => {
    collection = await createUserCollection(request, tenantA, [
      { name: 'fullName', type: 'STRING', classification: 'pii' },
      { name: 'city', type: 'STRING' },
    ], { name: uniqueName('acc_p1008') }, ACCESS);
  });
  test.afterEach(async ({ request }) => {
    if (collection) await deleteCollection(request, tenantA, collection);
  });

  async function erase(request: Parameters<typeof call>[0], id: string, mode: 'anonymize' | 'delete') {
    const created = await call(request, tenantA, 'POST', '/api/erasure-requests', {
      data: { type: 'erasure-requests', attributes: { subjectCollection: collection.name, subjectId: id, mode, reasonKey: 'subject-request' } },
    });
    expect(created.status, JSON.stringify(created.body)).toBe(201);
    const requestId = resourceOf(created).id;
    // The plan job moves PLANNING to PLANNED, the confirm needs the plan's total, the execute job runs it.
    let plan: Record<string, unknown> = {};
    await expect.poll(async () => {
      const read = await call(request, tenantA, 'GET', `/api/erasure-requests/${requestId}`);
      plan = resourceOf(read).attributes;
      return plan.status;
    }, { timeout: 180_000 }).toBe('PLANNED');
    const total = (plan.counts as { total: number }).total;
    const confirmed = await call(request, tenantA, 'PATCH', `/api/erasure-requests/${requestId}`, {
      data: { type: 'erasure-requests', id: requestId, attributes: { status: 'CONFIRMED', confirmCounts: total } },
    });
    expect(confirmed.status, JSON.stringify(confirmed.body)).toBe(200);
    await expect.poll(async () => resourceOf(await call(request, tenantA, 'GET', `/api/erasure-requests/${requestId}`)).attributes.status,
      { timeout: 180_000 }).toBe('COMPLETED');
    return requestId;
  }

  test('anonymize clears the personal field, keeps the rest and takes no later write (R12, R36, R37)', async ({ request }) => {
    const record = await createRecord(request, tenantA, collection.name, { fullName: 'Ada Lovelace', city: 'London' });
    await erase(request, record.id, 'anonymize');
    const read = await call(request, tenantA, 'GET', `/api/${collection.name}/${record.id}`);
    expect(resourceOf(read).attributes).toMatchObject({ fullName: null, city: 'London' });
    expect(resourceOf(read).attributes.erasedAt).toBeTruthy();
    const refused = await patchRecord(request, tenantA, collection.name, record.id, { fullName: 'Grace' });
    expect(refused.status, JSON.stringify(refused.body)).toBe(409);
    expect(errorsOf(refused)[0]?.code).toBe('RECORD_ERASED');
  });

  test('delete removes the record, and a missing subject is 404 (R13, R22)', async ({ request }) => {
    const record = await createRecord(request, tenantA, collection.name, { fullName: 'Ada Lovelace' });
    await erase(request, record.id, 'delete');
    expect((await call(request, tenantA, 'GET', `/api/${collection.name}/${record.id}`)).status).toBe(404);
    const missing = await call(request, tenantA, 'POST', '/api/erasure-requests', {
      data: { type: 'erasure-requests', attributes: { subjectCollection: collection.name, subjectId: record.id, mode: 'delete', reasonKey: 'subject-request' } },
    });
    expect(missing.status).toBe(404);
  });
});
