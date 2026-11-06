/**
 * P2.32 — the search setup page (kn-dev spec specs/p2/32-search.md → §9.10; R17, C16). Draft
 * contract: not implemented, not runtime evidence.
 *
 * Environment: see ../../support/ui.ts.
 */
import { expect, requireSlices, tenantPath, test, waitForContentReady } from '../../support/ui';
import { forSlice } from '../../support/slices';

test.describe('Search settings', forSlice('p2/32'), () => {
  requireSlices('07');

  test('the page shows counts and starts a reindex', async ({ page, data }) => {
    const collection = await data.titledCollection({ canRead: true, canCreate: true });
    await data.createRecord(collection, { title: 'Counted' });

    await page.goto(tenantPath('/setup/search'));
    const row = page.getByRole('row', { name: new RegExp(collection.displayName) });
    await waitForContentReady(page, row);

    await row.getByRole('button', { name: /reindex/i }).click();

    await expect(row.getByText(/pending|running|done/i)).toBeVisible();
    await expect(row.getByRole('cell', { name: '1', exact: true }).first()).toBeVisible({ timeout: 60_000 });
  });
});
