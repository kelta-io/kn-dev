/**
 * Kelta Next suite for `acceptance/ui/shell/` (spec 11 R27; inventory row
 * `shell.resource-browser`). Ports the nine cases of kn-acceptance
 * `ui/tests/admin/building/resource-browser.spec.ts` and `resource-browser-crud.spec.ts` with
 * the same titles. The reference's search cases return early when the page failed; here a
 * failed page fails the test.
 * Status: not yet run. Environment: see ../../support/ui.ts.
 */
import { expect, requireSlices, test } from '../../support/ui';
import { RecordListPage, ResourceBrowserPage } from '../../support/pages';

test.describe('Resource Browser', () => {
  requireSlices('07');

  test('displays resource browser page', async ({ page }) => {
    const browser = new ResourceBrowserPage(page);
    await browser.goto();
    await expect(browser.container).toBeVisible();
  });

  test('shows collection cards grid or empty state', async ({ page }) => {
    const browser = new ResourceBrowserPage(page);
    await browser.goto();
    // System collections are listed too (spec R27), so the grid is never empty.
    await expect(browser.grid).toBeVisible();
    expect(await browser.cards.count()).toBeGreaterThan(0);
  });

  test('can search for collections', async ({ page, data }) => {
    const collection = await data.defineCollection({}, {deferRecordRouteUntilAuthorized: true});
    const browser = new ResourceBrowserPage(page);
    await browser.goto();

    await browser.search.fill(collection.name);
    await expect(browser.search).toHaveValue(collection.name);
    await expect(browser.cards).toHaveCount(1);
  });

  test('can clear search', async ({ page }) => {
    const browser = new ResourceBrowserPage(page);
    await browser.goto();
    const all = await browser.cards.count();

    await browser.search.fill('acc-p111-matches-nothing');
    await expect(browser.cards).toHaveCount(0);
    await browser.clearSearch.click();
    await expect(browser.search).toHaveValue('');
    await expect(browser.cards).toHaveCount(all);
  });

  test('shows results count when collections exist', async ({ page }) => {
    const browser = new ResourceBrowserPage(page);
    await browser.goto();
    const count = await browser.cards.count();
    await expect(browser.resultsCount).toContainText(String(count));
  });
});

test.describe('Resource Browser CRUD', () => {
  requireSlices('07');

  test('displays resource list for a collection', async ({ page, data }) => {
    const collection = await data.titledCollection({canRead: true});
    const list = RecordListPage.resources(page, collection.name);
    await list.goto();
    await expect(page).toHaveURL(new RegExp(`/resources/${collection.name}$`));
  });

  test('shows create button on resource list', async ({ page, data }) => {
    const collection = await data.titledCollection({canRead: true, canCreate: true});
    const list = RecordListPage.resources(page, collection.name);
    await list.goto();
    await expect(list.newButton.first()).toBeVisible();
  });

  test('navigates to create form', async ({ page, data }) => {
    const collection = await data.titledCollection({canRead: true, canCreate: true});
    const list = RecordListPage.resources(page, collection.name);
    await list.goto();
    await list.newButton.first().click();
    await expect(page).toHaveURL(new RegExp(`/resources/${collection.name}/new$`));
    await expect(page.getByTestId('form-fields')).toBeVisible();
  });

  test('shows records in data table after creation', async ({ page, data }) => {
    const collection = await data.titledCollection({canRead: true, canCreate: true});
    await data.createRecord(collection, { title: `Resource Test ${Date.now()}` });
    const list = RecordListPage.resources(page, collection.name);
    await list.goto();
    await expect(list.rows.first()).toBeVisible();
  });
});
