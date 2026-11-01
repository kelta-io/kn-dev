/**
 * P1.09a — the password sign-in form (spec: kn-dev/specs/p1/09a-identity-core.md, "Sign-in
 * form", "Sessions", "Passwords", R8–R12, R20, C5, C7, C8, C25, C27).
 *
 * Kelta Next suite: runs on Kelta Next only, once slices 09a and 10 land. Status: not yet run.
 * Environment: support.ts, plus OIDC_LOGIN_NAME (optional): the username of the OIDC_USERNAME
 * user, for the username case.
 */
import { expect, test } from '@playwright/test';
import {
  ALLOW_MUTATION,
  Browser,
  WAITS,
  admin,
  attr,
  authorizeUrl,
  claimUser,
  createUser,
  defaultParams,
  deleteSetting,
  env,
  formWith,
  getDiscovery,
  isRedirectTo,
  need,
  newVerifier,
  optional,
  putSetting,
  randomToken,
  runAuthorize,
  runsWhen,
  setUserStatus,
  signIn,
  slicesBuilt,
  type Form,
  type Page,
} from '../../support';

test.beforeEach(() => {
  test.skip(!slicesBuilt('09a', '10'), runsWhen('09a', '10'));
});

const FAILURE_TEXT = 'Invalid email or password. Please try again.';
const EXPIRED_TEXT = 'Your sign-in page expired. Please sign in again.';

/** Starts an authorization request in `browser` and returns the sign-in page and its form. */
async function openForm(browser: Browser): Promise<{ page: Page; form: Form; redirectUri: string }> {
  const { document } = await getDiscovery(browser.request);
  const params = defaultParams(newVerifier());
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
      const { page } = await openForm(browser);
      // C25
      const csp = page.headers['content-security-policy'] ?? '';
      expect(csp).toContain("frame-ancestors 'none'");
      expect(csp).toContain("default-src 'none'");
      expect(csp).toContain("form-action 'self'");
      expect(page.headers['x-content-type-options']).toBe('nosniff');
      expect(page.headers['referrer-policy']).toBe('no-referrer');
      expect(page.headers['cache-control'] ?? '').toContain('no-store');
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
    const loginName = need(optional('OIDC_LOGIN_NAME'), 'needs OIDC_LOGIN_NAME: the username of the OIDC_USERNAME user');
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
      const before = (await browser.cookies()).find((c) => c.name === 'kelta_auth_session');
      expect(before, 'the authorization endpoint sets the anonymous cookie').toBeDefined();
      const posted = await post(browser, form, env.username, env.password);
      expect(posted.location).not.toBeNull();
      const after = (await browser.cookies()).find((c) => c.name === 'kelta_auth_session');
      // R20: a new id on sign-in (no fixation), HttpOnly, path = the issuer's path
      expect(after).toBeDefined();
      const cookie = after as NonNullable<typeof after>;
      expect(cookie.value).not.toBe(before?.value);
      expect(cookie.value).toMatch(/^[0-9a-f-]{36}\./);
      expect(cookie.httpOnly).toBe(true);
      expect(cookie.path).toBe(new URL(env.issuer).pathname);
      if (new URL(env.issuer).protocol === 'https:') {
        expect(cookie.secure).toBe(true);
        expect(cookie.sameSite).toBe('None');
      } else {
        expect(cookie.sameSite).toBe('Lax');
      }
      // the sign-in continues to the code
      const result = await runAuthorize(browser, posted.location as string, redirectUri, null);
      expect(result.callback?.searchParams.get('code')).toBeTruthy();
      expect(isRedirectTo((result.callback as URL).toString(), redirectUri)).toBe(true);
    } finally {
      await browser.dispose();
    }
  });

  test('every failure looks the same', async ({ playwright, request }) => {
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

      if (admin !== null && ALLOW_MUTATION) {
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

      // equal work, loosely: an unknown login is not answered much faster than a wrong
      // password (the exact rule is the kn-identity unit test of spec §6)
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
      expect(median(none), `unknown ${none.join(',')} ms vs known ${known.join(',')} ms`).toBeGreaterThan(median(known) * 0.5);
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
    const api = need(admin, WAITS.admin);
    test.skip(!ALLOW_MUTATION, WAITS.mutation);
    // R12, C8: the tenant value of the lockout setting
    expect((await putSetting(request, api, 'identity.password.lockout-threshold', 'tenant', 3)).status).toBe(200);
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
      for (const target of ['https://example.com/', '//example.com/oauth2/authorize?x=1', `${new URL(env.issuer).pathname}/oauth2/authorize?a=1\r\nX: y`]) {
        const posted = await browser.postForm(form.action, {
          ...form.hidden,
          auth_request: randomToken(32),
          authorize_url: target,
          username: env.username,
          password: env.password,
        });
        expect(posted.location, target).toBeNull();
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
      const result = await runAuthorize(victim, posted.location as string, redirectUri, null);
      expect(result.callback?.searchParams.get('code')).toBeTruthy();
    } finally {
      await victim.dispose();
      await other.dispose();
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
