/**
 * Kelta Next suite for kn-acceptance `kn/ui/auth/` (spec 11 R2, R4, C6, C24). Ports gate cases 4–6
 * of kn-acceptance `ui/tests/auth/unauthorized.spec.ts` with the same titles, plus the
 * in-place case for a user without the page's permission. From slice p2/09a the member's route
 * table holds only the routes the member may open, so that case expects the not-found page in
 * place once p2/09a is built (spec p2/09a C3, its open question Q1).
 * Status: not yet run. Environment: see ../../support/ui.ts.
 */
import { NOT_FOUND_DESCRIPTION, setupMfeBuilt } from '../../support/setup-mfe';
import { MEMBER, STORAGE, SLUG, WAITS, expect, requireSlices, tenantPath, test } from '../../support/ui';

test.describe('Unauthorized Page', () => {
  requireSlices();

  test('renders the access-denied page for a signed-in user', async ({ page }) => {
    await page.goto(tenantPath('/unauthorized'));

    const container = page.getByTestId('unauthorized-page');
    await expect(container).toBeVisible();
    await expect(container.getByRole('heading', { name: 'Access Denied' })).toBeVisible();
    await expect(container.getByText(/^Logged in as: /)).toBeVisible();
  });

  test("Go to Dashboard leaves the page for the tenant's app", async ({ page }) => {
    await page.goto(tenantPath('/unauthorized'));

    await page.getByRole('button', { name: 'Go to Dashboard' }).click();

    await expect(page).toHaveURL(new RegExp(`/${SLUG}/app(/|$|\\?)`));
    await expect(page.getByTestId('unauthorized-page')).toHaveCount(0);
  });

  test('Go Back returns to the previous page', async ({ page }) => {
    await page.goto(tenantPath('/app/home'));
    await expect(page).toHaveURL(new RegExp(`/${SLUG}/app/home`));

    await page.goto(tenantPath('/unauthorized'));
    await expect(page.getByTestId('unauthorized-page')).toBeVisible();

    await page.getByRole('button', { name: 'Go Back' }).click();

    await expect(page).toHaveURL(new RegExp(`/${SLUG}/app/home`));
  });
});

test.describe('Unauthorized Page (member user)', () => {
  requireSlices();
  test.skip(MEMBER === null, WAITS.member);
  test.use({ storageState: STORAGE.member });

  test('a page the user may not open shows access denied in place', async ({ page }) => {
    // (review 2026-11-01, finding 17) `/resources` needs VIEW_SETUP like the rest of setup (C24);
    // `/users` needs one of MANAGE_USERS, VIEW_ALL_DATA, MODIFY_ALL_DATA.
    for (const path of ['/setup', '/collections', '/resources', '/users']) {
      await page.goto(tenantPath(path));
      // In place: the URL stays (spec C6); Phase 1 shows the access-denied page.
      await expect(page).toHaveURL(new RegExp(`/${SLUG}${path}$`));
      if (setupMfeBuilt()) {
        // Spec p2/09a C3: the route is not in the member's table, so the page is not-found.
        const notFound = page.getByTestId('not-found-page');
        await expect(notFound).toBeVisible();
        await expect(notFound).toContainText(NOT_FOUND_DESCRIPTION);
        await expect(page.getByTestId('unauthorized-page')).toHaveCount(0);
      } else {
        await expect(page.getByTestId('unauthorized-page')).toBeVisible();
      }
    }
    // The app itself stays open to the user.
    await page.goto(tenantPath('/app/home'));
    await expect(page.getByTestId('unauthorized-page')).toHaveCount(0);
  });
});
