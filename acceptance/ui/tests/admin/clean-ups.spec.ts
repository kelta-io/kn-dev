/**
 * P8.44d: Setup → Clean-ups (spec specs/p8/44-data-safety.md, R30). A clean-up is turned on only after
 * its count is on the page. Status: written with the spec, not yet run.
 */
import { forSlice } from '../../support/slices';
import { api, expect, isRecord, requireSlices, tenantPath, test } from '../../support/ui';

const SWITCH = 'flows.log-retention.dry-run';
const VALUES = '/api/admin/setting-values';

test.describe('P8.44d clean-ups page', forSlice('p8/44d'), () => {
  requireSlices();

  test('a clean-up is turned on after its count is shown', async ({ page, request }) => {
    const stored = async (): Promise<string | null> => {
      const read = await api(request, 'GET', `${VALUES}?filter[key]=${SWITCH}`);
      expect(read.status, read.text).toBe(200);
      const rows = Array.isArray(read.body.data) ? read.body.data.filter(isRecord) : [];
      const own = rows.find((row) => isRecord(row.attributes) && row.attributes.scope === 'tenant');
      return own === undefined ? null : String(own.id);
    };
    expect(await stored(), 'the case starts from the default').toBeNull();
    try {
      await page.goto(tenantPath('/setup/clean-ups'));
      const row = page.getByRole('listitem').filter({ hasText: /finished flow runs/i });
      await expect(row).toContainText(/^.*\bOff\b/);
      // A clean-up that has not counted yet is counted first.
      const count = row.getByRole('button', { name: 'Count now' });
      if (await count.isVisible()) {
        await expect(row.getByRole('button', { name: 'Turn on' })).toBeDisabled();
        await count.click();
      }
      await expect(row).toContainText(/\d+ rows? (is|are) older than \d+ days/);
      await row.getByRole('button', { name: 'Turn on' }).click();
      const dialog = page.getByRole('dialog');
      await expect(dialog).toContainText(/\d+ rows?/);
      await dialog.getByRole('button', { name: 'Turn on' }).click();
      await expect(row).toContainText(/\bOn\b/);
      expect(await stored()).not.toBeNull();
    } finally {
      const id = await stored();
      if (id !== null) await api(request, 'DELETE', `${VALUES}/${id}`);
    }
  });
});
