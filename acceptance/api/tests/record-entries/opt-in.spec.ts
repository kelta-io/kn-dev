/** P8.25 R9: a type the collection did not turn on is 409, turning it off keeps the reads. */
import { expect, test } from '@playwright/test';
import { forSlice } from '../../support/slices';
import { call, codes, createEntry, dropParent, listFor, note, parentWith, resourcesOf, task, tenantA, type Parent } from '../../support/record-entries';

test.describe('P8.25 composer opt-in', forSlice('p8/25'), () => {
  let parent: Parent | undefined;
  test.afterEach(async ({ request }) => { await dropParent(request, parent); parent = undefined; });

  test('a type that is not enabled is ENTRY_TYPE_NOT_ENABLED', async ({ request }) => {
    parent = await parentWith(request, ['note']);
    const refused = await createEntry(request, tenantA, task(parent));
    expect(refused.status).toBe(409);
    expect(codes(refused)).toContain('ENTRY_TYPE_NOT_ENABLED');
    expect((await createEntry(request, tenantA, note(parent))).status).toBe(201);
  });

  test('turning a type off keeps the entries readable', async ({ request }) => {
    parent = await parentWith(request, ['note']);
    expect((await createEntry(request, tenantA, note(parent))).status).toBe(201);
    const off = await call(request, tenantA, 'PATCH', `/api/collections/${parent.collection.id}`, {
      data: { type: 'collections', id: parent.collection.id, attributes: { composer: [] } },
    });
    expect(off.status).toBe(200);
    expect(resourcesOf(await listFor(request, tenantA, parent))).toHaveLength(1);
    expect((await createEntry(request, tenantA, note(parent))).status).toBe(409);
  });
});
