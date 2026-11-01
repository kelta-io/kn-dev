/**
 * Kelta Next suite for kn-acceptance `kn/ui/auth/` (spec 11 R10, R14, R16). Ports gate cases 8–9
 * of kn-acceptance `ui/tests/auth/workspaces.spec.ts` with the same titles, plus the bare-origin
 * chooser (spec Q2), which the reference could only unit-test.
 * Status: not yet run. Environment: see ../../../support.ts.
 *
 * The second workspace is only remembered by this browser: `acc-p111-other` need not exist.
 * Writing `kelta_auth_tokens:<slug>` for it is the one place a test writes the shell's session
 * format (spec Sign-in), as the reference does.
 */
import { SLUG, expect, requireSlices, tenantPath, test } from '../../../support';

const OTHER = 'acc-p111-other';

test.describe('Workspace sessions', () => {
  requireSlices();

  test('a new tab reuses the signed-in session', async ({ page, context }) => {
    await page.goto(tenantPath('/app'));
    await expect(page).not.toHaveURL(/\/login/);

    const second = await context.newPage();
    await second.goto(tenantPath('/app'));
    await expect(second).toHaveURL(new RegExp(`/${SLUG}/app`));
    await expect(second).not.toHaveURL(/\/login/);
    await expect(second.getByTestId('user-menu-button')).toBeVisible();
    await second.close();
  });

  test('the user menu offers other remembered workspaces and marks live sessions', async ({ page }) => {
    await page.goto(tenantPath('/app'));
    await expect(page).not.toHaveURL(/\/login/);

    await page.evaluate((other) => {
      const now = new Date().toISOString();
      const remembered = JSON.parse(localStorage.getItem('kelta_recent_tenants') ?? '[]') as unknown[];
      localStorage.setItem(
        'kelta_recent_tenants',
        JSON.stringify([{ slug: other, name: 'Other Workspace', users: [], lastUsedAt: now }, ...remembered]),
      );
      localStorage.setItem(`kelta_auth_tokens:${other}`, JSON.stringify({ accessToken: 'x', refreshToken: 'y', expiresAt: 0 }));
    }, OTHER);
    await page.reload();

    await page.getByTestId('user-menu-button').click();
    await page.getByTestId('switch-workspace-trigger').click();

    const other = page.getByTestId(`switch-workspace-${OTHER}`);
    await expect(other).toBeVisible();
    await expect(other).toContainText('Other Workspace');
    await expect(other.getByLabel('Signed in')).toBeVisible();
    await expect(page.getByTestId('all-workspaces-menu-item')).toBeVisible();
    await expect(page.getByTestId(`switch-workspace-${SLUG}`)).toHaveCount(0);
  });

  test('the bare origin lists remembered workspaces', async ({ page }) => {
    // Signing in (auth.setup.ts) remembered this workspace.
    await page.goto('/');

    const entry = page.getByTestId(`recent-tenant-${SLUG}`);
    await expect(entry).toBeVisible();
    await expect(entry.getByLabel('Signed in')).toBeVisible();
    // A way to enter any workspace by its slug.
    await expect(page.getByRole('textbox', { name: /workspace/i })).toBeVisible();

    await entry.click();
    await expect(page).toHaveURL(new RegExp(`/${SLUG}/app`));
  });
});
