/**
 * Kelta Next suite for kn-acceptance `kn/ui/auth/` (spec 11 R11). Runs when spec 09b (refresh
 * rotation) lands, on a stack whose SPA access tokens live at most 5 minutes.
 * Status: not yet run. Environment: see ../../../support.ts, plus
 *   UI_ACCESS_TOKEN_TTL_S  the stack's SPA access-token lifetime in seconds (≤ 300). Unset: skip.
 *
 * It signs in on its own: refreshing spends the session's refresh token, and the saved
 * session is shared by every other suite.
 */
import {
  ADMIN,
  SIGNED_OUT,
  SLUG,
  expect,
  optional,
  requireSlices,
  signInThroughForm,
  tenantPath,
  test,
} from '../../../support';

const TTL_S = Number(optional('UI_ACCESS_TOKEN_TTL_S') ?? '0');

test.describe('Session refresh', () => {
  requireSlices('09b');
  test.skip(!(TTL_S > 0 && TTL_S <= 300), 'needs UI_ACCESS_TOKEN_TTL_S ≤ 300: a stack with short SPA access tokens');
  test.use({ storageState: SIGNED_OUT });

  test("a session survives its access token's expiry", async ({ page, context }) => {
    test.setTimeout((TTL_S + 120) * 1000);
    await signInThroughForm(page, ADMIN);
    const tokenRequests: number[] = [];
    page.on('request', (req) => {
      if (req.method() === 'POST' && /\/token$/.test(new URL(req.url()).pathname)) {
        tokenRequests.push(Date.now());
      }
    });

    // Past the access token's lifetime, with the tab open.
    await page.waitForTimeout((TTL_S + 10) * 1000);

    // The shell refreshed before expiry (30 s ahead, spec R11) and is still signed in.
    expect(tokenRequests.length).toBeGreaterThan(0);
    await page.goto(tenantPath('/app/home'));
    await expect(page).not.toHaveURL(/\/login/);
    await expect(page.getByTestId('user-menu-button')).toBeVisible();

    // A second tab adopts the rotated session instead of spending the old refresh token.
    const second = await context.newPage();
    await second.goto(tenantPath('/app/home'));
    await expect(second).toHaveURL(new RegExp(`/${SLUG}/app/home`));
    await expect(second.getByTestId('user-menu-button')).toBeVisible();
    await second.close();
  });
});
