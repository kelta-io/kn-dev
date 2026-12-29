/**
 * The default list page (kn-dev spec ops/ui-ledger R25): a view picker, filter chips, density and
 * column controls, and the table. Summary tiles are not in the default. Environment: see
 * ../support/ui.ts.
 */
import { expect, requireSlices, test } from '../support/ui';
import { RecordListPage } from '../support/pages';

test.describe('Ledger list page (ops/ui-ledger R25)', () => {
  requireSlices('07');

  test('default list has view picker, filters and density', async ({ page, data }) => {
    const collection = await data.titledCollection({ canRead: true, canCreate: true });
    await data.createRecord(collection, { title: 'Alpha' });
    await data.createRecord(collection, { title: 'Beta' });
    const list = RecordListPage.app(page, collection.name);
    await list.goto();
    await expect(list.rows).toHaveCount(2);

    await expect(page.getByTestId('view-selector')).toBeVisible();
    await expect(page.getByTestId('column-chooser')).toBeVisible();
    await expect(page.getByTestId('kn-stat')).toHaveCount(0);

    // A filter shows as a chip; its remove button takes it away.
    await page.getByTestId('filter-add').click();
    const row = page.getByTestId('filter-row-0');
    await row.getByTestId('filter-field-0').click();
    await page.getByTestId('field-binder-row-title').click();
    await row.getByLabel('Operator').selectOption('eq');
    await row.getByLabel('Value').fill('Alpha');
    await expect(page.getByTestId('filter-chip-0')).toContainText('Alpha');
    await expect(list.rows).toHaveCount(1);
    await page.getByTestId('filter-chip-remove-0').click();
    await expect(page.getByTestId('list-filter-chips')).toHaveCount(0);
    await expect(list.rows).toHaveCount(2);

    // Density is the user's own setting: the page applies it at once.
    const density = page.getByTestId('list-density');
    await expect(density).toHaveValue('normal');
    await density.selectOption('compact');
    await expect(page.locator('html')).toHaveAttribute('data-density', 'compact');
    await density.selectOption('normal');
    await expect(page.locator('html')).toHaveAttribute('data-density', 'normal');
  });
});
