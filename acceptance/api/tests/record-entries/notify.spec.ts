/** P8.25 R18, R19: the seeded My-tasks page, and the assignment notice that goes to the assignee only. */
import { expect, test } from '@playwright/test';
import { forSlice } from '../../support/slices';
import { call, createEntry, dropParent, member, ownId, parentWith, resourcesOf, task, tenantA, type Parent } from '../../support/record-entries';

test.describe('P8.25 assignment notice', forSlice('p8/25'), () => {
  let parent: Parent | undefined;
  test.afterEach(async ({ request }) => { await dropParent(request, parent); parent = undefined; });

  test('the seeded My tasks route and view exist, and no list-views row backs them', async ({ request }) => {
    const routes = await call(request, tenantA, 'GET', '/api/ui-routes?filter[name][eq]=core.app.tasks');
    expect(resourcesOf(routes)).toHaveLength(1);
    const lists = await call(request, tenantA, 'GET', '/api/list-views?filter[collection][eq]=record-entries');
    expect(resourcesOf(lists)).toHaveLength(0);
  });

  test('assigning a task notifies the assignee, not the actor', async ({ request }) => {
    test.skip(member === null, 'needs MEMBER_TOKEN');
    parent = await parentWith(request, ['task']);
    const assignee = await ownId(request, member!);
    const self = await ownId(request, tenantA);
    expect((await createEntry(request, tenantA, task(parent, {}, assignee))).status).toBe(201);
    expect((await createEntry(request, tenantA, task(parent, { title: 'Mine' }, self))).status).toBe(201);
    await expect.poll(async () => {
      const inbox = await call(request, member!, 'GET', '/api/notifications');
      return resourcesOf(inbox).filter((n) => JSON.stringify(n.attributes).includes('Task assigned')).length;
    }, { timeout: 60000 }).toBeGreaterThan(0);
    const own = await call(request, tenantA, 'GET', '/api/notifications');
    expect(resourcesOf(own).filter((n) => JSON.stringify(n.attributes).includes('Mine'))).toHaveLength(0);
  });
});
