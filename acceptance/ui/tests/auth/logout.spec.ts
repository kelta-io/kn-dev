/**
 * Kelta Next suite for `acceptance/ui/auth/` (spec 11 R12, R15). Ports gate case 3 of
 * kn-acceptance `ui/tests/auth/logout.spec.ts` with the same title, plus (review 2026-11-01,
 * finding 6) what sign-out removes and what another tab of the workspace does.
 * Status: not yet run. Environment: see ../../support/ui.ts.
 *
 * Each case signs in on its own (from an empty browser) so signing out never touches the saved
 * session the other suites use. It needs spec 09b's end-session endpoint (spec X5).
 */
import type { Page } from '@playwright/test';
import {
  ADMIN,
  api,
  isRecord,
  KEYS,
  SIGNED_OUT,
  SLUG,
  countAuthorizeTrips,
  expect,
  issuerOf,
  refreshCookieName,
  requireSlices,
  runsWhen,
  signInThroughForm,
  slicesBuilt,
  tenantPath,
  test,
} from '../../support/ui';

test.use({ storageState: SIGNED_OUT });

async function signOut(page: Page): Promise<void> {
  const appOrigin = new URL(page.url()).origin;
  await page.getByTestId('user-menu-button').click();
  await page.getByTestId('user-menu-sign-out').click();
  // Through the end-session endpoint (or straight to the post-logout URI, without one) back
  // to the workspace's login page with logged_out=true (spec R12).
  await page.waitForURL(
    (url) => url.origin === appOrigin && url.pathname === `/${SLUG}/login` && url.searchParams.get('logged_out') === 'true',
    { timeout: 30_000 },
  );
}

test.describe('Logout', () => {
  requireSlices('09b');

  test('Sign out ends the session; protected pages then require login', async ({ page }) => {
    test.setTimeout(120_000);
    await signInThroughForm(page, ADMIN);

    await signOut(page);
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

  test("sign-out removes the workspace's session and keeps server recents", async ({ page, data, request }) => {
    test.skip(!slicesBuilt('07'), runsWhen('07'));
    test.setTimeout(120_000);
    const { issuer, endSession } = await issuerOf(request);
    const collection = await data.titledCollection({canRead: true, canCreate: true});
    const id = await data.createRecord(collection, { title: 'Opened before sign-out' });
    await signInThroughForm(page, ADMIN);
    await page.goto(tenantPath(`/app/o/${collection.name}/${id}`));
    await expect(page.getByTestId('field-values')).toBeVisible();
    // P8/27 R6–R9: an opened record belongs to the member's own server setting. Sign-out
    // removes the browser session, while the setting survives for the member's next session.
    const recents = async () => {
      const reply = await api(request, 'GET', '/api/me/setting-values?filter[key]=ui.recent');
      expect(reply.status).toBe(200);
      const rows = Array.isArray(reply.body.data) ? reply.body.data.filter(isRecord) : [];
      const row = rows.find((item) => isRecord(item.attributes) && item.attributes.key === 'ui.recent');
      const value = row && isRecord(row.attributes) ? row.attributes.value : null;
      return Array.isArray(value) ? value : [];
    };
    await expect.poll(recents, { timeout: 15_000 }).toContainEqual({ collection: collection.name, id });
    expect(await page.evaluate((key) => localStorage.getItem(key), KEYS.legacyRecentRecords)).toBeNull();
    // (spec 09b finding 17) Sign-out reaches end-session as a POST form: the ID token is in the
    // body, never in the URL.
    const endSessionCalls: { method: string; url: string; body: string }[] = [];
    page.on('request', (req) => {
      if (endSession !== null && req.isNavigationRequest() && req.url().startsWith(endSession)) {
        endSessionCalls.push({ method: req.method(), url: req.url(), body: req.postData() ?? '' });
      }
    });

    await signOut(page);

    expect(endSessionCalls.map((call) => call.method)).toEqual(['POST']);
    expect(endSessionCalls[0]?.url ?? '').not.toContain('id_token_hint');
    expect(endSessionCalls[0]?.body ?? '').toContain('id_token_hint=');

    const left = await page.evaluate(
      (keys) => ({
        session: localStorage.getItem(keys.session),
        legacyRecentRecords: localStorage.getItem(keys.legacyRecentRecords),
        loginAttempts: sessionStorage.getItem(keys.loginAttempts),
        loggedOut: sessionStorage.getItem(keys.loggedOut),
        recentWorkspaces: localStorage.getItem(keys.recentWorkspaces) ?? '',
      }),
      KEYS,
    );
    expect(left.session).toBeNull();
    expect(left.legacyRecentRecords).toBeNull();
    expect(await recents()).toContainEqual({ collection: collection.name, id });
    expect(left.loginAttempts).toBeNull();
    expect(left.loggedOut).not.toBeNull();
    // Remembered workspaces keep the slug and the email by design (spec R14); Forget removes them.
    expect(left.recentWorkspaces).toContain(SLUG);
    // End-session cleared the refresh cookie (spec 09b, spec 11 X16).
    const cookies = await page.context().cookies(`${issuer}/oauth2/token`);
    expect(cookies.map((cookie) => cookie.name)).not.toContain(refreshCookieName(issuer));
  });

  test('another tab of the workspace shows the login page', async ({ page, context, request }) => {
    test.setTimeout(120_000);
    const { authorize } = await issuerOf(request);
    await signInThroughForm(page, ADMIN);
    const other = await context.newPage();
    await other.goto(tenantPath('/app/home'));
    await expect(other.getByTestId('user-menu-button')).toBeVisible();
    const trips = countAuthorizeTrips(other, authorize);

    await signOut(page);

    // The other tab sees the session removed (storage event): the signed-out login page, its
    // Sign in button, and no automatic trip.
    await expect(other.getByTestId('login-page')).toBeVisible({ timeout: 15_000 });
    await expect(other.getByTestId('login-page').locator('button[type="button"]')).toHaveCount(1);
    await other.waitForTimeout(5_000);
    expect(trips()).toBe(0);
    await expect(other.locator('#username')).toHaveCount(0);
    await expect(other.getByTestId('user-menu-button')).toHaveCount(0);
    await other.close();
  });
});
