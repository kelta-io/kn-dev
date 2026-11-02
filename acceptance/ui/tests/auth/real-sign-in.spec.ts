/**
 * Kelta Next suite for kn-acceptance `kn/ui/auth/` (spec 11 R5, R13). Ports gate case 7 of
 * kn-acceptance `ui/tests/auth/real-sign-in.spec.ts` with the same title (reference #1388: a
 * login redirect loop broke sign-in on every tenant).
 * Status: not yet run. Environment: see ../../support/ui.ts.
 *
 * The reference suite runs this only with E2E_REAL_SIGN_IN=true, because its other suites
 * use direct-login tokens. Here every run signs in through the form (spec Q17), so it always
 * runs.
 */
import { expect, test } from '@playwright/test';
import { ADMIN, SIGNED_OUT, SLUG, requireSlices, signInThroughForm, tenantPath, waitUntilSignedIn } from '../../support/ui';

test.use({ storageState: SIGNED_OUT });

test.describe('Real sign-in', () => {
  requireSlices();

  test("signs in through kelta-auth's form and stays signed in", async ({ page }) => {
    test.setTimeout(120_000);
    let loginNavigationsAfterSignIn = 0;
    let signedIn = false;
    page.on('framenavigated', (frame) => {
      if (signedIn && frame === page.mainFrame() && new URL(frame.url()).pathname.endsWith('/login')) {
        loginNavigationsAfterSignIn += 1;
      }
    });

    await signInThroughForm(page, ADMIN);
    signedIn = true;

    // It stays: no bounce back to the login page once the app has settled.
    await page.waitForTimeout(5_000);
    await expect(page).not.toHaveURL(/\/login/);
    await expect(page.getByTestId('user-menu-button')).toBeVisible();
    expect(loginNavigationsAfterSignIn).toBe(0);
  });

  test('sign-in returns to the page that asked for it', async ({ page }) => {
    test.setTimeout(120_000);
    await page.goto(tenantPath('/setup'));

    await page.locator('#username').waitFor({ state: 'visible', timeout: 45_000 });
    await page.locator('#username').fill(ADMIN.username);
    await page.locator('#password').fill(ADMIN.password);
    await page.locator('#submit').click();
    await waitUntilSignedIn(page);

    await expect(page).toHaveURL(new RegExp(`/${SLUG}/setup$`));
    await expect(page.getByTestId('setup-home-page')).toBeVisible();
  });
});
