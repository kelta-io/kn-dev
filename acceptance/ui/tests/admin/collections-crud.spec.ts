/**
 * Kelta Next suite for `acceptance/ui/admin/` (spec 11 R17, C8, C13). Ports gate cases
 * 10–16 of kn-acceptance `ui/tests/admin/collections/collections-crud.spec.ts` with the same
 * titles, plus the server-side filter and the second confirmation. (review 2026-11-01, finding
 * 15) The page is the record-list block with its default test ids (pages.ts); (finding 13) the
 * inactive collection of "filters collections by status" is defined without waiting for a
 * record route it never gets.
 * Status: not yet run. Environment: see ../../support/ui.ts.
 */
import { SLUG, api, dialog, expect, requireSlices, test } from '../../support/ui';
import { CollectionsListPage } from '../../support/pages';

test.describe('Collections CRUD', () => {
  requireSlices('07');

  test('displays collections list page', async ({ page }) => {
    const list = new CollectionsListPage(page);
    await list.goto();

    await expect(list.container).toBeVisible();
  });

  test('shows collections table with data', async ({ page, data }) => {
    await data.defineCollection({}, {deferRecordRouteUntilAuthorized: true});

    const list = new CollectionsListPage(page);
    await list.goto();
    await list.waitForRows();

    expect(await list.rows.count()).toBeGreaterThan(0);
  });

  test('filters collections by name', async ({ page, data }) => {
    const collection = await data.defineCollection({ displayName: 'FilterTestCollection' }, {deferRecordRouteUntilAuthorized: true});

    const list = new CollectionsListPage(page);
    await list.goto();
    await list.waitForRows();
    await list.nameFilter.fill(collection.name);

    await expect(list.rows).toHaveCount(1);
    const names = await list.names();
    for (const name of names) {
      expect(name.toLowerCase()).toContain(collection.name.toLowerCase());
    }
  });

  test('filters collections by status', async ({ page, data }) => {
    const active = await data.defineCollection({ active: true }, {deferRecordRouteUntilAuthorized: true});
    const inactive = await data.defineCollection({ active: false }, {deferRecordRouteUntilAuthorized: true});

    const list = new CollectionsListPage(page);
    await list.goto();
    await list.waitForRows();
    await list.statusFilter.selectOption('active');
    await expect(list.rows.first()).toBeVisible();

    // With the status filter on, the active one is listed and the inactive one is not.
    await list.nameFilter.fill(active.name);
    await expect(list.rows).toHaveCount(1);
    await list.nameFilter.fill(inactive.name);
    await expect(list.rows).toHaveCount(0);
    await expect(list.emptyState).toBeVisible();
  });

  test('sorts collections by name', async ({ page, data }) => {
    await data.defineCollection({ displayName: 'Alpha Collection' }, {deferRecordRouteUntilAuthorized: true});
    await data.defineCollection({ displayName: 'Beta Collection' }, {deferRecordRouteUntilAuthorized: true});

    const list = new CollectionsListPage(page);
    await list.goto();
    await list.waitForRows();

    await list.sortBy('name');
    await expect(page.getByTestId('header-name')).toHaveAttribute('aria-sort', 'ascending');
    const ascending = await list.names();
    expect(ascending.length).toBeGreaterThan(1);

    await list.sortBy('name');
    await expect(page.getByTestId('header-name')).toHaveAttribute('aria-sort', 'descending');
    // The header flips before the re-sorted rows land.
    await expect.poll(async () => (await list.names())[0]).not.toBe(ascending[0]);
  });

  test('navigates to collection detail on row click', async ({ page, data }) => {
    await data.defineCollection({}, {deferRecordRouteUntilAuthorized: true});

    const list = new CollectionsListPage(page);
    await list.goto();
    await list.waitForRows();
    await list.row(0).click();

    await expect(page).toHaveURL(new RegExp(`/${SLUG}/collections/.+`));
  });

  test('deletes a collection with confirmation dialog', async ({ page, data }) => {
    const collection = await data.defineCollection({ displayName: 'ToDeleteCollection' }, {deferRecordRouteUntilAuthorized: true});

    const list = new CollectionsListPage(page);
    await list.goto();
    await list.waitForRows();
    await list.nameFilter.fill(collection.name);
    await expect(list.rows).toHaveCount(1);

    const deleted = page.waitForResponse(
      (response) => response.request().method() === 'DELETE' && response.url().includes(`/api/collections/${collection.id}`),
    );
    await list.delete(0);
    expect((await deleted).status()).toBe(204);

    // The list refetches from the server (spec C8): no reload needed.
    await expect(list.rows).toHaveCount(0);
  });

  test('filters run on the server', async ({ page, data }) => {
    const collection = await data.defineCollection({}, {deferRecordRouteUntilAuthorized: true});
    const list = new CollectionsListPage(page);
    await list.goto();
    await list.waitForRows();

    const filtered = page.waitForRequest(
      (req) => req.method() === 'GET' && decodeURIComponent(req.url()).includes(`filter[name][icontains]=${collection.name}`),
    );
    await list.nameFilter.fill(collection.name);
    await filtered;
    await expect(list.rows).toHaveCount(1);
  });

  test('deleting a collection with records asks again with the count', async ({ page, data }) => {
    const collection = await data.titledCollection({canRead: true, canCreate: true});
    await data.createRecord(collection, { title: 'one' });
    await data.createRecord(collection, { title: 'two' });

    const list = new CollectionsListPage(page);
    await list.goto();
    await list.waitForRows();
    await list.nameFilter.fill(collection.name);
    await expect(list.rows).toHaveCount(1);
    await list.delete(0);

    // 409 CONFIRMATION_REQUIRED: a second dialog with the count (spec C13).
    const second = dialog(page);
    await expect(second).toContainText('2 records');
    const forced = page.waitForResponse(
      (response) => response.request().method() === 'DELETE' && response.url().includes('confirmDestructive=true'),
    );
    await second.getByRole('button', { name: /delete/i }).click();
    expect((await forced).status()).toBe(204);
    await expect(list.rows).toHaveCount(0);
    expect((await api(page.request, 'GET', `/api/collections/${collection.id}`)).status).toBe(404);
  });
});
