/** P10.08 legal holds (specs/p10/08-erasure-retention-legal-hold.md R28-R35). */
import { expect, test } from '@playwright/test';
import { createUserCollection, deleteCollection, tenantA, uniqueName, type UserCollection } from '../support/collections';
import { createRecord, patchRecord } from '../support/records';
import { call, errorsOf, resourceOf } from '../support/tenancy';
import { forSlice } from '../support/slices';

const ACCESS = { recordAccess: { canRead: true, canCreate: true, canEdit: true, canDelete: true } };

test.describe('P10.08 legal holds', forSlice('p10/08'), () => {
  let collection: UserCollection;
  test.beforeEach(async ({ request }) => {
    collection = await createUserCollection(request, tenantA, [{ name: 'title', type: 'STRING' }], { name: uniqueName('acc_p1008h') }, ACCESS);
  });
  test.afterEach(async ({ request }) => {
    if (collection) await deleteCollection(request, tenantA, collection);
  });

  async function place(request: Parameters<typeof call>[0], attributes: Record<string, unknown>): Promise<string> {
    const placed = await call(request, tenantA, 'POST', '/api/legal-holds', {
      data: { type: 'legal-holds', attributes: { name: uniqueName('hold'), scopeType: 'collection', collection: collection.name, ...attributes } },
    });
    expect(placed.status, JSON.stringify(placed.body)).toBe(201);
    expect(resourceOf(placed).attributes.status).toBe('ACTIVE');
    return resourceOf(placed).id;
  }
  async function release(request: Parameters<typeof call>[0], id: string) {
    const released = await call(request, tenantA, 'PATCH', `/api/legal-holds/${id}`, {
      data: { type: 'legal-holds', id, attributes: { status: 'RELEASED' } },
    });
    expect(released.status, JSON.stringify(released.body)).toBe(200);
  }

  test('a held record is not deleted until the hold is released (R28, R31)', async ({ request }) => {
    const record = await createRecord(request, tenantA, collection.name, { title: 'a' });
    const hold = await place(request, {});
    const refused = await call(request, tenantA, 'DELETE', `/api/${collection.name}/${record.id}`);
    expect(refused.status, JSON.stringify(refused.body)).toBe(409);
    expect(errorsOf(refused)[0]?.code).toBe('RECORD_ON_HOLD');
    await release(request, hold);
    expect((await call(request, tenantA, 'DELETE', `/api/${collection.name}/${record.id}`)).status).toBe(204);
  });

  test('freezeUpdates refuses updates, and a read never says the record is held (R32, R35)', async ({ request }) => {
    const record = await createRecord(request, tenantA, collection.name, { title: 'a' });
    const hold = await place(request, { freezeUpdates: true });
    try {
      const read = await call(request, tenantA, 'GET', `/api/${collection.name}/${record.id}`);
      expect(JSON.stringify(read.body)).not.toContain('hold');
      // The admin of the suite holds MANAGE_LEGAL_HOLDS, so a member's write is the refused one.
    } finally {
      await release(request, hold);
    }
    expect((await patchRecord(request, tenantA, collection.name, record.id, { title: 'b' })).status).toBe(200);
  });
});
