/**
 * Kelta Next suite for kn-acceptance `kn/ui/shell/` (spec 11 Users, C19; review 2026-11-01,
 * finding 19; inventory row `core.identity-data.users`: "Users: list, create, edit,
 * deactivate"). An admin adds a user and gives them a way to sign in: a one-time sign-in link
 * minted by kn-identity (spec 09a Claim links).
 * Status: not yet run. Environment: see ../../support/ui.ts.
 *
 * Users are never deleted (spec 06 C12): the factory sets the user INACTIVE after the test.
 */
import { SLUG, expect, issuerOf, requireSlices, tenantPath, test, uniqueEmail } from '../../support/ui';
import { RecordDetailPage, RecordFormPage } from '../../support/pages';

test.describe('Users', () => {
  requireSlices('07');

  test('an admin creates a user and gets a sign-in link', async ({ page, request, data }) => {
    const { issuer } = await issuerOf(request);
    const email = uniqueEmail('user');
    data.trackUser(email);

    // New user: the record form over `users` (spec 06 checks every rule).
    await page.goto(tenantPath('/users'));
    await page.getByTestId('new-button').click();
    await expect(page).toHaveURL(new RegExp(`/${SLUG}/users/new$`));
    const form = new RecordFormPage(page);
    await expect(form.formFields).toBeVisible();
    await form.fill('email', email);
    await form.fill('firstName', 'Acc');
    await form.fill('lastName', 'P111');
    await form.saveButton.click();
    await page.waitForURL(new RegExp(`/${SLUG}/users/(?!new)[^/]+$`));
    const detail = new RecordDetailPage(page);
    await expect(detail.fieldValues).toContainText(email);

    // Create sign-in link: POST {issuer}/claim-links with the bearer token (spec 09a).
    const minted = page.waitForResponse(
      (response) => response.request().method() === 'POST' && response.url().split('?')[0] === `${issuer}/claim-links`,
    );
    await detail.action(/create sign-in link/i);
    const reply = await minted;
    expect(reply.status()).toBe(201);
    expect(reply.request().headers().authorization ?? '').toMatch(/^Bearer /);

    // Shown once, with Copy; closing the dialog discards it, and nothing stores it.
    const linkDialog = page.getByTestId('sign-in-link-dialog');
    await expect(linkDialog).toBeVisible();
    await expect(linkDialog).toContainText(`${issuer}/claim#`);
    await expect(linkDialog.getByRole('button', { name: /copy/i })).toBeVisible();
    const shown = (await linkDialog.textContent()) ?? '';
    const token = /\/claim#([A-Za-z0-9_-]+)/.exec(shown)?.[1] ?? '';
    expect(token).not.toBe('');
    await page.keyboard.press('Escape');
    await expect(linkDialog).toHaveCount(0);
    const stored = await page.evaluate(() =>
      [localStorage, sessionStorage].flatMap((store) =>
        Array.from({ length: store.length }, (_, i) => store.getItem(store.key(i) ?? '') ?? ''),
      ),
    );
    expect(stored.some((value) => value.includes(token))).toBe(false);
  });
});
