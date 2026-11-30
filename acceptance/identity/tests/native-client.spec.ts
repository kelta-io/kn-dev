/**
 * P8.03 — the native public client (spec: kn-dev/specs/p8/03-native-auth.md, R3, R6, R11, R29).
 *
 * Kelta Next suite: the app scheme redirect, the DPoP-bound code redemption, and native grants
 * that outlive the browser session. Every case is tagged for p8/03 and skipped until the stack
 * has built it (`forSlice`); a phase gate before Phase 8 leaves it out by rule.
 * Environment: ../support/native.ts.
 */
import { expect, test } from '@playwright/test';
import {
  Browser,
  adminForMutation,
  authorizeUrl,
  changePassword,
  codeFlow,
  defaultParams,
  endSession,
  env,
  expectInvalidGrant,
  getDiscovery,
  newPassword,
  newUser,
  newVerifier,
  oauthError,
  signInWith,
  silentCode,
  spa,
  need,
  WAITS_09B,
  type CodeFlow,
  type Credentials,
} from '../support/sessions';
import { forSlice } from '../support/slices';
import {
  DpopKey,
  NATIVE_ANDROID_SCHEME,
  NATIVE_APP_SCHEME,
  NATIVE_CLIENT_ID,
  WAITS_P8,
  issuerSlug,
  nativeRedeem,
  nativeRedirect,
  nativeRefresh,
  nextRefresh,
} from '../support/native';

type Playwright = Parameters<typeof Browser.open>[0];

/** A native sign-in up to the code, bound to `key`. */
async function nativeCode(browser: Browser, scheme: string, key: DpopKey, credentials?: Credentials): Promise<CodeFlow> {
  return codeFlow(browser, { clientId: NATIVE_CLIENT_ID, redirectUri: nativeRedirect(scheme), extra: [['dpop_jkt', key.jkt]] }, credentials);
}

/** A native sign-in and its redemption. */
async function nativeSignIn(
  playwright: Playwright,
  scheme: string,
  key: DpopKey,
  credentials?: Credentials,
): Promise<{ browser: Browser; refreshToken: string; accessToken: string }> {
  const browser = await Browser.open(playwright);
  const flow = await nativeCode(browser, scheme, key, credentials);
  const answer = await nativeRedeem(browser.request, flow.code, flow.verifier, flow.params.redirectUri, key);
  return { browser, refreshToken: nextRefresh(answer), accessToken: String(answer.json.access_token) };
}

/** The authorization endpoint's answer for `redirectUri`, without following it. */
async function authorizeWith(browser: Browser, redirectUri: string, key: DpopKey) {
  const { document } = await getDiscovery(browser.request, browser.issuer);
  const params = defaultParams(newVerifier(), { clientId: NATIVE_CLIENT_ID, redirectUri, extra: [['dpop_jkt', key.jkt]] });
  return browser.get(authorizeUrl(document, params));
}

function scheme(): string {
  return need(NATIVE_APP_SCHEME, WAITS_P8.scheme);
}

test.describe('P8.03 native client', forSlice('p8/03'), () => {
  test('the app scheme of a listed bundle id is accepted', async ({ playwright }) => {
    const key = new DpopKey();
    const browser = await Browser.open(playwright);
    try {
      const flow = await nativeCode(browser, scheme(), key);
      expect(flow.callback.protocol).toBe(`${scheme()}:`);
      expect(flow.callback.searchParams.get('iss')).toBe(env.issuer);
    } finally {
      await browser.dispose();
    }
  });

  test('an unlisted scheme shows the 400 page and never redirects', async ({ playwright }) => {
    const browser = await Browser.open(playwright);
    try {
      const page = await authorizeWith(browser, nativeRedirect('com.unlisted.example'), new DpopKey());
      expect(page.status, page.text.slice(0, 200)).toBe(400);
      expect(page.location).toBeNull();
    } finally {
      await browser.dispose();
    }
  });

  test('https, loopback, two slashes, a query or a fragment on the scheme are refused', async ({ playwright }) => {
    const slug = issuerSlug();
    const browser = await Browser.open(playwright);
    try {
      for (const redirectUri of [
        `https://app.example.test/${slug}/auth/callback`,
        `http://127.0.0.1:8765/${slug}/auth/callback`,
        `${scheme()}://${slug}/auth/callback`,
        `${nativeRedirect(scheme())}?x=1`,
        `${nativeRedirect(scheme())}#x`,
      ]) {
        const page = await authorizeWith(browser, redirectUri, new DpopKey());
        expect(page.status, redirectUri).toBe(400);
        expect(page.location, redirectUri).toBeNull();
      }
    } finally {
      await browser.dispose();
    }
  });

  test("another tenant's slug in the path is refused", async ({ playwright }) => {
    const browser = await Browser.open(playwright);
    try {
      const page = await authorizeWith(browser, nativeRedirect(scheme(), `${issuerSlug()}-other`), new DpopKey());
      expect(page.status).toBe(400);
      expect(page.location).toBeNull();
    } finally {
      await browser.dispose();
    }
  });

  test('a code redeemed without a proof is invalid_dpop_proof and stays unspent', async ({ playwright }) => {
    const key = new DpopKey();
    const browser = await Browser.open(playwright);
    try {
      const flow = await nativeCode(browser, scheme(), key);
      const bare = await nativeRedeem(browser.request, flow.code, flow.verifier, flow.params.redirectUri, null);
      expect(bare.status).toBe(400);
      expect(oauthError(bare)).toBe('invalid_dpop_proof');
      const proved = await nativeRedeem(browser.request, flow.code, flow.verifier, flow.params.redirectUri, key);
      expect(proved.status, proved.text.slice(0, 300)).toBe(200);
      expect(proved.json.token_type).toBe('Bearer');
    } finally {
      await browser.dispose();
    }
  });

  test("a code redeemed with another key's proof is invalid_grant", async ({ playwright }) => {
    const browser = await Browser.open(playwright);
    try {
      const flow = await nativeCode(browser, scheme(), new DpopKey());
      const other = await nativeRedeem(browser.request, flow.code, flow.verifier, flow.params.redirectUri, new DpopKey());
      expectInvalidGrant(other);
    } finally {
      await browser.dispose();
    }
  });

  test('end-session in the browser leaves the native grant live', async ({ playwright }) => {
    const key = new DpopKey();
    const { browser, refreshToken } = await nativeSignIn(playwright, scheme(), key);
    try {
      const page = await endSession(browser, [['client_id', NATIVE_CLIENT_ID]]);
      expect(page.status).toBeLessThan(500);
      nextRefresh(await nativeRefresh(browser.request, refreshToken, key));
    } finally {
      await browser.dispose();
    }
  });

  test('a reuse on the native family leaves the browser session', async ({ playwright, request }) => {
    const client = need(spa, WAITS_09B.spa);
    const key = new DpopKey();
    const { browser, refreshToken } = await nativeSignIn(playwright, scheme(), key);
    try {
      // The same browser holds a web session too (R11: the native grant has none of its own).
      expect(await silentCode(browser, client)).toBe(true);
      nextRefresh(await nativeRefresh(request, refreshToken, key));
      // A spent token without the family's key is reuse (R9): the native family ends.
      expectInvalidGrant(await nativeRefresh(request, refreshToken, new DpopKey()));
      expect(await silentCode(browser, client), 'the browser session stays').toBe(true);
    } finally {
      await browser.dispose();
    }
  });

  test('a password change revokes the native family', async ({ playwright, request }) => {
    // The change keeps the caller's own grant (`UserExcept`, p1/09b C15), so it is made from a
    // web sign-in: the native family is another grant of the user and ends with it.
    const client = need(spa, WAITS_09B.spa);
    const user = await newUser(playwright, request, adminForMutation());
    const credentials: Credentials = { username: user.email, password: user.password };
    const key = new DpopKey();
    const { browser, refreshToken } = await nativeSignIn(playwright, scheme(), key, credentials);
    const web = await Browser.open(playwright);
    try {
      const signed = await signInWith(web, client, credentials);
      const changed = await changePassword(request, signed.accessToken, { currentPassword: user.password, newPassword: newPassword() });
      expect(changed.status, JSON.stringify(changed.body).slice(0, 300)).toBe(201);
      expectInvalidGrant(await nativeRefresh(request, refreshToken, key));
    } finally {
      await web.dispose();
      await browser.dispose();
    }
  });

  test('a listed Android package signs in', async ({ playwright }) => {
    const android = need(NATIVE_ANDROID_SCHEME, WAITS_P8.android);
    const key = new DpopKey();
    const { browser, refreshToken } = await nativeSignIn(playwright, android, key);
    try {
      nextRefresh(await nativeRefresh(browser.request, refreshToken, key));
    } finally {
      await browser.dispose();
    }
  });
});
