// The dedicated setup pages use the generated config editor with their own routes.
import { randomUUID } from 'node:crypto';
import { api, expect, isRecord, requireSlices, tenantPath, test } from '../../support/ui';
import { forSlice } from '../../support/slices';

for (const [slice, collection, heading] of [
  ['p2/47', 'seal-rules', 'Seal rules'],
  ['p10/01', 'lifecycles', 'Lifecycles'],
  ['p10/07', 'snapshot-specs', 'Snapshot specs'],
]) {
  test.describe(`${heading} setup`, forSlice(slice), () => {
    requireSlices();

    test('opens the config list and its dedicated new form', async ({ page }) => {
      await page.goto(tenantPath(`/${collection}`));
      const editor = page.getByTestId('config-editor');
      await expect(editor).toHaveAttribute('data-config-type', collection);
      await expect(editor.getByRole('heading', { level: 1 })).toHaveText(heading);
      await expect(editor.getByTestId('config-list')).toBeVisible();
      await editor.getByRole('link', { name: /^new$/i }).click();
      await expect(page).toHaveURL(new RegExp(`/${collection}/new$`));
      await expect(editor.getByTestId('config-form')).toBeVisible();
      await expect(editor.getByTestId('error-message')).toHaveCount(0);
    });
  });
}

test.describe('Snapshot spec changes', forSlice('p10/07'), () => {
  requireSlices();

  test('creates a spec in Setup and reopens its saved version', async ({ page, request }) => {
    const name = `acc-snapshot-${randomUUID()}`;
    let id: string | undefined;
    try {
      await page.goto(tenantPath('/snapshot-specs/new'));
      const form = page.getByTestId('config-form');
      await form.getByRole('textbox', { name: /^name\b/i }).fill(name);
      await form.getByRole('textbox', { name: /^description\b/i }).fill('Pins invoice configuration');
      await form.getByRole('button', { name: /^save$/i }).click();
      await expect(page).toHaveURL(/\/snapshot-specs\/ssp_[0-9A-Za-z]{22}$/);
      id = page.url().split('/').pop();
      await expect(page.getByTestId('config-history').getByTestId('config-version')).toHaveCount(1);
      await page.reload();
      await expect(form.getByRole('textbox', { name: /^description\b/i })).toHaveValue('Pins invoice configuration');
    } finally {
      if (!id) {
        const result = await api(request, 'GET', `/api/snapshot-specs?filter[name][eq]=${encodeURIComponent(name)}`);
        const rows = Array.isArray(result.body.data) ? result.body.data.filter(isRecord) : [];
        if (rows[0]) id = String(rows[0].id);
      }
      if (id) expect((await api(request, 'DELETE', `/api/snapshot-specs/${id}`)).status).toBe(204);
    }
  });
});
