/**
 * Kelta Next suite for kn-acceptance `kn/ui/auth/` (spec 11 R12, R15). Ports gate case 3 of
 * kn-acceptance `ui/tests/auth/logout.spec.ts` with the same title.
 * Status: not yet run. Environment: see ../../../support.ts.
 *
 * It signs in on its own (from an empty browser) so signing out never touches the saved
 * session the other suites use. It needs spec 09b's end-session endpoint (spec X5).
 */
import { expect, test } from '@playwright/test';
import { ADMIN, requireSlices, SIGNED_OUT, SLUG, signInThroughForm, tenantPath } from '../../../support';

test.use({ storageState: SIGNED_OUT });

test.describe('Logout', () => {
  requireSlices('09b');

  test('Sign out ends the session; protected pages then require login', async ({ page }) => {
    test.setTimeout(120_000);
    await signInThroughForm(page, ADMIN);
    const appOrigin = new URL(page.url()).origin;

    await page.getByTestId('user-menu-button').click();
    await page.getByTestId('logout-button').click();

    // Through the end-session endpoint (or straight to the post-logout URI, without one) back
    // to the workspace's login page with logged_out=true (spec R12).
    await page.waitForURL(
      (url) =>
        url.origin === appOrigin && url.pathname === `/${SLUG}/login` && url.searchParams.get('logged_out') === 'true',
      { timeout: 30_000 },
    );
    await expect(page.getByTestId('login-page')).toBeVisible();

    // A fresh tab has no sign-out mark, so the login page starts sign-in; with the provider
    // session ended, that shows kn-identity's form instead of signing straight back in.
    const freshTab = await page.context().newPage();
    await freshTab.goto(tenantPath('/login'), { waitUntil: 'load' });
    await expect(freshTab.locator('#username')).toBeVisible({ timeout: 45_000 });
    await freshTab.close();

    // A protected page now goes to the login page, and stays there.
    await page.goto(tenantPath('/app/home'));
    await expect(page).toHaveURL(new RegExp(`/${SLUG}/login`), { timeout: 30_000 });
    await expect(page.getByTestId('login-page')).toBeVisible();
    await expect(page.getByTestId('user-menu-button')).toHaveCount(0);
  });
});
