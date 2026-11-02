/**
 * P1.09a — the password sign-in form (spec: kn-dev/specs/p1/09a-identity-core.md, "Sign-in
 * form", "Sessions", "Passwords", R8–R12, R20, C5, C7, C8, C25, C27, C30, Q18).
 *
 * Kelta Next suite: runs on Kelta Next only, once slice 09a lands; before slice 10 on the test
 * stack (spec §6). Environment: ../support/identity.ts, plus OIDC_LOGIN_NAME (optional): the
 * username of the OIDC_USERNAME user, for the username case. The "a real browser" case needs
 * Playwright's Chromium. The cases that create users also wait for the users API (06, 08).
 */
import { expect, test } from '@playwright/test';
import {
  ALLOW_MUTATION,
  API_SLICES,
  Browser,
  MIN_FAILURE_MS,
  WAITS,
  admin,
  adminForMutation,
  afterPost,
  attr,
  authorizeUrl,
  claimUser,
  createUser,
  decodeJwt,
  defaultParams,
  deleteSetting,
  env,
  formWith,
  gateOnIdentitySlices,
  gateOnSlices,
  getDiscovery,
  getSetting,
  isRedirectTo,
  need,
  newVerifier,
  optional,
  platformForMutation,
  putSetting,
  stored,
  inChromium,
  randomToken,
  realBrowserSignIn,
  runAuthorize,
  setUserStatus,
  signIn,
  skipUnlessSettingDefined,
  slicesBuilt,
  type Form,
  type Page,
} from '../support/identity';
import { forSlice } from '../support/slices';

// review 2026-11-01, finding 11: 10 is not in the gate (the test edge stood in for it until it landed)
gateOnIdentitySlices();

const FAILURE_TEXT = 'Invalid email or password. Please try again.';
const EXPIRED_TEXT = 'Your sign-in page expired. Please sign in again.';

/** Starts an authorization request in `browser` and returns the sign-in page and its form. */
async function openForm(
  browser: Browser,
  extra: ReadonlyArray<readonly [string, string]> = [],
): Promise<{ page: Page; form: Form; redirectUri: string }> {
  const { document } = await getDiscovery(browser.request);
  const params = defaultParams(newVerifier(), { extra });
  const result = await runAuthorize(browser, authorizeUrl(document, params), params.redirectUri, null);
  expect(result.callback, 'a fresh browser gets the form, not a code').toBeNull();
  const form = formWith(result.last, 'password');
  expect(form, `the sign-in form; got ${result.last.status}: ${result.last.text.slice(0, 200)}`).not.toBeNull();
  return { page: result.last, form: form as Form, redirectUri: params.redirectUri };
}

/** Posts the form with a login name and password. */
async function post(browser: Browser, form: Form, username: string, password: string): Promise<Page> {
  return browser.postForm(form.action, { ...form.hidden, username, password });
}

/** A failed attempt: status 200, the form again with the failure text and no redirect. */
function expectFailure(page: Page, label: string): void {
  expect(page.status, `${label}: ${page.text.slice(0, 200)}`).toBe(200);
  expect(page.location, label).toBeNull();
  expect(page.text, label).toContain(FAILURE_TEXT);
}

test.describe('the form', () => {
  test('the form keeps today\'s ids and texts', async ({ playwright }) => {
    const browser = await Browser.open(playwright);
    try {
      const { page, form } = await openForm(browser);
      // R8
      expect(page.title).toBe('Sign In — Kelta Platform');
      expect(form.method).toBe('post');
      expect(new URL(form.action).pathname).toBe(`${new URL(env.issuer).pathname}/login`);
      expect(attr(form.markup.username, 'id')).toBe('username');
      expect(attr(form.markup.username, 'type')).toBe('text');
      expect(attr(form.markup.password, 'id')).toBe('password');
      expect(attr(form.markup.password, 'type')).toBe('password');
      const button = page.text.match(/<button\b[^>]*>([\s\S]*?)<\/button>/i);
      expect(button, 'a submit button').not.toBeNull();
      const tag = (button as RegExpMatchArray)[0];
      expect(attr(tag, 'id')).toBe('submit');
      expect(attr(tag, 'type')).toBe('submit');
      expect((attr(tag, 'class') ?? '').split(/\s+/)).toContain('btn-primary');
      expect((button as RegExpMatchArray)[1].trim()).toBe('Sign In');
      // C5: the opaque request id and the restart URL; no _csrf
      expect(Object.keys(form.hidden).sort()).toEqual(['auth_request', 'authorize_url']);
      expect(form.hidden.authorize_url.startsWith(`${new URL(env.issuer).pathname}/oauth2/authorize?`)).toBe(true);
    } finally {
      await browser.dispose();
    }
  });

  test('pages send the security headers', async ({ playwright }) => {
    const browser = await Browser.open(playwright);
    try {
      const { page, redirectUri } = await openForm(browser);
      // C25
      const csp = page.headers['content-security-policy'] ?? '';
      expect(csp).toContain("frame-ancestors 'none'");
      expect(csp).toContain("default-src 'none'");
      // review 2026-11-01, finding 5: base-uri, and a form-action that allows the redirect
      // origin, because Chromium applies form-action to the redirects after the post
      expect(csp).toContain("base-uri 'none'");
      const formAction = csp
        .split(';')
        .map((directive) => directive.trim().split(/\s+/))
        .find((parts) => parts[0] === 'form-action');
      expect(formAction, csp).toBeDefined();
      expect(formAction).toEqual(expect.arrayContaining(["'self'", new URL(redirectUri).origin]));
      expect(page.headers['x-content-type-options']).toBe('nosniff');
      expect(page.headers['referrer-policy']).toBe('no-referrer');
      expect(page.headers['cache-control'] ?? '').toContain('no-store');
    } finally {
      await browser.dispose();
    }
  });

  test('a real browser signs in under the CSP', async ({ playwright, request }) => {
    // C25, review 2026-11-01, finding 5: a Chromium browser context, not APIRequestContext
    const { document } = await getDiscovery(request);
    const params = defaultParams(newVerifier());
    const run = await inChromium(playwright, (page) =>
      realBrowserSignIn(page, authorizeUrl(document, params), params.redirectUri, { username: env.username, password: env.password }),
    );
    expect(run.result, `no redirect to the client; CSP reports: ${run.cspReports.join(' | ')}`).not.toBeNull();
    expect((run.result as URL).searchParams.get('code')).toBeTruthy();
    expect((run.result as URL).searchParams.get('state')).toBe(params.state);
    expect(run.cspReports).toEqual([]);
  });

  test('login_hint is pre-filled and escaped', async ({ playwright }) => {
    const browser = await Browser.open(playwright);
    try {
      // R8, review 2026-11-01, finding 19: the hint reaches the page only as the escaped value
      const hint = `"><script>acc${randomToken(4)}</script>`;
      const { page, form } = await openForm(browser, [['login_hint', hint]]);
      expect(attr(form.markup.username, 'value')).toBe(hint);
      expect(page.text).not.toContain(hint);
      expect(page.text).not.toContain('<script>acc');
    } finally {
      await browser.dispose();
    }
  });

  test('a sign-in page without a request is an error page', async ({ playwright }) => {
    const browser = await Browser.open(playwright);
    try {
      // C27
      const page = await browser.get(`${env.issuer}/login`);
      expect(page.status).toBe(400);
      expect(page.title).toBe('Sign-in error');
      expect(formWith(page, 'password')).toBeNull();
      // review 2026-11-01, finding 5: an error page has no form
      expect(page.headers['content-security-policy'] ?? '').toContain("form-action 'none'");
    } finally {
      await browser.dispose();
    }
  });
});

test.describe('signing in', () => {
  test('a user signs in with email or username', async ({ playwright }) => {
    // R10
    const browser = await Browser.open(playwright);
    try {
      await signIn(browser);
    } finally {
      await browser.dispose();
    }
    const loginName = need(optional('OIDC_LOGIN_NAME'), WAITS.loginName);
    const second = await Browser.open(playwright);
    try {
      await signIn(second, {}, { username: loginName, password: env.password });
    } finally {
      await second.dispose();
    }
  });

  test('sign-in issues a new session cookie', async ({ playwright }) => {
    const browser = await Browser.open(playwright);
    try {
      const { form, redirectUri } = await openForm(browser);
      const before = await browser.sessionCookie();
      expect(before, 'the authorization endpoint sets the anonymous cookie').not.toBeNull();
      const posted = await post(browser, form, env.username, env.password);
      expect(posted.location).not.toBeNull();
      const after = await browser.sessionCookie();
      // R20: a new id on sign-in (no fixation), HttpOnly
      expect(after).not.toBeNull();
      const cookie = after as NonNullable<typeof after>;
      expect(cookie.name).toBe(before?.name);
      expect(cookie.value).not.toBe(before?.value);
      expect(cookie.value).toMatch(/^[0-9a-f-]{36}\./);
      expect(cookie.httpOnly).toBe(true);
      // C30, Q18 (review 2026-11-01, findings 10 and 13): __Host- on https, Path=/, Lax,
      // Secure exactly when the issuer is https, a Max-Age
      const https = new URL(env.issuer).protocol === 'https:';
      expect(cookie.name.startsWith('__Host-')).toBe(https);
      expect(cookie.secure).toBe(https);
      expect(cookie.path).toBe('/');
      expect(cookie.sameSite).toBe('Lax');
      expect(cookie.expires).toBeGreaterThan(Date.now() / 1000);
      // the sign-in continues to the code; the cookie is named for the token's tenant
      const result = await afterPost(browser, posted, redirectUri);
      expect(result.callback?.searchParams.get('code')).toBeTruthy();
      expect(isRedirectTo((result.callback as URL).toString(), redirectUri)).toBe(true);
    } finally {
      await browser.dispose();
    }
  });

  test('the session cookie is named for the tenant', async ({ playwright }) => {
    const browser = await Browser.open(playwright);
    try {
      const { accessToken } = await signIn(browser);
      const tenantId = String(decodeJwt(accessToken).claims.tenant_id);
      const cookie = await browser.sessionCookie();
      // Q18: one cookie per tenant, told apart by the name
      expect(cookie?.name.endsWith(`-${tenantId}`)).toBe(true);
    } finally {
      await browser.dispose();
    }
  });

  test('every failure looks the same', async ({ playwright, request }) => {
    // A success resets the account's failure count (spec Passwords, Lockout): the four failures
    // below stay under the seeded threshold of 5, even when the case is retried.
    const reset = await Browser.open(playwright);
    try {
      await signIn(reset);
    } finally {
      await reset.dispose();
    }
    const browser = await Browser.open(playwright);
    const created: string[] = [];
    try {
      const { form } = await openForm(browser);
      // R11, C7: same status and body, wrong password or unknown login
      const wrong = await post(browser, form, env.username, `${env.password}-wrong`);
      expectFailure(wrong, 'wrong password');
      const unknown = await post(browser, form, `acc-none-${randomToken(6).toLowerCase()}@example.com`, env.password);
      expectFailure(unknown, 'unknown login');
      expect(unknown.text).toBe(wrong.text);

      if (admin !== null && ALLOW_MUTATION && slicesBuilt(...API_SLICES.users)) {
        // a user with no credential, and a deactivated user with a credential
        const unclaimed = await createUser(request, admin);
        created.push(unclaimed.id);
        expect((await post(browser, form, unclaimed.email, env.password)).text).toBe(wrong.text);
        const inactive = await createUser(request, admin);
        created.push(inactive.id);
        const password = await claimUser(playwright, request, admin, inactive.id);
        await setUserStatus(request, admin, inactive.id, 'INACTIVE');
        expect((await post(browser, form, inactive.email, password)).text).toBe(wrong.text);
      }

      // equal timing, loosely (review 2026-11-01, finding 8): every failure waits at least
      // identity.sign-in.min-failure-ms, and an unknown login is not answered faster than a
      // wrong password (the exact rule is kn-identity's integration test of spec §6)
      const time = async (username: string): Promise<number> => {
        const start = performance.now();
        await post(browser, form, username, `${env.password}-wrong`);
        return performance.now() - start;
      };
      const median = (values: number[]): number => values.sort((a, b) => a - b)[Math.floor(values.length / 2)];
      const known: number[] = [];
      const none: number[] = [];
      for (let i = 0; i < 3; i++) {
        known.push(await time(env.username));
        none.push(await time(`acc-none-${randomToken(6).toLowerCase()}@example.com`));
      }
      expect(Math.min(...known, ...none), `failures took ${[...known, ...none].join(',')} ms`).toBeGreaterThanOrEqual(MIN_FAILURE_MS);
      expect(Math.abs(median(none) - median(known)), `unknown ${none.join(',')} ms vs known ${known.join(',')} ms`).toBeLessThan(150);
    } finally {
      await browser.dispose();
      if (admin !== null) {
        for (const id of created) {
          await setUserStatus(request, admin, id, 'INACTIVE');
        }
      }
    }
  });

  test('the account locks after the threshold', async ({ playwright, request }) => {
    const api = adminForMutation();
    gateOnSlices(...API_SLICES.settings);
    await skipUnlessSettingDefined(request, api, 'identity.password.lockout-threshold');
    // R12, C8: the tenant value of the lockout setting
    expect(stored(await putSetting(request, api, 'identity.password.lockout-threshold', 'tenant', 3))).toBe(true);
    const user = await createUser(request, api);
    try {
      const password = await claimUser(playwright, request, api, user.id);
      const browser = await Browser.open(playwright);
      try {
        const { form } = await openForm(browser);
        for (let i = 0; i < 3; i++) {
          expectFailure(await post(browser, form, user.email, `${password}-wrong-${i}`), `attempt ${i + 1}`);
        }
        // locked: the right password fails like a wrong one
        const locked = await post(browser, form, user.email, password);
        expectFailure(locked, 'locked account, right password');
      } finally {
        await browser.dispose();
      }
    } finally {
      await deleteSetting(request, api, 'identity.password.lockout-threshold', 'tenant');
      await setUserStatus(request, api, user.id, 'INACTIVE');
    }
  });
});

test.describe('the pending request', () => {
  test('an expired form restarts the authorization request', async ({ playwright }) => {
    const browser = await Browser.open(playwright);
    try {
      const { form, redirectUri } = await openForm(browser);
      // R9: an unknown auth_request is handled like an expired one
      const posted = await browser.postForm(form.action, {
        ...form.hidden,
        auth_request: randomToken(32),
        username: env.username,
        password: env.password,
      });
      expect(posted.location, posted.text.slice(0, 200)).not.toBeNull();
      expect(new URL(posted.location as string).pathname).toBe(`${new URL(env.issuer).pathname}/oauth2/authorize`);
      const restarted = await runAuthorize(browser, posted.location as string, redirectUri, null);
      expect(restarted.callback, 'nobody was signed in').toBeNull();
      expect(restarted.last.text).toContain(EXPIRED_TEXT);
      expect(formWith(restarted.last, 'password')).not.toBeNull();
    } finally {
      await browser.dispose();
    }
  });

  test('a restart URL outside the authorization endpoint is not followed', async ({ playwright }) => {
    const browser = await Browser.open(playwright);
    try {
      const { form } = await openForm(browser);
      // spec "Sign-in form": today's open-redirect guard
      const path = new URL(env.issuer).pathname;
      // review 2026-11-01, finding 19: the guard is exact
      for (const target of [
        'https://example.com/',
        '//example.com/oauth2/authorize?x=1',
        '/\\example.com/oauth2/authorize?x=1',
        `${path}/oauth2/authorize?a=1\r\nX: y`,
        `${path}/../oauth2/authorize?x=1`,
        `${path}/./oauth2/authorize?x=1`,
        `${path}/oauth2/authorize%2F..%2F?x=1`,
        `${path}%2Foauth2/authorize?x=1`,
      ]) {
        const posted = await browser.postForm(form.action, {
          ...form.hidden,
          auth_request: randomToken(32),
          authorize_url: target,
          username: env.username,
          password: env.password,
        });
        expect(posted.location, target).toBeNull();
        expect(posted.status, target).toBe(400);
        expect(posted.title, target).toBe('Sign-in error');
      }
    } finally {
      await browser.dispose();
    }
  });

  test('a form post from another browser is refused', async ({ playwright }) => {
    const victim = await Browser.open(playwright);
    const other = await Browser.open(playwright);
    try {
      const { form, redirectUri } = await openForm(victim);
      // C5: the pending request is bound to the browser that started it
      const forged = await other.postForm(form.action, { ...form.hidden, username: env.username, password: env.password });
      expect(forged.status).toBe(400);
      expect(forged.location).toBeNull();
      // the request is kept: the right browser still signs in with it
      const posted = await post(victim, form, env.username, env.password);
      expect(posted.location).not.toBeNull();
      const result = await afterPost(victim, posted, redirectUri);
      expect(result.callback?.searchParams.get('code')).toBeTruthy();
    } finally {
      await victim.dispose();
      await other.dispose();
    }
  });

  test('a second tab signs in after the first', async ({ playwright }) => {
    const browser = await Browser.open(playwright);
    try {
      // review 2026-11-01, finding 14: two forms of one browser; the first sign-in replaces the
      // anonymous cookie, and the second post then restarts into the new session's code
      const first = await openForm(browser);
      const second = await openForm(browser);
      expect(second.form.hidden.auth_request).not.toBe(first.form.hidden.auth_request);
      const posted = await post(browser, first.form, env.username, env.password);
      expect(posted.location).not.toBeNull();
      const signedIn = await afterPost(browser, posted, first.redirectUri);
      expect(signedIn.callback?.searchParams.get('code')).toBeTruthy();
      const again = await post(browser, second.form, env.username, env.password);
      expect(again.status, again.text.slice(0, 200)).toBe(303);
      expect(new URL(again.location as string).pathname).toBe(`${new URL(env.issuer).pathname}/oauth2/authorize`);
      const result = await runAuthorize(browser, again.location as string, second.redirectUri, null);
      expect(result.sawForm, 'the session answers without the form').toBe(false);
      expect(result.callback?.searchParams.get('code')).toBeTruthy();
    } finally {
      await browser.dispose();
    }
  });

  test('a replayed form post signs nobody in', async ({ playwright }) => {
    const first = await Browser.open(playwright);
    const replay = await Browser.open(playwright);
    try {
      const { form, redirectUri } = await openForm(first);
      const fields = { ...form.hidden, username: env.username, password: env.password };
      expect((await first.postForm(form.action, fields)).location).not.toBeNull();
      // C5: the pending request was taken once; the same post from a browser with no session
      // goes down the expired path and ends at the form
      const again = await replay.postForm(form.action, fields);
      if (again.location !== null) {
        expect(isRedirectTo(again.location, redirectUri)).toBe(false);
        const result = await runAuthorize(replay, again.location, redirectUri, null);
        expect(result.callback).toBeNull();
        expect(formWith(result.last, 'password')).not.toBeNull();
      } else {
        expect(again.status).toBeGreaterThanOrEqual(400);
      }
    } finally {
      await first.dispose();
      await replay.dispose();
    }
  });
});

/**
 * P2.13 — the product name on kn-identity's pages is the platform setting `platform.product-name`
 * (spec: kn-dev/specs/p2/13-edge-identity-knobs.md, R7). Writes a platform value, so it needs
 * PLATFORM_BASE_URL, PLATFORM_TOKEN and ALLOW_MUTATION=1, and puts back what was there.
 */
test.describe('P2.13 product name', forSlice('p2/13'), () => {
  test('the sign-in page title ends with platform.product-name', async ({ playwright, request }) => {
    const api = platformForMutation(...API_SLICES.settings);
    const before = await getSetting(request, api, 'platform.product-name');
    const name = `Acc <P2.13> ${randomToken(4)}`;
    try {
      expect(stored(await putSetting(request, api, 'platform.product-name', 'platform', name))).toBe(true);
      const browser = await Browser.open(playwright);
      try {
        // The title is HTML-escaped; the Page parser returns the raw text between the tags.
        const escaped = `Sign In — ${name.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;')}`;
        let title: string | null = null;
        for (let attempt = 0; attempt < 20 && title !== escaped; attempt += 1) {
          title = (await openForm(browser)).page.title;
          if (title !== escaped) {
            await new Promise((resolve) => setTimeout(resolve, 100));
          }
        }
        expect(title).toBe(escaped);
      } finally {
        await browser.dispose();
      }
    } finally {
      if (before === 'Kelta Platform') {
        await deleteSetting(request, api, 'platform.product-name', 'platform');
      } else {
        await putSetting(request, api, 'platform.product-name', 'platform', before);
      }
    }
  });
});
