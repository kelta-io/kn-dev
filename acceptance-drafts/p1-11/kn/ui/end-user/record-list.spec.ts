/**
 * Kelta Next suite for kn-acceptance `kn/ui/end-user/` (spec 11 R20). Ports gate cases 31–35 of
 * kn-acceptance `ui/tests/end-user/record-list.spec.ts` with the same titles. The reference's
 * search, sort and pagination cases pass when the control is missing; here each control is
 * required and its effect checked (spec Record list).
 * Status: not yet run. Environment: see ../../../support.ts.
 */
import { api, expect, isRecord, requireSlices, test } from '../../../support';
import { RecordListPage } from '../pages';

test.describe('Record List', () => {
  requireSlices('07');

  test('displays record list for a collection', async ({ page, data }) => {
    const collection = await data.titledCollection();

    const list = RecordListPage.app(page, collection.name);
    await list.goto();

    await expect(page).toHaveURL(new RegExp(`/app/o/${collection.name}`));
    await expect(list.emptyState).toBeVisible();
  });

  test('shows data table with records', async ({ page, data }) => {
    const collection = await data.titledCollection();
    await data.createRecord(collection, { title: 'Record A' });
    await data.createRecord(collection, { title: 'Record B' });

    const list = RecordListPage.app(page, collection.name);
    await list.goto();

    await expect(list.rows).toHaveCount(2);
  });

  test('can search records', async ({ page, data }) => {
    const collection = await data.titledCollection();
    await data.createRecord(collection, { title: 'Searchable Item' });
    await data.createRecord(collection, { title: 'Other Item' });

    const list = RecordListPage.app(page, collection.name);
    await list.goto();
    await expect(list.rows).toHaveCount(2);
    await list.searchInput.fill('searchable');

    // Case-insensitive on the display field, on the server (spec 08 icontains).
    await expect(list.rows).toHaveCount(1);
    await expect(list.rows.first()).toContainText('Searchable Item');
  });

  test('can sort by column', async ({ page, data }) => {
    const collection = await data.titledCollection();
    await data.createRecord(collection, { title: 'Alpha' });
    await data.createRecord(collection, { title: 'Beta' });

    const list = RecordListPage.app(page, collection.name);
    await list.goto();
    const header = list.table.getByRole('columnheader', { name: 'Title' });

    await header.getByRole('button').click();
    await expect(header).toHaveAttribute('aria-sort', 'ascending');
    await expect.poll(() => list.column('Title')).toEqual(['Alpha', 'Beta']);

    await header.getByRole('button').click();
    await expect(header).toHaveAttribute('aria-sort', 'descending');
    await expect.poll(() => list.column('Title')).toEqual(['Beta', 'Alpha']);
  });

  test('shows pagination for large datasets', async ({ page, data }) => {
    const collection = await data.titledCollection();
    const settings = await api(page.request, 'GET', '/api/me/settings');
    const values = isRecord(settings.body.data) && isRecord(settings.body.data.attributes) ? settings.body.data.attributes : {};
    const pageSize = Number(values['query.page-size.default'] ?? 20);
    for (let i = 0; i <= pageSize; i += 1) {
      await data.createRecord(collection, { title: `Row ${String(i).padStart(3, '0')}` });
    }

    const list = RecordListPage.app(page, collection.name);
    await list.goto();

    await expect(list.pagination).toBeVisible();
    await expect(list.rows).toHaveCount(pageSize);
    await list.pagination.getByRole('button', { name: /next/i }).click();
    await expect(list.rows).toHaveCount(1);
  });
});
