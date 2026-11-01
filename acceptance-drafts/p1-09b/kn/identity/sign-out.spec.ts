/**
 * P1.09b — end-session beyond the external contract, and sessions ended by events (spec:
 * kn-dev/specs/p1/09b-identity-sessions.md, R10, R12, C5–C8, C12).
 *
 * Kelta Next suite: runs on Kelta Next only, once 09b lands (P1.09a's test stack until slice 10;
 * the edge checks need slice 10, `edgeChecks()`). Status: not yet run.
 * Environment: ../../support.ts.
 */
import { expect, test } from '@playwright/test';
import {
  ALLOW_MUTATION,
  Browser,
  SETTLE_MS,
  WAITS,
  WAITS_09B,
  admin,
  cli,
  edgeChecks,
  edgeStatus,
  endSession,
  expectInvalidGrant,
  goesTo,
  need,
  newUser,
  postLogoutUri,
  randomToken,
  refresh,
  refreshOk,
  refusedAtEdge,
  runsWhen,
  setUserStatus,
  showsForm,
  signInWith,
  silentCode,
  slicesBuilt,
  spa,
  userinfo,
  type Page,
} from '../../support';

test.beforeEach(() => {
  test.skip(!slicesBuilt('09b'), runsWhen('09b'));
});

/** An end-session refusal: the 400 "Sign-out error" page, never a redirect. */
function expectErrorPage(page: Page): void {
  expect(page.status, page.text.slice(0, 300)).toBe(400);
  expect(page.location).toBeNull();
  expect(page.title).toBe('Sign-out error');
  expect(page.text).toMatch(/id="error"/);
}

test("end-session revokes the session's refresh tokens", async ({ playwright, request }) => {
  const client = need(spa, WAITS_09B.spa);
  const browser = await Browser.open(playwright);
  try {
    const first = await signInWith(browser, client);
    const second = await refreshOk(request, client.clientId, first.refreshToken as string);
    const page = await endSession(browser, [
      ['id_token_hint', second.idToken ?? first.idToken],
      ['post_logout_redirect_uri', postLogoutUri(client)],
    ]);
    expect(page.status).toBe(302);
    // C5: the family ends with the session
    expectInvalidGrant(await refresh(request, client.clientId, second.refreshToken));
  } finally {
    await browser.dispose();
  }
});

test("end-session refuses the session's access tokens at the edge", async ({ playwright, request }) => {
  const client = need(spa, WAITS_09B.spa);
  test.skip(!edgeChecks(), WAITS_09B.edge);
  const browser = await Browser.open(playwright);
  try {
    const tokens = await signInWith(browser, client);
    expect(await edgeStatus(request, tokens.accessToken)).toBe(200);
    await endSession(browser, [['id_token_hint', tokens.idToken]]);
    // C5, C11: userinfo at once, the edge within the bound
    expect((await userinfo(request, tokens.accessToken)).status).toBe(401);
    const took = await refusedAtEdge(request, tokens.accessToken);
    test.info().annotations.push({ type: 'revocation-ms', description: String(took) });
  } finally {
    await browser.dispose();
  }
});

test("end-session keeps the user's other sessions", async ({ playwright, request }) => {
  const client = need(spa, WAITS_09B.spa);
  const laptop = await Browser.open(playwright);
  const phone = await Browser.open(playwright);
  try {
    const here = await signInWith(laptop, client);
    const there = await signInWith(phone, client);
    await endSession(laptop, [['id_token_hint', here.idToken]]);
    // C6: one device signs out; the other keeps its session and its grant
    expect(await showsForm(laptop, client)).toBe(true);
    expect(await silentCode(phone, client)).toBe(true);
    await refreshOk(request, client.clientId, there.refreshToken as string);
  } finally {
    await laptop.dispose();
    await phone.dispose();
  }
});

test('end-session works after the session has ended and twice with one hint', async ({ playwright, request }) => {
  const client = need(spa, WAITS_09B.spa);
  const signedIn = await Browser.open(playwright);
  const other = await Browser.open(playwright);
  try {
    const tokens = await signInWith(signedIn, client);
    // C6: a browser that holds no session still revokes the hint's grants
    const fromElsewhere = await endSession(other, [['id_token_hint', tokens.idToken]]);
    expect(fromElsewhere.status, fromElsewhere.text.slice(0, 300)).toBe(200);
    expectInvalidGrant(await refresh(request, client.clientId, tokens.refreshToken as string));
    expect(await showsForm(signedIn, client), "the hint's session ended too").toBe(true);
    // Q19: the same hint again, its grant already revoked, still answers like a sign-out
    const again = await endSession(signedIn, [
      ['id_token_hint', tokens.idToken],
      ['post_logout_redirect_uri', postLogoutUri(client)],
    ]);
    expect(again.status, again.text.slice(0, 300)).toBe(302);
  } finally {
    await signedIn.dispose();
    await other.dispose();
  }
});

test('end-session without a post-logout URI shows the signed-out page and clears the cookie', async ({ playwright }) => {
  const client = need(spa, WAITS_09B.spa);
  const browser = await Browser.open(playwright);
  try {
    const tokens = await signInWith(browser, client);
    const cookie = await browser.sessionCookie();
    expect(cookie, "the tenant's session cookie (09a Sessions)").not.toBeNull();
    const page = await endSession(browser, [['id_token_hint', tokens.idToken], ['state', randomToken()]]);
    // C7
    expect(page.status, page.text.slice(0, 300)).toBe(200);
    expect(page.title).toBe('Signed out — Kelta Platform');
    expect(page.headers['cache-control'] ?? '').toContain('no-store');
    expect(page.headers['set-cookie'] ?? '').toContain(`${cookie?.name ?? ''}=`);
    expect(await browser.sessionCookie(), 'the session cookie is cleared').toBeNull();
  } finally {
    await browser.dispose();
  }
});

test('end-session errors are pages, never redirects', async ({ playwright, request }) => {
  const client = need(spa, WAITS_09B.spa);
  const browser = await Browser.open(playwright);
  try {
    const tokens = await signInWith(browser, client);
    const target = postLogoutUri(client);
    // R10, Q19: an access token is not a hint
    expectErrorPage(await endSession(browser, [['id_token_hint', tokens.accessToken], ['post_logout_redirect_uri', target]]));
    // A modified signature
    const [head, body, signature] = tokens.idToken.split('.');
    const flipped = `${signature.slice(0, -2)}${signature.endsWith('AA') ? 'BB' : 'AA'}`;
    expectErrorPage(await endSession(browser, [['id_token_hint', `${head}.${body}.${flipped}`], ['post_logout_redirect_uri', target]]));
    // A client_id that is not in the hint's aud
    expectErrorPage(await endSession(browser, [
      ['id_token_hint', tokens.idToken],
      ['client_id', cli().clientId],
      ['post_logout_redirect_uri', target],
    ]));
    // A repeated parameter
    expectErrorPage(await endSession(browser, [
      ['id_token_hint', tokens.idToken],
      ['state', 'a'],
      ['state', 'b'],
    ]));
    // None of these ended anything
    expect(await silentCode(browser, client)).toBe(true);
    await refreshOk(request, client.clientId, tokens.refreshToken as string);
  } finally {
    await browser.dispose();
  }
});

test('a client without a post-logout rule is never redirected', async ({ playwright }) => {
  const browser = await Browser.open(playwright);
  try {
    const tokens = await signInWith(browser, cli());
    // C8: the CLI has no post-logout rule, so every URI is refused, even its own callback
    const target = cli().redirectUri;
    const page = await endSession(browser, [['id_token_hint', tokens.idToken], ['post_logout_redirect_uri', target]]);
    expectErrorPage(page);
    expect(goesTo(page.location, target)).toBe(false);
    // Without a URI it signs out and shows the page
    const plain = await endSession(browser, [['id_token_hint', tokens.idToken]]);
    expect(plain.status).toBe(200);
  } finally {
    await browser.dispose();
  }
});

test('deactivating a user ends their sessions', async ({ playwright, request }) => {
  const api = need(admin, WAITS.admin);
  test.skip(!ALLOW_MUTATION, WAITS.mutation);
  const user = await newUser(playwright, request, api);
  const browser = await Browser.open(playwright);
  try {
    const tokens = await signInWith(browser, cli(), { username: user.email, password: user.password });
    expect(await silentCode(browser, cli())).toBe(true);
    expect((await setUserStatus(request, api, user.id, 'INACTIVE')).status).toBe(200);
    await new Promise((resolve) => setTimeout(resolve, SETTLE_MS));
    expect((await setUserStatus(request, api, user.id, 'ACTIVE')).status).toBe(200);
    // R12, C12: the browser session ended while the user was inactive, and stays ended
    expect(await showsForm(browser, cli())).toBe(true);
    if (edgeChecks()) {
      expect(await edgeStatus(request, tokens.accessToken)).toBe(401);
    }
  } finally {
    await browser.dispose();
    await setUserStatus(request, api, user.id, 'INACTIVE');
  }
});
