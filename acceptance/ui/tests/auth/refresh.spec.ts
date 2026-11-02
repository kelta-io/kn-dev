/**
 * Kelta Next suite for kn-acceptance `kn/ui/auth/` (spec 11 R10, R11, C23). Runs when spec 09b
 * (refresh rotation, the refresh cookie) lands.
 * Status: not yet run. Environment: see ../../support/ui.ts.
 *
 * Each case signs in on its own: refreshing spends the session's refresh token, and the saved
 * session is shared by every other suite.
 *
 * (review 2026-11-01, finding 14; replaces a case that needed a stack with access tokens of at
 * most 5 minutes, which made the shared saved session expire mid-run) The survival case moves
 * only its own session's `expiresAt` close: one of the three places a test writes the shell's
 * session format (spec Sign-in). Any stack runs it.
 */
import type { Page } from '@playwright/test';
import {
  ADMIN,
  KEYS,
  SIGNED_OUT,
  SLUG,
  countTokenRequests,
  expect,
  isRecord,
  issuerOf,
  refreshCookieName,
  requireSlices,
  signInThroughForm,
  tenantPath,
  test,
} from '../../support/ui';

/** Every value in this tab's localStorage and sessionStorage, for both origins it may use. */
async function storedValues(page: Page): Promise<string[]> {
  return page.evaluate(() => {
    const values: string[] = [];
    for (const store of [localStorage, sessionStorage]) {
      for (let i = 0; i < store.length; i += 1) {
        const key = store.key(i);
        if (key !== null) {
          values.push(store.getItem(key) ?? '');
        }
      }
    }
    return values;
  });
}

test.describe('Session refresh', () => {
  requireSlices('09b');
  test.use({ storageState: SIGNED_OUT });

  test("a session survives its access token's expiry", async ({ page, context, request }) => {
    test.setTimeout(120_000);
    const { token } = await issuerOf(request);
    await signInThroughForm(page, ADMIN);

    // The shell refreshes 30 s before expiresAt (spec R11): 35 s ahead leaves about 5 s.
    await page.evaluate((key) => {
      const stored = JSON.parse(localStorage.getItem(key) ?? '{}') as Record<string, unknown>;
      localStorage.setItem(key, JSON.stringify({ ...stored, expiresAt: Date.now() + 35_000 }));
    }, KEYS.session);
    const refreshes = countTokenRequests(page, token, 'refresh_token');
    await page.reload();
    await expect(page.getByTestId('user-menu-button')).toBeVisible();

    await expect.poll(() => refreshes(), { timeout: 15_000 }).toBe(1);
    await page.waitForTimeout(3_000);
    expect(refreshes()).toBe(1);
    await expect(page).not.toHaveURL(/\/login/);
    await expect(page.getByTestId('user-menu-button')).toBeVisible();

    // A second tab adopts the stored, refreshed session: it makes no token request.
    const second = await context.newPage();
    const secondRefreshes = countTokenRequests(second, token);
    await second.goto(tenantPath('/app/home'));
    await expect(second).toHaveURL(new RegExp(`/${SLUG}/app/home`));
    await expect(second.getByTestId('user-menu-button')).toBeVisible();
    await second.waitForTimeout(3_000);
    expect(secondRefreshes()).toBe(0);
    await second.close();
  });

  test('the refresh token is an HttpOnly cookie, never in storage', async ({ page, context, request }) => {
    // (review 2026-11-01, finding 2) The SPA client is a refreshTokenCookie client (spec 09b).
    test.setTimeout(120_000);
    const { issuer, token } = await issuerOf(request);
    const redeemed = page.waitForResponse(
      (response) =>
        response.request().method() === 'POST' &&
        response.url().split('?')[0] === token &&
        (response.request().postData() ?? '').includes('grant_type=authorization_code'),
      { timeout: 90_000 },
    );
    await signInThroughForm(page, ADMIN);

    // The token answer carries no refresh_token, and says when the cookie expires.
    const answer = (await (await redeemed).json()) as unknown;
    expect(isRecord(answer)).toBe(true);
    const body = answer as Record<string, unknown>;
    expect(body.refresh_token).toBeUndefined();
    expect(typeof body.refresh_expires_in).toBe('number');

    // The cookie: HttpOnly, SameSite=Strict, scoped to the tenant issuer's /oauth2/; Secure on
    // https (spec 09b Refresh cookie: `kn_rt` without Secure on an http loopback issuer).
    const name = refreshCookieName(issuer);
    const cookies = await context.cookies(`${issuer}/oauth2/token`);
    const cookie = cookies.find((item) => item.name === name);
    expect(cookie, `${name} on the tenant issuer`).toBeDefined();
    expect(cookie?.httpOnly).toBe(true);
    expect(cookie?.secure).toBe(new URL(issuer).protocol === 'https:');
    expect(cookie?.sameSite).toBe('Strict');
    expect(cookie?.path).toBe(`${new URL(issuer).pathname}/oauth2/`);

    // Script never sees it: not in document.cookie, not in storage.
    expect(await page.evaluate(() => document.cookie)).not.toContain(name);
    const values = await storedValues(page);
    expect(values.some((value) => value.includes(cookie?.value ?? '\u0000'))).toBe(false);
    const session = JSON.parse((await page.evaluate((key) => localStorage.getItem(key), KEYS.session)) ?? '{}') as Record<
      string,
      unknown
    >;
    expect(session.refreshToken).toBeUndefined();
    expect(typeof session.refreshExpiresAt).toBe('number');
  });
});
