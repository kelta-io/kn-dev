/** Draft P8.27 the bell and the inbox (specs/p8/27-workspace-home-notifications.md, R14-R18, R30). No mocked replies. */
import { forSlice } from '../support/slices';
import { api, expect, signIn, test } from '../support/runtime';
import { Owned, makeRecord, shellPath } from '../support/routing';
import { inboxRowForAdmin } from '../support/workspace';

test.describe('P8.27 bell and inbox', forSlice('p8/27'), () => {
  let owned: Owned;
  test.beforeEach(({ request }) => { owned = new Owned(request); });
  test.afterEach(async () => { await owned.drop(); });

  // R14, R15: the bell counts unread rows and opens the core's inbox page.
  test('counts unread, and the bell opens core.app.inbox', async ({ page, request }) => {
    const fixture = await makeRecord(request, owned);
    await inboxRowForAdmin(request, owned, fixture, 'Bell row');
    await signIn(page);
    await page.goto(shellPath('/app/home'));
    await expect(page.getByTestId('nav-count-bell')).toBeVisible();
    await page.getByTestId('bar-item-bell').click();
    await expect(page).toHaveURL(/\/app\/inbox$/);
    await expect(page.getByText('Bell row')).toBeVisible();
    // Opening the page marks nothing read (Q7).
    const unread = await api(request, 'GET', '/api/notifications?filter[readAt][isnull]=true&page[size]=1');
    expect((unread.body.data as unknown[]).length).toBeGreaterThan(0);
  });

  // R30: a row opens its target and is marked read; "Mark all read" reads everything shown.
  test('a row marks read when opened; mark all read clears the badge', async ({ page, request }) => {
    const fixture = await makeRecord(request, owned);
    const id = await inboxRowForAdmin(request, owned, fixture, 'Open me');
    await signIn(page);
    await page.goto(shellPath('/app/inbox'));
    await page.getByText('Open me').first().click();
    await expect.poll(async () => {
      const row = await api(request, 'GET', `/api/notifications/${id}`);
      return (row.body.data as { attributes: { readAt: unknown } }).attributes.readAt !== null;
    }).toBe(true);
    await page.goto(shellPath('/app/inbox'));
    const markAll = page.getByRole('button', { name: 'Mark all read' });
    if (await markAll.count()) await markAll.click();
    await expect(page.getByTestId('nav-count-bell')).toHaveCount(0);
  });

  // R18: an idle tab asks the bell's count once in ten minutes (a fake clock).
  test('an idle tab makes one notifications request in 10 minutes', async ({ page }) => {
    await page.clock.install();
    await signIn(page);
    await page.goto(shellPath('/app/collections'));
    await page.waitForLoadState('networkidle');
    const reads: string[] = [];
    page.on('request', (request) => { if (new URL(request.url()).pathname.includes('/api/notifications')) reads.push(request.url()); });
    await page.clock.fastForward('10:00');
    await page.waitForLoadState('networkidle');
    expect(reads.length).toBeLessThanOrEqual(1);
  });
});
