/**
 * P1.09b — the refresh cookie (spec: kn-dev/specs/p1/09b-identity-sessions.md, §1 "Refresh
 * cookie", C19; added by the spec 11 review, 2026-11-01, spec 11 X16 and Q11).
 *
 * Kelta Next suite: runs on Kelta Next only, once 09b lands. The platform SPA is a client with
 * `refreshTokenCookie`: its refresh token lives in an `HttpOnly` cookie on the tenant issuer's
 * `/oauth2/` path, never in a token answer's body. Today's Kelta has no such client, so none of
 * this is `@contract`.  *
 * These cases drive the token, revocation and end-session endpoints from P1.09a's `Browser` (a
 * request context with its own cookie jar) and send `Origin` themselves, as a browser's `fetch`
 * does. The jar ignores `SameSite`; what keeps a cross-site page from the cookie in a browser is
 * `SameSite=Strict`, checked here as an attribute.
 * Environment: ../support/sessions.ts (OIDC_SPA_CLIENT_ID, OIDC_SPA_REDIRECT_URI, and OIDC_SPA_ORIGIN
 * when the callback's origin is not the one listed in identity.cors.allowed-origins).
 */
import { expect, test } from '@playwright/test';
import {
  Browser,
  UNLISTED_ORIGIN,
  WAITS_09B,
  clearsRefreshCookie,
  codeFlow,
  cookieClient,
  cookieOrigin,
  cookieRedeem,
  cookieRefresh,
  cookieRevoke,
  cookieSignIn,
  endSession,
  env,
  expectInvalidGrant,
  gateOnIdentitySlices,
  getDiscovery,
  need,
  oauthError,
  reach,
  refreshCookie,
  refreshCookieName,
  refreshCookiePath,
  userinfo,
  type Fetched,
  type OidcClient,
} from '../support/sessions';

// 09b on top of 09a; 10 is not in the gate (the test edge stood in for it until it landed; 09a
// review 2026-11-01, finding 11)
gateOnIdentitySlices('09b');

function client(): OidcClient {
  return need(cookieClient, WAITS_09B.cookie);
}

/** A cookie-client token answer: 200, no refresh_token in the body, refresh_expires_in instead. */
function expectCookieAnswer(answer: Fetched): void {
  expect(answer.status, answer.text.slice(0, 300)).toBe(200);
  expect(answer.json.refresh_token, 'no refresh_token in the body').toBeUndefined();
  expect(typeof answer.json.access_token).toBe('string');
  expect(typeof answer.json.refresh_expires_in, 'refresh_expires_in').toBe('number');
  expect(Number(answer.json.refresh_expires_in)).toBeGreaterThan(0);
}

function expectInvalidRequest(answer: Fetched): void {
  expect(answer.status, answer.text.slice(0, 300)).toBe(400);
  expect(oauthError(answer), answer.text.slice(0, 300)).toBe('invalid_request');
}

/** The browser's refresh cookie value; fails the test when it has none. */
async function cookieValue(browser: Browser): Promise<string> {
  const cookie = await refreshCookie(browser);
  expect(cookie, `${refreshCookieName(browser.issuer)} in the browser`).not.toBeNull();
  return cookie?.value ?? '';
}

/** Signs in with the cookie client from its listed origin; fails the test on any error. */
async function signedIn(browser: Browser): Promise<{ answer: Fetched; value: string }> {
  const { answer } = await cookieSignIn(browser, client(), cookieOrigin(client()));
  expectCookieAnswer(answer);
  return { answer, value: await cookieValue(browser) };
}

test('code redemption sets the cookie and leaves the token out of the body', async ({ playwright }) => {
  const browser = await Browser.open(playwright);
  try {
    const { answer } = await signedIn(browser);
    expect(answer.headers['cache-control'] ?? '').toContain('no-store');
    const cookie = await refreshCookie(browser);
    expect(cookie?.httpOnly, 'HttpOnly').toBe(true);
    expect(cookie?.sameSite, 'SameSite').toBe('Strict');
    expect(cookie?.path, 'Path').toBe(refreshCookiePath(browser.issuer));
    expect(cookie?.secure, 'Secure exactly on https').toBe(new URL(browser.issuer).protocol === 'https:');
    // Max-Age: the cookie lives until the token's refresh expiry, not for the browser session
    const expiresIn = Number(answer.json.refresh_expires_in);
    expect(cookie?.expires ?? -1).toBeGreaterThan(Date.now() / 1000 + expiresIn - 120);
    expect(cookie?.expires ?? Infinity).toBeLessThan(Date.now() / 1000 + expiresIn + 120);
  } finally {
    await browser.dispose();
  }
});

test('a refresh reads the cookie and rotates it', async ({ playwright, request }) => {
  const browser = await Browser.open(playwright);
  const replay = await Browser.open(playwright);
  try {
    const { value: first } = await signedIn(browser);
    const refreshed = await cookieRefresh(browser, client(), cookieOrigin(client()));
    expectCookieAnswer(refreshed);
    const second = await cookieValue(browser);
    expect(second, 'a new refresh token').not.toBe(first);
    expect((await userinfo(request, String(refreshed.json.access_token))).status).toBe(200);
    // The new cookie refreshes again
    expectCookieAnswer(await cookieRefresh(browser, client(), cookieOrigin(client())));
    // The spent one, sent by hand from another jar, is reuse: invalid_grant
    expectInvalidGrant(await cookieRefresh(replay, client(), cookieOrigin(client()), {}, first));
  } finally {
    await browser.dispose();
    await replay.dispose();
  }
});

test('a refresh token in the body is refused', async ({ playwright }) => {
  const browser = await Browser.open(playwright);
  try {
    const { value } = await signedIn(browser);
    // Refused before anything is read: the cookie still refreshes afterwards
    expectInvalidRequest(await cookieRefresh(browser, client(), cookieOrigin(client()), { refresh_token: value }));
    expect(await cookieValue(browser)).toBe(value);
    expectCookieAnswer(await cookieRefresh(browser, client(), cookieOrigin(client())));
  } finally {
    await browser.dispose();
  }
});

test('a request from an unlisted origin is refused and spends nothing', async ({ playwright }) => {
  const browser = await Browser.open(playwright);
  try {
    // Code redemption: no Origin, then an unlisted one; the code stays unredeemed
    const flow = await codeFlow(browser, { clientId: client().clientId, redirectUri: client().redirectUri });
    expectInvalidRequest(await cookieRedeem(browser, flow, null));
    expectInvalidRequest(await cookieRedeem(browser, flow, UNLISTED_ORIGIN));
    expect(await refreshCookie(browser), 'no cookie from a refused redemption').toBeNull();
    expectCookieAnswer(await cookieRedeem(browser, flow, cookieOrigin(client())));
    const value = await cookieValue(browser);

    // Refresh: the same; the cookie is not spent
    expectInvalidRequest(await cookieRefresh(browser, client(), null));
    expectInvalidRequest(await cookieRefresh(browser, client(), UNLISTED_ORIGIN));
    expect(await cookieValue(browser)).toBe(value);
    expectCookieAnswer(await cookieRefresh(browser, client(), cookieOrigin(client())));

    // Revocation: refused, the grant lives on
    expectInvalidRequest(await cookieRevoke(browser, client(), UNLISTED_ORIGIN));
    expectCookieAnswer(await cookieRefresh(browser, client(), cookieOrigin(client())));
  } finally {
    await browser.dispose();
  }
});

test('only a listed origin gets CORS with credentials', async ({ playwright }) => {
  const browser = await Browser.open(playwright);
  try {
    await signedIn(browser);
    const origin = cookieOrigin(client());
    const listed = await cookieRefresh(browser, client(), origin);
    expectCookieAnswer(listed);
    expect(listed.headers['access-control-allow-origin']).toBe(origin);
    expect(listed.headers['access-control-allow-credentials']).toBe('true');
    expect(listed.headers.vary ?? '').toMatch(/origin/i);

    // The preflight answers the same way
    const { document } = await getDiscovery(browser.request, browser.issuer);
    const preflight = await browser.request.fetch(reach(document.token_endpoint, browser.issuer), {
      method: 'OPTIONS',
      headers: { Origin: origin, 'Access-Control-Request-Method': 'POST', 'Access-Control-Request-Headers': 'content-type' },
      failOnStatusCode: false,
      maxRedirects: 0,
    });
    expect(preflight.status()).toBeLessThan(300);
    expect(preflight.headers()['access-control-allow-origin']).toBe(origin);
    expect(preflight.headers()['access-control-allow-credentials']).toBe('true');

    // An unlisted origin gets no CORS header at all
    const unlisted = await cookieRefresh(browser, client(), UNLISTED_ORIGIN);
    expect(unlisted.headers['access-control-allow-origin']).toBeUndefined();
    expect(unlisted.headers['access-control-allow-credentials']).toBeUndefined();

    // Discovery answers CORS without credentials (09a R24)
    const discovery = await browser.request.get(reach(`${env.issuer.replace(/\/+$/, '')}/.well-known/openid-configuration`, env.issuer), {
      headers: { Origin: origin },
      failOnStatusCode: false,
    });
    expect(discovery.headers()['access-control-allow-origin']).toBe(origin);
    expect(discovery.headers()['access-control-allow-credentials']).toBeUndefined();
  } finally {
    await browser.dispose();
  }
});

test('reuse clears the cookie', async ({ playwright }) => {
  const browser = await Browser.open(playwright);
  const replay = await Browser.open(playwright);
  try {
    const { value: first } = await signedIn(browser);
    expectCookieAnswer(await cookieRefresh(browser, client(), cookieOrigin(client())));
    // The replayed token revokes the family (C1) and its answer clears the cookie
    const reused = await cookieRefresh(replay, client(), cookieOrigin(client()), {}, first);
    expectInvalidGrant(reused);
    expect(clearsRefreshCookie(reused, replay.issuer), reused.headers['set-cookie'] ?? 'no Set-Cookie').toBe(true);
    // The live cookie's family is revoked too; its invalid_grant clears it from the jar
    const dead = await cookieRefresh(browser, client(), cookieOrigin(client()));
    expectInvalidGrant(dead);
    expect(clearsRefreshCookie(dead, browser.issuer)).toBe(true);
    expect(await refreshCookie(browser)).toBeNull();
  } finally {
    await browser.dispose();
    await replay.dispose();
  }
});

test('revocation reads the cookie and clears it', async ({ playwright, request }) => {
  const browser = await Browser.open(playwright);
  try {
    const { answer } = await signedIn(browser);
    const accessToken = String(answer.json.access_token);
    // A token that is not an access token is refused for this client
    expectInvalidRequest(await cookieRevoke(browser, client(), cookieOrigin(client()), { token: 'not-a-jwt' }));
    // No token: the cookie's grant
    const revoked = await cookieRevoke(browser, client(), cookieOrigin(client()));
    expect(revoked.status, revoked.text.slice(0, 300)).toBe(200);
    expect(clearsRefreshCookie(revoked, browser.issuer), revoked.headers['set-cookie'] ?? 'no Set-Cookie').toBe(true);
    expect(await refreshCookie(browser)).toBeNull();
    expect((await userinfo(request, accessToken)).status).toBe(401);
  } finally {
    await browser.dispose();
  }
});

test('end-session clears the cookie', async ({ playwright }) => {
  const browser = await Browser.open(playwright);
  const replay = await Browser.open(playwright);
  try {
    const { answer, value } = await signedIn(browser);
    // This browser's own session and hint: end-session clears both cookies (finding 12's condition)
    const page = await endSession(
      browser,
      [
        ['id_token_hint', String(answer.json.id_token)],
        ['client_id', client().clientId],
      ],
      'POST',
    );
    expect(page.status, page.text.slice(0, 300)).toBe(200);
    expect(clearsRefreshCookie(page, browser.issuer), page.headers['set-cookie'] ?? 'no Set-Cookie').toBe(true);
    expect(await refreshCookie(browser)).toBeNull();
    // The grant behind it is revoked (C5): the old value is dead wherever it is sent from
    expectInvalidGrant(await cookieRefresh(replay, client(), cookieOrigin(client()), {}, value));
  } finally {
    await browser.dispose();
    await replay.dispose();
  }
});
