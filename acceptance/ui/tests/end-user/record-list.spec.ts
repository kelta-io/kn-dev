/**
 * Kelta Next suite for `acceptance/ui/end-user/` (spec 11 R20). Ports gate cases 31–35 of
 * kn-acceptance `ui/tests/end-user/record-list.spec.ts` with the same titles. The reference's
 * search, sort and pagination cases pass when the control is missing; here each control is
 * required and its effect checked (spec Record list).
 * Status: not yet run. Environment: see ../../support/ui.ts.
 */
import { api, expect, isRecord, requireSlices, test } from '../../support/ui';
import { RecordListPage } from '../../support/pages';

test.describe('Record List', () => {
  requireSlices('07');

  test('displays record list for a collection', async ({ page, data }) => {
    const collection = await data.titledCollection({canRead: true});

    const list = RecordListPage.app(page, collection.name);
    await list.goto();

    await expect(page).toHaveURL(new RegExp(`/app/o/${collection.name}`));
    await expect(list.emptyState).toBeVisible();
  });

  test('shows data table with records', async ({ page, data }) => {
    const collection = await data.titledCollection({canRead: true, canCreate: true});
    await data.createRecord(collection, { title: 'Record A' });
    await data.createRecord(collection, { title: 'Record B' });

    const list = RecordListPage.app(page, collection.name);
    await list.goto();

    await expect(list.rows).toHaveCount(2);
  });

  test('can search records', async ({ page, data }) => {
    const collection = await data.titledCollection({canRead: true, canCreate: true});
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
    const collection = await data.titledCollection({canRead: true, canCreate: true});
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
    const collection = await data.titledCollection({canRead: true, canCreate: true});
    // (review 2026-11-01, finding 13) `/api/me/settings` answers one item per setting,
    // `{key, value, source}` (spec 04); the page size is the item whose key names it.
    const settings = await api(page.request, 'GET', '/api/me/settings?filter[key][in]=query.page-size.default');
    const item = (Array.isArray(settings.body.data) ? settings.body.data.filter(isRecord) : [])
      .map((row) => (isRecord(row.attributes) ? row.attributes : {}))
      .find((attributes) => attributes.key === 'query.page-size.default');
    expect(item, 'query.page-size.default in /api/me/settings').toBeDefined();
    const pageSize = Number(item?.value);
    expect(Number.isInteger(pageSize) && pageSize > 0).toBe(true);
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
