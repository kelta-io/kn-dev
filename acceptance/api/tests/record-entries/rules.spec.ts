/** P8.25 R10–R13: who may create, edit, complete and delete an entry. */
import { expect, test } from '@playwright/test';
import { forSlice } from '../../support/slices';
import { call, createEntry, dropParent, ENTRIES, member, note, ownId, parentWith, resourceOf, task, tenantA, type Parent } from '../../support/record-entries';

test.describe('P8.25 entry rules', forSlice('p8/25'), () => {
  let parent: Parent | undefined;
  test.afterEach(async ({ request }) => { await dropParent(request, parent); parent = undefined; });

  test('the creator completes, reopens and deletes their task', async ({ request }) => {
    parent = await parentWith(request, ['task']);
    const made = resourceOf(await createEntry(request, tenantA, task(parent)));
    const done = await call(request, tenantA, 'PATCH', `${ENTRIES}/${made.id}`, {
      data: { type: 'record-entries', id: made.id, attributes: { status: 'done' } },
    });
    expect(done.status, JSON.stringify(done.body)).toBe(200);
    expect(resourceOf(done).attributes.completedAt).not.toBeNull();
    const reopened = await call(request, tenantA, 'PATCH', `${ENTRIES}/${made.id}`, {
      data: { type: 'record-entries', id: made.id, attributes: { status: 'open' } },
    });
    expect(resourceOf(reopened).attributes.completedAt).toBeNull();
    expect((await call(request, tenantA, 'DELETE', `${ENTRIES}/${made.id}`)).status).toBe(204);
  });

  test('a caller who may not update the record cannot create an entry on it', async ({ request }) => {
    test.skip(member === null, 'needs MEMBER_TOKEN');
    parent = await parentWith(request, ['note'], { canRead: true, canCreate: false, canEdit: false, canDelete: false });
    const refused = await createEntry(request, member!, note(parent));
    expect([403, 404]).toContain(refused.status);
  });

  test('a reader of the record cannot edit or delete the entry of another author', async ({ request }) => {
    test.skip(member === null, 'needs MEMBER_TOKEN');
    parent = await parentWith(request, ['note'], { canRead: true, canCreate: false, canEdit: false, canDelete: false });
    const made = resourceOf(await createEntry(request, tenantA, note(parent)));
    const edit = await call(request, member!, 'PATCH', `${ENTRIES}/${made.id}`, {
      data: { type: 'record-entries', id: made.id, attributes: { title: 'x' } },
    });
    expect(edit.status).toBeGreaterThanOrEqual(400);
    expect((await call(request, member!, 'DELETE', `${ENTRIES}/${made.id}`)).status).toBeGreaterThanOrEqual(400);
  });

  test('an assignee without edit on the record completes the task and changes nothing else', async ({ request }) => {
    test.skip(member === null, 'needs MEMBER_TOKEN');
    parent = await parentWith(request, ['task'], { canRead: true, canCreate: false, canEdit: false, canDelete: false });
    const assignee = await ownId(request, member!);
    const made = resourceOf(await createEntry(request, tenantA, task(parent, {}, assignee)));
    const retitle = await call(request, member!, 'PATCH', `${ENTRIES}/${made.id}`, {
      data: { type: 'record-entries', id: made.id, attributes: { title: 'Other' } },
    });
    expect(retitle.status).toBeGreaterThanOrEqual(400);
    const done = await call(request, member!, 'PATCH', `${ENTRIES}/${made.id}`, {
      data: { type: 'record-entries', id: made.id, attributes: { status: 'done' } },
    });
    expect(done.status, JSON.stringify(done.body)).toBe(200);
    expect(resourceOf(done).relationships.completedBy).toBeDefined();
  });
});
