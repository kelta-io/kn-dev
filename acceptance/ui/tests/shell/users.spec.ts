/**
 * Kelta Next suite for `acceptance/ui/shell/` (spec 11 Users, C19; review 2026-11-01,
 * finding 19; inventory row `core.identity-data.users`: "Users: list, create, edit,
 * deactivate"). An admin adds a user and is then offered the invitation and reset actions
 * (spec p2/17), no longer a one-time sign-in link.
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

    // The title is kept (specs and the frozen Phase 1 gate report name it). Since p2/17 the user
    // page offers the invitation and reset actions, not a sign-in link (kn-core's seeded
    // `core.users.detail` actions; delivery itself is the @p2-17 cases'), and none of them
    // mints a link just by opening the menu.
    const minted: string[] = [];
    page.on('request', (request) => {
      if (request.method() === 'POST' && request.url().split('?')[0] === `${issuer}/claim-links`) {
        minted.push(request.url());
      }
    });
    await detail.moreActions.click();
    await expect(page.getByRole('menuitem', { name: /invite user/i })).toBeVisible();
    await expect(page.getByRole('menuitem', { name: /reset password/i })).toBeVisible();
    await expect(page.getByRole('menuitem', { name: /create sign-in link/i })).toHaveCount(0);
    await page.keyboard.press('Escape');
    expect(minted).toEqual([]);
  });
});
