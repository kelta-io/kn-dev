/**
 * Kelta Next suite for kn-acceptance `kn/ui/auth/` (spec 11 R6, R7, C12). Ports gate cases 1–2
 * of kn-acceptance `ui/tests/auth/login.spec.ts` with the same titles.
 * Status: not yet run. Environment: see ../../../support.ts.
 */
import { expect, test } from '@playwright/test';
import { requireSlices, SIGNED_OUT, tenantPath } from '../../../support';

test.use({ storageState: SIGNED_OUT });

test.describe('Login Page', () => {
  requireSlices();

  test('displays error message on failed login', async ({ page }) => {
    // (review 2026-11-01, finding 5) `auth_failed` is no OAuth error code: the generic message.
    // `error_description` is never shown.
    await page.goto(tenantPath('/login?error=auth_failed&error_description=acc-p111-injected'));

    await expect(page.getByTestId('error-message')).toBeVisible();
    await expect(page.getByTestId('login-page')).not.toContainText('acc-p111-injected');
    // An error never starts sign-in by itself (spec R7, loop guard).
    await expect(page.getByTestId('login-page')).toBeVisible();
    await expect(page.locator('#username')).toHaveCount(0);
  });

  test('shows provider buttons on login page', async ({ page }) => {
    await page.goto(tenantPath('/login?logged_out=true'));

    const container = page.getByTestId('login-page');
    await expect(container).toBeVisible();
    // One sign-in button (spec C12), a plain button, not a form submit.
    await expect(container.locator('button[type="button"]')).toHaveCount(1);
    await expect(container.getByRole('button').first()).toBeVisible();
  });

  test('the login page starts sign-in at once when not signed out', async ({ page }) => {
    await page.goto(tenantPath('/login'));

    // Straight on to kn-identity's form (spec R6): no click.
    await expect(page.locator('#username')).toBeVisible({ timeout: 45_000 });
  });
});
