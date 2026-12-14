/**
 * Kelta Next suite for `acceptance/ui/auth/` (spec 11 Boot, R4, R8, R13, R29, C4, C5,
 * C17, C21). The agent guide's pitfall "an authenticated API call during UI bootstrap → a 401
 * there loops login on every tenant", tested from the outside.
 * Status: not yet run. Environment: see ../../support/ui.ts.
 *
 * Every case that may spend a refresh token signs in on its own: the saved session is shared
 * by every other suite, and spec 09b rotates refresh tokens.
 *
 * Trips (spec Loop guard, review 2026-11-01 finding 9): a tab makes at most two automatic trips
 * in 5 minutes, and Ready never resets the count. The login page's own start during
 * `signInThroughForm` is this tab's first, so a case that signs in and then breaks the session
 * sees at most one more trip.
 */
import type { Page } from '@playwright/test';
import {
  ADMIN,
  KEYS,
  NO_API_USER,
  SIGNED_OUT,
  SLUG,
  UI_BASE_URL,
  WAITS,
  countAuthorizeTrips,
  countTokenRequests,
  expect,
  issuerCorsHeaders,
  issuerOf,
  requireSlices,
  signInThroughForm,
  submitSignInForm,
  tenantPath,
  test,
} from '../../support/ui';

/** Replaces this workspace's stored session with `session` (the bootstrap cases only). */
async function plantSession(page: Page, session: Record<string, unknown>): Promise<void> {
  await page.addInitScript(
    ([key, value]) => {
      if (sessionStorage.getItem('acc-p111-planted') === null) {
        localStorage.setItem(key, value);
        sessionStorage.setItem('acc-p111-planted', '1');
      }
    },
    [KEYS.session, JSON.stringify(session)] as const,
  );
}

/** Rewrites fields of this tab's stored session (a stale session, spec Sign-in). */
async function editSession(page: Page, changes: Record<string, unknown>): Promise<void> {
  await page.evaluate(
    ([key, patch]) => {
      const stored = JSON.parse(localStorage.getItem(key) ?? '{}') as Record<string, unknown>;
      localStorage.setItem(key, JSON.stringify({ ...stored, ...(JSON.parse(patch) as Record<string, unknown>) }));
    },
    [KEYS.session, JSON.stringify(changes)] as const,
  );
}

async function storedSession(page: Page): Promise<string | null> {
  return page.evaluate((key) => localStorage.getItem(key), KEYS.session);
}

const UNAUTHORIZED = {
  status: 401,
  contentType: 'application/vnd.api+json',
  body: JSON.stringify({ errors: [{ status: '401', code: 'UNAUTHORIZED', title: 'Unauthorized' }] }),
};

/**
 * The boot's caller reads: `GET /api/me` (with `include=permissions`, spec p2/40 → `/api/me`) or
 * `GET /api/me/permissions`, whichever the shell sends.
 */
function isMeCall(url: URL): boolean {
  return url.pathname === `/${SLUG}/api/me` || url.pathname.startsWith(`/${SLUG}/api/me/`);
}

test.describe('Shell boot (signed out)', () => {
  requireSlices();
  test.use({ storageState: SIGNED_OUT });

  test('the authorize request uses the tenant issuer and the tenant callback', async ({ page, request }) => {
    const { authorize, clientId, origin } = await issuerOf(request);
    const navigation = page.waitForRequest((req) => req.isNavigationRequest() && req.url().startsWith(authorize));
    await page.goto(tenantPath('/app/home'));
    const url = new URL((await navigation).url());
    const params = url.searchParams;

    expect(url.origin).toBe(origin);
    expect(params.get('response_type')).toBe('code');
    expect(params.get('client_id')).toBe(clientId);
    expect(params.get('redirect_uri')).toBe(`${UI_BASE_URL}/${SLUG}/auth/callback`);
    expect((params.get('scope') ?? '').split(' ')).toEqual(expect.arrayContaining(['openid', 'profile', 'email']));
    expect(params.get('code_challenge_method')).toBe('S256');
    expect(params.get('code_challenge') ?? '').toMatch(/^[A-Za-z0-9_-]{43}$/);
    // 32 random bytes, base64url: 43 characters.
    expect(params.get('state') ?? '').toMatch(/^[A-Za-z0-9_-]{43}$/);
    expect(params.get('nonce') ?? '').toMatch(/^[A-Za-z0-9_-]{43}$/);
    expect(params.get('prompt')).toBeNull();
  });

  test('no authenticated request before sign-in', async ({ page }) => {
    const sent: Array<{ path: string; authorized: boolean }> = [];
    page.on('request', (req) => {
      const url = new URL(req.url());
      if (url.origin === new URL(UI_BASE_URL).origin) {
        sent.push({ path: url.pathname, authorized: req.headers().authorization !== undefined });
      }
    });

    await page.goto(tenantPath('/app/home'));
    await expect(page.locator('#username')).toBeVisible({ timeout: 45_000 });

    expect(sent.filter((entry) => entry.authorized), 'requests with Authorization').toEqual([]);
    // Before sign-in the shell calls exactly one API path: the anonymous tenant view (spec C4).
    const apiPaths = [...new Set(sent.map((entry) => entry.path).filter((path) => path.startsWith(`/${SLUG}/api/`)))];
    expect(apiPaths).toEqual([`/${SLUG}/api/tenants`]);
  });

  test('a stored session of another issuer is discarded', async ({ page }) => {
    const foreign = 'acc-p111-foreign-token';
    await plantSession(page, {
      accessToken: foreign,
      idToken: foreign,
      expiresAt: Date.now() + 3_600_000,
      issuer: `https://acc-p111.invalid/${SLUG}`,
    });
    const carried: string[] = [];
    page.on('request', (req) => {
      if ((req.headers().authorization ?? '').includes(foreign)) {
        carried.push(req.url());
      }
    });

    await page.goto(tenantPath('/app/home'));

    await expect(page.locator('#username')).toBeVisible({ timeout: 45_000 });
    expect(carried, 'requests that carried the foreign token').toEqual([]);
  });

  test('discovery 503 on the login page shows retry, no trip', async ({ page, request }) => {
    // (review 2026-11-01, finding 10) A discovery failure records no trip and never loops.
    const { authorize, discovery } = await issuerOf(request);
    await page.route(discovery, (route) =>
      route.fulfill({ status: 503, headers: { ...issuerCorsHeaders(), 'Retry-After': '1' }, body: '' }),
    );
    const trips = countAuthorizeTrips(page, authorize);

    await page.goto(tenantPath('/login'));

    const bootError = page.getByTestId('bootstrap-error');
    await expect(bootError).toBeVisible({ timeout: 45_000 });
    expect(trips()).toBe(0);
    expect(await page.evaluate((key) => sessionStorage.getItem(key), KEYS.loginAttempts)).toBeNull();

    await page.unroute(discovery);
    await bootError.getByRole('button', { name: /retry|try again/i }).click();
    await expect(page.locator('#username')).toBeVisible({ timeout: 45_000 });
  });
});

test.describe('Shell boot (saved session)', () => {
  requireSlices();

  test('TENANT_NOT_FOUND during boot shows workspace not available, no trip', async ({ page, request }) => {
    // (review 2026-11-01, finding 10) A suspended or removed workspace: no retry, no sign-in,
    // and the stored session is kept. Boot stops at step 4, so no refresh token is spent.
    const { authorize } = await issuerOf(request);
    await page.route(`**/${SLUG}/api/tenants`, (route) =>
      route.fulfill({
        status: 404,
        contentType: 'application/vnd.api+json',
        body: JSON.stringify({ errors: [{ status: '404', code: 'TENANT_NOT_FOUND', title: 'Not Found' }] }),
      }),
    );
    const trips = countAuthorizeTrips(page, authorize);

    await page.goto(tenantPath('/app/home'));

    const unavailable = page.getByTestId('workspace-unavailable');
    await expect(unavailable).toBeVisible({ timeout: 45_000 });
    await expect(unavailable.locator('a[href="/"]')).toBeVisible();
    await page.waitForTimeout(3_000);
    expect(trips()).toBe(0);
    await expect(page).not.toHaveURL(/\/login/);
    expect(await storedSession(page)).not.toBeNull();
  });
});

test.describe('Shell boot (own sign-in)', () => {
  requireSlices();
  test.use({ storageState: SIGNED_OUT });

  test('a stale session leads to one sign-in, not a loop', async ({ page, request }) => {
    test.setTimeout(120_000);
    const { authorize } = await issuerOf(request);
    await signInThroughForm(page, ADMIN);
    // The API now refuses the stored access token, and the session has no refresh to try
    // (review 2026-11-01, finding 2: the refresh token is a cookie; without refreshExpiresAt
    // the shell does not refresh).
    await editSession(page, { accessToken: 'acc-p111-stale', refreshExpiresAt: null });
    const trips = countAuthorizeTrips(page, authorize);

    await page.goto(tenantPath('/app/home'));

    // One trip to the provider; its session signs the browser straight back in.
    await expect(page.getByTestId('user-menu-button')).toBeVisible({ timeout: 45_000 });
    await page.waitForTimeout(5_000);
    expect(trips()).toBe(1);
    await expect(page).not.toHaveURL(/\/login/);
  });

  test('a 401 on every signed-in call stops after one trip to the provider', async ({ page, request }) => {
    test.setTimeout(120_000);
    const { authorize } = await issuerOf(request);
    await signInThroughForm(page, ADMIN);
    await page.route(isMeCall, (route) => route.fulfill(UNAUTHORIZED));
    const trips = countAuthorizeTrips(page, authorize);

    await page.goto(tenantPath('/app/home'));

    // The loop guard stops on the login page with a message and a button (spec Boot).
    await expect(page.getByTestId('login-page')).toBeVisible({ timeout: 45_000 });
    await expect(page.getByTestId('error-message')).toBeVisible();
    await page.waitForTimeout(5_000);
    expect(trips()).toBe(1);
    await expect(page.getByTestId('login-page')).toBeVisible();
  });

  test('a 401 on a page call after Ready stops after a bounded number of trips', async ({ page, request }) => {
    // (review 2026-11-01, finding 9) Boot succeeds, then a page's collections call answers 401:
    // the reference's #1388 shape. Ready must not reset the budget. The setup Collections page
    // lists `/api/collections`; the app's home no longer calls it.
    test.setTimeout(120_000);
    const { authorize } = await issuerOf(request);
    await signInThroughForm(page, ADMIN);
    await page.route(`**/${SLUG}/api/collections**`, (route) => route.fulfill(UNAUTHORIZED));
    const trips = countAuthorizeTrips(page, authorize);

    await page.goto(tenantPath('/collections'));

    await expect(page.getByTestId('login-page')).toBeVisible({ timeout: 60_000 });
    await expect(page.getByTestId('error-message')).toBeVisible();
    await page.waitForTimeout(5_000);
    expect(trips()).toBeLessThanOrEqual(1);
    await expect(page.getByTestId('login-page')).toBeVisible();
    // A click on Sign in is a manual trip: always allowed.
    const manual = page.waitForRequest((req) => req.isNavigationRequest() && req.url().startsWith(authorize));
    await page.getByTestId('login-page').locator('button[type="button"]').first().click();
    await manual;
  });

  test('a 503 during boot shows retry, not sign-in', async ({ page, request }) => {
    test.setTimeout(120_000);
    const { authorize } = await issuerOf(request);
    await signInThroughForm(page, ADMIN);
    await page.route(isMeCall, (route) =>
      route.fulfill({
        status: 503,
        headers: { 'Retry-After': '1' },
        contentType: 'application/vnd.api+json',
        body: JSON.stringify({ errors: [{ status: '503', code: 'DATABASE_BUSY', title: 'Service Unavailable' }] }),
      }),
    );
    const trips = countAuthorizeTrips(page, authorize);

    await page.goto(tenantPath('/app/home'));

    const bootError = page.getByTestId('bootstrap-error');
    await expect(bootError).toBeVisible({ timeout: 45_000 });
    await expect(page).not.toHaveURL(/\/login/);
    expect(trips()).toBe(0);

    await page.unroute(isMeCall);
    await bootError.getByRole('button', { name: /retry|try again/i }).click();
    await expect(page.getByTestId('user-menu-button')).toBeVisible();
  });

  test('a user without API_ACCESS sees access denied, not sign-in', async ({ page, request }) => {
    // (review 2026-11-01, finding 10) Every boot load answers 403 (spec 06 R26): the boot
    // access-denied page, with the email from the ID token and Sign out. Never a trip.
    test.skip(NO_API_USER === null, WAITS.noApi);
    test.setTimeout(120_000);
    const { authorize } = await issuerOf(request);
    const trips = countAuthorizeTrips(page, authorize);

    await submitSignInForm(page, NO_API_USER as NonNullable<typeof NO_API_USER>);

    const denied = page.getByTestId('unauthorized-page');
    await expect(denied).toBeVisible({ timeout: 60_000 });
    await expect(denied.getByText(/^Logged in as: .+/)).toBeVisible();
    await expect(denied.getByRole('button', { name: /sign out/i })).toBeVisible();
    await page.waitForTimeout(5_000);
    // The login page's own start only.
    expect(trips()).toBe(1);
    await expect(page).not.toHaveURL(/\/login/);
  });
});

test.describe('Shell boot (refresh at boot)', () => {
  requireSlices('09b');
  test.use({ storageState: SIGNED_OUT });

  test('an invalid refresh token at boot leads to one sign-in', async ({ page, request }) => {
    // (review 2026-11-01, finding 10) The access token has expired and the refresh answers
    // invalid_grant: the session ends and one automatic trip signs the browser back in.
    test.setTimeout(120_000);
    const { authorize, token } = await issuerOf(request);
    await signInThroughForm(page, ADMIN);
    await editSession(page, { expiresAt: Date.now() - 1_000 });
    await page.route(token, (route) =>
      (route.request().postData() ?? '').includes('grant_type=refresh_token')
        ? route.fulfill({
            status: 400,
            headers: issuerCorsHeaders(),
            contentType: 'application/json',
            body: JSON.stringify({ error: 'invalid_grant' }),
          })
        : route.continue(),
    );
    const refreshes = countTokenRequests(page, token, 'refresh_token');
    const trips = countAuthorizeTrips(page, authorize);

    await page.goto(tenantPath('/app/home'));

    await expect(page.getByTestId('user-menu-button')).toBeVisible({ timeout: 60_000 });
    await page.waitForTimeout(5_000);
    expect(refreshes()).toBe(1);
    expect(trips()).toBe(1);
    await expect(page).not.toHaveURL(/\/login/);
  });

  test('a refresh 503 at boot shows retry', async ({ page, request }) => {
    // (review 2026-11-01, finding 10) Any refresh failure but 401 and invalid_grant keeps the
    // session: bootstrap-error with Retry, no trip.
    test.setTimeout(120_000);
    const { authorize, token } = await issuerOf(request);
    await signInThroughForm(page, ADMIN);
    await editSession(page, { expiresAt: Date.now() - 1_000 });
    await page.route(token, (route) =>
      (route.request().postData() ?? '').includes('grant_type=refresh_token')
        ? route.fulfill({ status: 503, headers: { ...issuerCorsHeaders(), 'Retry-After': '1' }, body: '' })
        : route.continue(),
    );
    const trips = countAuthorizeTrips(page, authorize);

    await page.goto(tenantPath('/app/home'));

    const bootError = page.getByTestId('bootstrap-error');
    await expect(bootError).toBeVisible({ timeout: 60_000 });
    expect(trips()).toBe(0);
    await expect(page).not.toHaveURL(/\/login/);
    expect(await storedSession(page)).not.toBeNull();

    // The real refresh cookie was never spent: Retry refreshes and signs in.
    await page.unroute(token);
    await bootError.getByRole('button', { name: /retry|try again/i }).click();
    await expect(page.getByTestId('user-menu-button')).toBeVisible({ timeout: 45_000 });
  });
});
