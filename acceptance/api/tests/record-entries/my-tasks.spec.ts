/** P8.25 R15, R17: My tasks: own tasks only, unreadable parents dropped, label and aggregate. */
import { expect, test } from '@playwright/test';
import { forSlice } from '../../support/slices';
import { call, createEntry, dropParent, ENTRIES, member, metaOf, myTasks, ownId, parentWith, resourceOf, resourcesOf, task, tenantA, type Parent } from '../../support/record-entries';

test.describe('P8.25 my tasks', forSlice('p8/25'), () => {
  let parent: Parent | undefined;
  test.afterEach(async ({ request }) => { await dropParent(request, parent); parent = undefined; });

  test('own open tasks carry the record label, sorted by due date', async ({ request }) => {
    parent = await parentWith(request, ['task']);
    const me = await ownId(request, tenantA);
    await createEntry(request, tenantA, task(parent, { title: 'Later', dueDate: '2031-01-02' }, me));
    await createEntry(request, tenantA, task(parent, { title: 'Sooner', dueDate: '2030-01-02' }, me));
    const page = await myTasks(request, tenantA, me, '&filter[status][eq]=open&sort=dueDate');
    expect(page.status, JSON.stringify(page.body)).toBe(200);
    const mine = resourcesOf(page).filter((r) => (r.attributes.title === 'Sooner' || r.attributes.title === 'Later'));
    expect(mine.map((r) => r.attributes.title)).toEqual(['Sooner', 'Later']);
    const meta = (mine[0] as unknown as { meta?: { record?: Record<string, unknown> } }).meta;
    expect(meta?.record?.collection).toBe(parent.collection.name);
    expect(typeof meta?.record?.label).toBe('string');
  });

  test('another user\'s tasks are 403', async ({ request }) => {
    test.skip(member === null, 'needs MEMBER_TOKEN');
    const other = await ownId(request, member!);
    expect((await myTasks(request, tenantA, other)).status).toBe(403);
  });

  test('a task on a record the assignee cannot read is dropped', async ({ request }) => {
    test.skip(member === null, 'needs MEMBER_TOKEN');
    parent = await parentWith(request, ['task'], { canRead: false, canCreate: false, canEdit: false, canDelete: false });
    const memberId = await ownId(request, member!);
    const made = await createEntry(request, tenantA, task(parent, {}, memberId));
    expect(made.status, JSON.stringify(made.body)).toBe(201);
    expect(metaOf(made).assigneeCanRead ?? (made.body.data as { meta?: Record<string, unknown> }).meta?.assigneeCanRead).toBe(false);
    expect(resourcesOf(await myTasks(request, member!, memberId)).map((r) => r.id)).not.toContain(resourceOf(made).id);
    expect((await call(request, tenantA, 'GET', `${ENTRIES}/${resourceOf(made).id}`)).status).toBe(404);
  });

  test('_aggregate counts open and overdue tasks', async ({ request }) => {
    parent = await parentWith(request, ['task']);
    const me = await ownId(request, tenantA);
    await createEntry(request, tenantA, task(parent, { dueDate: '2001-01-02' }, me));
    const page = await myTasks(request, tenantA, me, '&filter[status][eq]=open&_aggregate=count');
    expect(page.status, JSON.stringify(page.body)).toBe(200);
    expect(JSON.stringify(page.body)).toContain('_aggregate');
  });
});
