// The dedicated setup pages use the generated config editor with their own routes.
import { expect, requireSlices, tenantPath, test } from '../../support/ui';
import { forSlice } from '../../support/slices';

for (const [slice, collection, heading] of [
  ['p2/47', 'seal-rules', 'Seal rules'],
  ['p10/01', 'lifecycles', 'Lifecycles'],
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
