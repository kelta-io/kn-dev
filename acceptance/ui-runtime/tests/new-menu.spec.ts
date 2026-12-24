/** Draft P8.27 the New menu (specs/p8/27-workspace-home-notifications.md, R10-R12). No mocked replies. */
import { forSlice } from '../support/slices';
import { api, expect, signIn, test } from '../support/runtime';
import { Owned, makeRecord, shellPath } from '../support/routing';
import { setInNewMenu } from '../support/workspace';

test.describe('P8.27 New menu', forSlice('p8/27'), () => {
  let owned: Owned;
  test.beforeEach(({ request }) => { owned = new Owned(request); });
  test.afterEach(async () => { await owned.drop(); });

  test('a new collection is off; ticking it adds an entry that opens the new-record page', async ({ page, request }) => {
    const fixture = await makeRecord(request, owned);
    const definition = await api(request, 'GET', `/api/collection-definitions/${fixture.collection}`);
    expect((definition.body.data as { attributes: { inNewMenu: unknown } }).attributes.inNewMenu).toBe(false);
    await signIn(page);
    await page.goto(shellPath('/app/home'));
    await expect(page.getByTestId(`new-menu-${fixture.collection}`)).toHaveCount(0);

    await setInNewMenu(request, fixture.collectionId, true);
    await page.goto(shellPath('/app/home'));
    await page.getByTestId('new-menu-button').click();
    await page.getByTestId(`new-menu-${fixture.collection}`).click();
    await expect(page).toHaveURL(new RegExp(`/app/o/${fixture.collection}/new$`));
  });

  test('a system collection cannot set it', async ({ request }) => {
    const reply = await api(request, 'GET', '/api/collections?filter[name][eq]=notifications');
    const row = (reply.body.data as { id: string }[])[0];
    const refused = await api(request, 'PATCH', `/api/collections/${row?.id}`,
      { data: { type: 'collections', id: row?.id, attributes: { inNewMenu: true } } });
    // `403` where the row is the platform's own, `400` for a system collection of the tenant.
    expect([400, 403]).toContain(refused.status);
  });
});
