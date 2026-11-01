/**
 * Kelta Next suite for kn-acceptance `kn/ui/auth/` (spec 11 Boot, R8, R13, C4, C5, C17, C21).
 * The agent guide's pitfall "an authenticated API call during UI bootstrap → a 401 there loops
 * login on every tenant", tested from the outside.
 * Status: not yet run. Environment: see ../../../support.ts.
 *
 * Every case that may spend a refresh token signs in on its own: the saved session is shared
 * by every other suite, and spec 09b rotates refresh tokens.
 */
import type { APIRequestContext, Page, Request } from '@playwright/test';
import {
  ADMIN,
  SIGNED_OUT,
  SLUG,
  UI_BASE_URL,
  expect,
  isRecord,
  requireSlices,
  signInThroughForm,
  tenantPath,
  test,
} from '../../../support';

interface Issuer {
  readonly issuer: string;
  readonly authorize: string;
  readonly clientId: string;
}

/** The tenant issuer and its authorization endpoint, from config.json and discovery. */
async function issuerOf(request: APIRequestContext): Promise<Issuer> {
  const config = (await (await request.get(`${UI_BASE_URL}/ui/shell/config.json`)).json()) as unknown;
  if (!isRecord(config) || typeof config.issuerBase !== 'string' || typeof config.clientId !== 'string') {
    throw new Error('config.json has no issuerBase or clientId');
  }
  const issuer = `${config.issuerBase}/${SLUG}`;
  const discovery = (await (await request.get(`${issuer}/.well-known/openid-configuration`)).json()) as unknown;
  if (!isRecord(discovery) || typeof discovery.authorization_endpoint !== 'string') {
    throw new Error(`no authorization_endpoint at ${issuer}`);
  }
  return { issuer, authorize: discovery.authorization_endpoint, clientId: config.clientId };
}

/** Counts top-level navigations to the authorization endpoint. */
function countAuthorizeTrips(page: Page, authorize: string): () => number {
  let trips = 0;
  page.on('request', (req: Request) => {
    if (req.isNavigationRequest() && req.frame() === page.mainFrame() && req.url().startsWith(authorize)) {
      trips += 1;
    }
  });
  return () => trips;
}

/** Replaces this workspace's stored session with `session` (the bootstrap cases only). */
async function plantSession(page: Page, session: Record<string, unknown>): Promise<void> {
  await page.addInitScript(
    ([key, value]) => {
      if (sessionStorage.getItem('acc-p111-planted') === null) {
        localStorage.setItem(key, value);
        sessionStorage.setItem('acc-p111-planted', '1');
      }
    },
    [`kelta_auth_tokens:${SLUG}`, JSON.stringify(session)] as const,
  );
}

test.describe('Shell boot (signed out)', () => {
  requireSlices();
  test.use({ storageState: SIGNED_OUT });

  test('the authorize request uses the tenant issuer and the tenant callback', async ({ page, request }) => {
    const { authorize, clientId } = await issuerOf(request);
    const navigation = page.waitForRequest((req) => req.isNavigationRequest() && req.url().startsWith(authorize));
    await page.goto(tenantPath('/app/home'));
    const params = new URL((await navigation).url()).searchParams;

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
});

test.describe('Shell boot (own sign-in)', () => {
  requireSlices();
  test.use({ storageState: SIGNED_OUT });

  test('a stale session leads to one sign-in, not a loop', async ({ page, request }) => {
    test.setTimeout(120_000);
    const { authorize } = await issuerOf(request);
    await signInThroughForm(page, ADMIN);
    // The API now refuses the stored access token; there is no refresh token to spend.
    await page.evaluate((key) => {
      const stored = JSON.parse(localStorage.getItem(key) ?? '{}') as Record<string, unknown>;
      localStorage.setItem(key, JSON.stringify({ ...stored, accessToken: 'acc-p111-stale', refreshToken: undefined }));
    }, `kelta_auth_tokens:${SLUG}`);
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
    await page.route(`**/${SLUG}/api/me/**`, (route) =>
      route.fulfill({
        status: 401,
        contentType: 'application/vnd.api+json',
        body: JSON.stringify({ errors: [{ status: '401', code: 'UNAUTHORIZED', title: 'Unauthorized' }] }),
      }),
    );
    const trips = countAuthorizeTrips(page, authorize);

    await page.goto(tenantPath('/app/home'));

    // The loop guard stops on the login page with a message and a button (spec Boot).
    await expect(page.getByTestId('login-page')).toBeVisible({ timeout: 45_000 });
    await expect(page.getByTestId('error-message')).toBeVisible();
    await page.waitForTimeout(5_000);
    expect(trips()).toBe(1);
    await expect(page.getByTestId('login-page')).toBeVisible();
  });

  test('a 503 during boot shows retry, not sign-in', async ({ page, request }) => {
    test.setTimeout(120_000);
    const { authorize } = await issuerOf(request);
    await signInThroughForm(page, ADMIN);
    await page.route(`**/${SLUG}/api/me/permissions`, (route) =>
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

    await page.unroute(`**/${SLUG}/api/me/permissions`);
    await bootError.getByRole('button', { name: /retry|try again/i }).click();
    await expect(page.getByTestId('user-menu-button')).toBeVisible();
  });
});
