/**
 * P5.12 — the tenant mail relay page (kn-dev specs/p5/12-tenant-mail-relay.md C13, C14), in a browser.
 *
 * The page is the seeded setup view `kn-notify.email-relay` of kn-notify's package, on the setup
 * hub under Administration: the relay settings (`kn.settings`, category `email`), a link to the
 * vault for the login, and the test send (`kn.email-test-send`). Tenant A has no relay of its own,
 * so its test send goes through the platform relay, and the block says so. The cases sign in as
 * tenant A's admin (UI_*), and run with traces and screenshots off, so no sign-in is recorded.
 */
import { expect } from '@playwright/test';

import { adminLogin, signIn, test, uiPath } from '../support/browser';
import { freshRecipient, waitForMail } from '../support/relay';
import { forSlice } from '../support/slices';

test.use({ trace: 'off', screenshot: 'off', video: 'off' });

test.describe('P5.12 tenant mail relay page', forSlice('p5/12'), () => {
  test('the relay page is on the setup hub and lists the relay settings', async ({ page }) => {
    await signIn(page);
    await page.goto(uiPath('/setup'));
    // By route name (the hub's `setup-item-<name>`): a name match also finds another entry whose
    // label mentions the relay, and strict mode refuses two.
    const entry = page.getByTestId('setup-item-kn-notify.email-relay');
    await expect(entry).toBeVisible({ timeout: 30_000 });
    await entry.click();
    await expect(page).toHaveURL(/\/m\/kn-notify\/email-relay$/);
    for (const key of ['notify.relay.host', 'notify.relay.port', 'notify.relay.tls', 'notify.relay.credential', 'notify.relay.from-address']) {
      await expect(page.locator(`[data-testid="setting-row"][data-key="${key}"]`), key).toBeVisible();
    }
    await expect(page.getByRole('button', { name: /send/i })).toBeVisible();
  });

  test('the test send shows the relay that delivered it', async ({ page, request }) => {
    await signIn(page);
    await page.goto(uiPath('/m/kn-notify/email-relay'));
    const recipient = page.getByRole('textbox', { name: /recipient/i });
    await expect(recipient).toHaveValue(adminLogin());
    const to = freshRecipient();
    await recipient.fill(to);
    await page.getByRole('button', { name: /send/i }).click();
    // The block's own live region: the shell's route and boot announcers are status regions too.
    const result = page.getByTestId('email-test-send-status');
    await expect(result).toContainText(/sent/i, { timeout: 45_000 });
    await expect(result).toContainText(/platform/i);
    await waitForMail(request, 'platform', to);
  });
});
