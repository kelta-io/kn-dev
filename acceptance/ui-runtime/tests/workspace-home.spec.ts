/** Draft P8.27 the default home and recents (specs/p8/27-workspace-home-notifications.md, R1-R9). No mocked replies. */
import { forSlice } from '../support/slices';
import { api, definition, expect, type Json, required, resource, signIn, test } from '../support/runtime';
import { writeTenantSetting } from '../support/config';
import { Owned, makeRecord, makeRoute, makeView, routeRow, segment, shellPath } from '../support/routing';

const slug = () => required('UI_TENANT_SLUG');

test.describe('P8.27 workspace home', forSlice('p8/27'), () => {
  let owned: Owned;
  test.beforeEach(({ request }) => { owned = new Owned(request); });
  test.afterEach(async () => { await owned.drop(); });

  // R1, R2, R19: the seeded view is the target of core.app.home and draws its sections.
  test('seeded home draws the sections; retarget by ui.home.route', async ({ page, request }) => {
    const seeded = await api(request, 'GET', '/api/ui-routes?filter[name][eq]=core.app.home');
    const target = (resource({ data: (seeded.body.data as unknown[])[0] }).attributes as { target: unknown }).target;
    expect(target).toMatchObject({ kind: 'view', ref: 'core.home' });
    await signIn(page);
    await page.goto(shellPath('/app/home'));
    await expect(page.getByRole('heading', { level: 1 })).toBeVisible();
    for (const section of ['Waiting on me', 'Notifications', 'Recently opened', 'Favorites']) {
      await expect(page.getByRole('heading', { name: section })).toBeVisible();
    }
    // R4: a tenant replaces Home with `ui.home.route`; its own route cannot take the path `/app/home`.
    const view = await makeView(request, owned);
    const row = await makeRoute(request, owned, routeRow(`/app/${segment()}`, { kind: 'view', ref: view.name }));
    const restore = await writeTenantSetting(request, 'ui.home.route', row.name);
    try {
      await page.goto(shellPath('/'));
      await expect(page).toHaveURL(new RegExp(`${shellPath(row.path)}$`));
      await expect(page.getByRole('heading', { name: 'Waiting on me' })).toHaveCount(0);
    } finally {
      await restore();
    }
  });

  // R3: a section the caller cannot read draws nothing; an empty one says so.
  test('an unreadable section is hidden, an empty one says so', async ({ page }) => {
    await signIn(page, true);
    await page.goto(shellPath('/app/home'));
    await expect(page.getByRole('heading', { level: 1 })).toBeVisible();
    await expect(page.getByTestId('view-error')).toHaveCount(0);
    const empty = page.getByText('No records yet')
      .or(page.getByText("You're all caught up."))
      .or(page.getByText('Nothing opened yet.'));
    await expect(empty.first()).toBeVisible();
  });

  // R6, R7: the core records an opened record, newest first; the entry survives a reload.
  test('an opened record appears after reload', async ({ page, request }) => {
    const fixture = await makeRecord(request, owned);
    await signIn(page);
    await page.goto(`/${slug()}/app/o/${fixture.collection}/${fixture.record}`);
    await expect(page.getByTestId('field-values')).toBeVisible();
    await expect.poll(async () => {
      const stored = await api(request, 'GET', '/api/me/setting-values?filter[key]=ui.recent');
      return JSON.stringify(stored.body.data ?? []);
    }, { timeout: 15_000 }).toContain(fixture.record);
    await page.goto(shellPath('/app/home'));
    await expect(page.getByRole('link', { name: /./ }).filter({ hasText: fixture.collection }).first().or(
      page.getByTestId('recent-items-block'))).toBeVisible();
  });

  test('the old browser key is gone', async ({ page }) => {
    await signIn(page);
    await page.goto(shellPath('/app/home'));
    const keys = await page.evaluate(() => Object.keys(localStorage).filter((key) => key.startsWith('kelta:recent-records')));
    expect(keys).toEqual([]);
  });
});

/** P8.35 (specs/p8/35-view-composition-gaps.md, R2-R4). */
test.describe('P8.35 the home and its links', forSlice('p8/35'), () => {
  let owned: Owned;
  test.beforeEach(({ request }) => { owned = new Owned(request); });
  test.afterEach(async () => { await owned.drop(); });

  // R4: a block that titles itself is not titled again, and the content keeps the page's margin.
  test('the home titles each part once', async ({ page }) => {
    await signIn(page);
    await page.goto(shellPath('/app/home'));
    await expect(page.getByRole('heading', { level: 1 })).toHaveCount(1);
    for (const title of ['Waiting on me', 'Notifications', 'Recently opened', 'Favorites']) {
      await expect(page.getByRole('heading', { name: title, exact: true })).toHaveCount(1);
    }
    const heading = await page.getByRole('heading', { level: 1 }).boundingBox();
    const main = await page.locator('main').boundingBox();
    expect(heading!.x - main!.x).toBeGreaterThanOrEqual(8);
  });

  // R6: one page heading each, inside the page's margin.
  test('the seeded app pages title once and keep the margin', async ({ page }) => {
    await signIn(page);
    for (const width of [1280, 390]) {
      await page.setViewportSize({ width, height: 800 });
      for (const [path, title] of [['/app/approvals', 'Approvals'], ['/app/inbox', 'Inbox'],
        ['/bulk-jobs', 'Bulk jobs'], ['/bulk-jobs/new', 'New Bulk jobs']] as const) {
        await page.goto(shellPath(path));
        const heading = page.getByRole('heading', { level: 1 });
        await expect(heading).toHaveText(title);
        await expect(page.getByRole('heading', { name: title, exact: true })).toHaveCount(1);
        const box = await heading.boundingBox();
        const main = await page.locator('main').boundingBox();
        expect(box!.x - main!.x).toBeGreaterThanOrEqual(8);
      }
    }
  });

  // R7: an author who forgets `kn.page` gets its margins, on a wide and on a phone screen.
  test('a view without a page frame gets the page\'s margins', async ({ page, request }) => {
    const node = (id: string, type: string, props: Json, children?: Json[]): Json => ({ kind: 'component', id, type,
      componentVersion: '1.0.0', props, slots: children === undefined ? {} : { children }, events: {} });
    const header = node('title', 'kn.page-header', { title: 'Margins' });
    const inset = async (nodes: Json[]) => {
      const view = await makeView(request, owned, definition(nodes));
      const row = await makeRoute(request, owned, routeRow(`/app/${segment()}`, { kind: 'view', ref: view.name }));
      await page.goto(shellPath(row.path));
      const title = page.locator('main header', { has: page.getByRole('heading', { level: 1, name: 'Margins' }) });
      await expect(title).toBeVisible();
      const box = (await title.boundingBox())!;
      const main = (await page.locator('main').boundingBox())!;
      return { left: Math.round(box.x - main.x), right: Math.round(main.x + main.width - box.x - box.width) };
    };
    await signIn(page);
    for (const width of [1280, 390]) {
      await page.setViewportSize({ width, height: 800 });
      const framed = await inset([node('page', 'kn.page', {}, [header])]);
      expect(framed.left).toBeGreaterThanOrEqual(8);
      expect(await inset([header])).toEqual(framed);
    }
  });

  // R2, R3: the caller's `ui.home.route`, not the seeded app home.
  test('the root, the brand and not-found open the home route', async ({ page, request }) => {
    const view = await makeView(request, owned);
    const row = await makeRoute(request, owned, routeRow(`/app/${segment()}`, { kind: 'view', ref: view.name }));
    const restore = await writeTenantSetting(request, 'ui.home.route', row.name);
    try {
      await signIn(page);
      const home = shellPath(row.path);
      await page.goto(shellPath('/'));
      await expect(page).toHaveURL(new RegExp(`${home}$`));
      await expect(page.locator('header').getByRole('link').first()).toHaveAttribute('href', home);
      await page.goto(shellPath(`/app/${segment()}/missing`));
      await expect(page.getByTestId('not-found-page').getByRole('link')).toHaveAttribute('href', home);
    } finally {
      await restore();
    }
  });
});
