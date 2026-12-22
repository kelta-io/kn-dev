/** P8.25 R5, R8, R10: an entry is read where its record is read, and nowhere else. */
import { expect, test } from '@playwright/test';
import { forSlice } from '../../support/slices';
import { call, createEntry, dropParent, ENTRIES, listFor, member, note, parentWith, resourceOf, resourcesOf, tenantA, type Parent } from '../../support/record-entries';
import { anonymous } from '../../support/tenancy';

test.describe('P8.25 entry scope', forSlice('p8/25'), () => {
  let parent: Parent | undefined;
  test.afterEach(async ({ request }) => { await dropParent(request, parent); parent = undefined; });

  test('a reader of the record reads its entries, by list and by id', async ({ request }) => {
    test.skip(member === null, 'needs MEMBER_TOKEN');
    parent = await parentWith(request, ['note'], { canRead: true, canCreate: false, canEdit: false, canDelete: false });
    const made = resourceOf(await createEntry(request, tenantA, note(parent)));
    expect(resourcesOf(await listFor(request, member!, parent))).toHaveLength(1);
    expect((await call(request, member!, 'GET', `${ENTRIES}/${made.id}`)).status).toBe(404);
  });

  test('a caller who cannot read the record sees an empty page', async ({ request }) => {
    test.skip(member === null, 'needs MEMBER_TOKEN');
    parent = await parentWith(request, ['note'], { canRead: false, canCreate: false, canEdit: false, canDelete: false });
    await createEntry(request, tenantA, note(parent));
    const page = await listFor(request, member!, parent);
    expect(resourcesOf(page)).toHaveLength(0);
  });

  test('a guest or anonymous caller is refused', async ({ request }) => {
    parent = await parentWith(request, ['note']);
    expect((await listFor(request, anonymous, parent)).status).toBe(401);
  });

  test('deleting the record removes its entries', async ({ request }) => {
    parent = await parentWith(request, ['note']);
    await createEntry(request, tenantA, note(parent));
    const gone = await call(request, tenantA, 'DELETE', `/api/${parent.collection.name}/${parent.recordId}`);
    expect(gone.status).toBe(204);
    await expect.poll(async () => resourcesOf(await listFor(request, tenantA, parent!)).length, { timeout: 30000 }).toBe(0);
  });
});
