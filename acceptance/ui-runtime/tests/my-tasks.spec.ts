/** Kn-dev spec p8/25 R18: the seeded "My tasks" route lists the caller's open tasks. No mocked replies. */
import { forSlice } from '../support/slices';
import { api, expect, object, resource, signIn, test } from '../support/runtime';
import { enableComposer, makeEntry } from '../support/entries';
import { Owned, makeRecord, shellPath } from '../support/routing';

test.describe('P8.25 my tasks', forSlice('p8/25'), () => {
  let owned: Owned;
  test.beforeEach(({ request }) => { owned = new Owned(request); });
  test.afterEach(async () => { await owned.drop(); });

  test('the route lists the caller\'s open tasks, and a row opens its record', async ({ page, request }) => {
    const fixture = await makeRecord(request, owned);
    await enableComposer(request, fixture.collectionId, ['task']);
    const me = await api(request, 'GET', '/api/me');
    expect(me.status).toBe(200);
    const assignee = { data: { type: 'users', id: String(resource(me.body).id) } };
    const title = `Open ${fixture.collection}`;
    await makeEntry(request, fixture, { entryType: 'task', title }, { assignee });
    const done = await makeEntry(request, fixture, { entryType: 'task', title: `Done ${fixture.collection}` }, { assignee });
    const closed = await api(request, 'PATCH', `/api/record-entries/${done}`,
      { data: { type: 'record-entries', id: done, attributes: { status: 'done' } } });
    expect(closed.status, JSON.stringify(closed.body)).toBe(200);
    expect(object(closed.body.data)).toBe(true);
    await signIn(page);
    await page.goto(shellPath('/app/tasks'));
    await expect(page.getByText(title)).toBeVisible();
    await expect(page.getByText(`Done ${fixture.collection}`)).toHaveCount(0);
    await page.getByText(title).click();
    await expect(page).toHaveURL(new RegExp(`/app/o/${fixture.collection}/${fixture.record}`));
  });
});
