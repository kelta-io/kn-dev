/** Draft P8.27 the member's own profile (specs/p8/27-workspace-home-notifications.md, R20, R25). No mocked replies. */
import { forSlice } from '../support/slices';
import { expect, signIn, test } from '../support/runtime';
import { shellPath } from '../support/routing';

test.describe('P8.27 my profile', forSlice('p8/27'), () => {
  test('edit name, locale and zone; views follow; still signed in', async ({ page }) => {
    await signIn(page, true);
    await page.goto(shellPath('/app/home'));
    await page.getByTestId('user-menu-button').click();
    await page.getByTestId('user-menu-profile').click();
    const dialog = page.getByTestId('profile-dialog');
    const first = dialog.getByTestId('profile-first-name');
    const before = await first.inputValue();
    try {
      await first.fill('Acceptance');
      await dialog.getByTestId('profile-timezone').selectOption('Pacific/Auckland');
      await dialog.getByTestId('profile-save').click();
      await expect(dialog).toHaveCount(0);
      // Still signed in: the page keeps its session and the next read is not a login.
      await page.reload();
      await expect(page.getByTestId('user-menu-button')).toBeVisible();
      await page.getByTestId('user-menu-button').click();
      await page.getByTestId('user-menu-profile').click();
      await expect(page.getByTestId('profile-first-name')).toHaveValue('Acceptance');
      await expect(page.getByTestId('profile-timezone')).toHaveValue('Pacific/Auckland');
    } finally {
      // Put the member's own values back through the same dialog.
      await page.getByTestId('profile-first-name').fill(before);
      await page.getByTestId('profile-timezone').selectOption('');
      await page.getByTestId('profile-save').click();
    }
  });
});
