/**
 * P1.09b — end-session beyond the external contract, and sessions ended by events (spec:
 * kn-dev/specs/p1/09b-identity-sessions.md, R8–R12, C5–C8, C12, (Craig 2026-11-01, P4) C20
 * the sign-out confirmation, and (review 2026-11-01, finding 1) the user lock at code
 * redemption). The end-session cases that were `@contract` in kn-acceptance's
 * `api/tests/endpoints/oidc-sessions.spec.ts` are here (kn-dev spec ops/acceptance-in-kn-dev §4).
 *
 * Kelta Next suite: runs on Kelta Next only, once 09b lands (on kn-dev's test stack;
 * the edge checks need slice 10, `edgeChecks()`). The sign-out confirmation's cases also wait for
 * kn-identity's P4 build: they skip until KN_SLICES lists `09b-p4`.
 * Environment: ../support/sessions.ts.
 */
import { expect, test } from '@playwright/test';
import {
  Browser,
  SETTLE_MS,
  WAITS_09B,
  adminForMutation,
  cli,
  edgeChecks,
  edgeStatus,
  endSession,
  expectInvalidGrant,
  foreignPostLogoutUri,
  formWith,
  gateOnIdentitySlices,
  gateOnSlices,
  goesTo,
  need,
  newUser,
  postLogoutUri,
  randomToken,
  redeemLater,
  refresh,
  refreshOk,
  refusedAtEdge,
  setUserStatus,
  showsForm,
  signInWith,
  silentCode,
  spa,
  unredeemedCode,
  userinfo,
  type Page,
} from '../support/sessions';

// 09b on top of 09a; 10 is not in the gate (09a review 2026-11-01, finding 11): `edgeChecks()`
gateOnIdentitySlices('09b');

/** The gate id of spec 09b's follow-up P4, the sign-out confirmation (C20), in KN_SLICES. */
const SIGN_OUT_CONFIRMATION = '09b-p4';

/** An end-session refusal: the 400 "Sign-out error" page, never a redirect. */
function expectErrorPage(page: Page): void {
  expect(page.status, page.text.slice(0, 300)).toBe(400);
  expect(page.location).toBeNull();
  expect(page.text).toContain('<h1>Sign-out error</h1>');
  expect(page.text).toMatch(/id="error"/);
}

test("end-session revokes the session's refresh tokens", async ({ playwright, request }) => {
  const client = need(spa, WAITS_09B.spa);
  const browser = await Browser.open(playwright);
  try {
    const first = await signInWith(browser, client);
    const second = await refreshOk(request, client.clientId, first.refreshToken as string);
    // (review 2026-11-01, finding 17) POST, as kn-shell signs out: the hint stays out of URLs
    const page = await endSession(
      browser,
      [
        ['id_token_hint', second.idToken ?? first.idToken],
        ['post_logout_redirect_uri', postLogoutUri(client)],
      ],
      'POST',
    );
    expect(page.status).toBe(302);
    // C5: the family ends with the session
    expectInvalidGrant(await refresh(request, client.clientId, second.refreshToken));
  } finally {
    await browser.dispose();
  }
});

test('end-session signs the browser out and returns to the client with state', async ({ playwright }) => {
  const client = need(spa, WAITS_09B.spa);
  const browser = await Browser.open(playwright);
  try {
    const tokens = await signInWith(browser, client);
    expect(await silentCode(browser, client), 'signed in: a second authorization needs no password').toBe(true);
    const state = randomToken();
    const target = postLogoutUri(client);
    const page = await endSession(browser, [
      ['id_token_hint', tokens.idToken],
      ['post_logout_redirect_uri', target],
      ['state', state],
    ]);
    // R8: a redirect to the post-logout URI with state
    expect(page.status, page.text.slice(0, 300)).toBe(302);
    expect(goesTo(page.location, target), `Location ${page.location ?? ''}`).toBe(true);
    expect(new URL(page.location as string).searchParams.get('state')).toBe(state);
    // R9: the browser is signed out: the next authorization request shows the form
    expect(await showsForm(browser, client), 'after end-session the form shows again').toBe(true);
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

test('a code issued before end-session is refused after it', async ({ playwright, request }) => {
  const client = need(spa, WAITS_09B.spa);
  const browser = await Browser.open(playwright);
  try {
    const tokens = await signInWith(browser, client);
    // (review 2026-11-01, finding 1) a code taken from the session and kept unredeemed...
    const kept = await unredeemedCode(browser, client);
    await endSession(browser, [['id_token_hint', tokens.idToken]], 'POST');
    // ...is refused once the session has ended: redemption re-reads the session under the lock
    expectInvalidGrant(await redeemLater(request, kept));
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

test("end-session with another user's hint keeps this browser's session", async ({ playwright, request }) => {
  const client = need(spa, WAITS_09B.spa);
  const api = adminForMutation();
  const other = await newUser(playwright, request, api);
  const victim = await Browser.open(playwright);
  const attacker = await Browser.open(playwright);
  try {
    await signInWith(victim, client);
    const cookie = await victim.sessionCookie();
    expect(cookie, "the victim's session cookie").not.toBeNull();
    const own = await signInWith(attacker, client, { username: other.email, password: other.password });
    // (review 2026-11-01, finding 12) a top-level GET in the victim's browser with the
    // attacker's own valid hint: it ends the attacker's session, never the victim's
    const page = await endSession(victim, [['id_token_hint', own.idToken]]);
    expect(page.status, page.text.slice(0, 300)).toBe(200);
    expect(page.headers['set-cookie'] ?? '').not.toContain(`${cookie?.name ?? ''}=`);
    expect(await victim.sessionCookie(), "the victim's cookie stays").not.toBeNull();
    expect(await silentCode(victim, client), "the victim's session stays").toBe(true);
  } finally {
    await victim.dispose();
    await attacker.dispose();
    await setUserStatus(request, api, other.id, 'INACTIVE');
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
    expect(page.text).toContain('<h1>Signed out — Kelta Platform</h1>');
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
    // R10, Q19: an access token is not a hint. (P4, C20) A missing hint is no error: it asks.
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
    // R11: a post-logout URI on an origin no client registers is never redirected to
    const foreign = foreignPostLogoutUri();
    const page = await endSession(browser, [
      ['id_token_hint', tokens.idToken],
      ['post_logout_redirect_uri', foreign],
      ['state', randomToken()],
    ]);
    expectErrorPage(page);
    expect(goesTo(page.location, foreign)).toBe(false);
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
  const api = adminForMutation();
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

/** The sign-out confirmation's form: its action and hidden `logout_request`. */
function confirmation(page: Page): { action: string; fields: Record<string, string> } {
  expect(page.status, page.text.slice(0, 300)).toBe(200);
  expect(page.text).toContain('<h1>Sign out</h1>');
  expect(page.text).toContain('Do you want to sign out?');
  const form = formWith(page, 'logout_request');
  expect(form, 'the confirmation form').not.toBeNull();
  expect(form?.method).toBe('post');
  expect(new URL(form?.action ?? page.url).pathname).toBe(`${new URL(page.url).pathname}/confirm`);
  expect(form?.hidden.logout_request ?? '').not.toBe('');
  return { action: form?.action ?? '', fields: form?.hidden ?? {} };
}

/** Posts the confirmation from `browser` (its cookies go along). */
function confirm(browser: Browser, form: { action: string; fields: Record<string, string> }): Promise<Page> {
  return browser.postForm(form.action, form.fields);
}

test.describe('sign-out confirmation', () => {
  // P4 (Craig 2026-11-01), C20: without id_token_hint, end-session asks (RP-Initiated Logout §2)
  gateOnSlices(SIGN_OUT_CONFIRMATION);

  test('end-session without a hint asks and ends nothing', async ({ playwright, request }) => {
    const client = need(spa, WAITS_09B.spa);
    const browser = await Browser.open(playwright);
    try {
      const tokens = await signInWith(browser, client);
      for (const method of ['GET', 'POST'] as const) {
        const page = await endSession(browser, [['state', randomToken()]], method);
        confirmation(page);
        expect(page.location, 'no redirect').toBeNull();
        // 09a's security headers; a confirm button is never framed
        const csp = page.headers['content-security-policy'] ?? '';
        expect(csp).toContain("frame-ancestors 'none'");
        expect(csp).toMatch(/form-action 'self'(;|$)/);
        expect(page.headers['cache-control'] ?? '').toContain('no-store');
        expect(page.headers['x-content-type-options']).toBe('nosniff');
        expect(page.text).toMatch(/<button[^>]*id="submit"[^>]*>Sign out<\/button>/);
        expect(page.text.match(/<button\b/g)?.length, 'no cancel control: one button').toBe(1);
      }
      // Asking ended nothing
      expect(await browser.sessionCookie(), 'the session cookie stays').not.toBeNull();
      expect(await silentCode(browser, client)).toBe(true);
      await refreshOk(request, client.clientId, tokens.refreshToken as string);
    } finally {
      await browser.dispose();
    }
  });

  test('the confirmation signs this browser out and shows the signed-out page', async ({ playwright, request }) => {
    const client = need(spa, WAITS_09B.spa);
    const laptop = await Browser.open(playwright);
    const phone = await Browser.open(playwright);
    try {
      const here = await signInWith(laptop, client);
      const there = await signInWith(phone, client);
      const form = confirmation(await endSession(laptop, [], 'POST'));
      const page = await confirm(laptop, form);
      expect(page.status, page.text.slice(0, 300)).toBe(200);
      expect(page.text).toContain('<h1>Signed out — Kelta Platform</h1>');
      expect(page.text).toContain('You are signed out.');
      expect(await laptop.sessionCookie(), 'the session cookie is cleared').toBeNull();
      // C5: this browser's grant ends with its session
      expectInvalidGrant(await refresh(request, client.clientId, here.refreshToken as string));
      expect(await showsForm(laptop, client)).toBe(true);
      // C6: only this browser's session: the other device keeps its own
      expect(await silentCode(phone, client)).toBe(true);
      await refreshOk(request, client.clientId, there.refreshToken as string);
    } finally {
      await laptop.dispose();
      await phone.dispose();
    }
  });

  test("the confirmation returns to a client's listed post-logout URI with state", async ({ playwright }) => {
    const client = need(spa, WAITS_09B.spa);
    const browser = await Browser.open(playwright);
    try {
      await signInWith(browser, client);
      const target = postLogoutUri(client);
      const state = randomToken();
      const page = await endSession(browser, [
        ['client_id', client.clientId],
        ['post_logout_redirect_uri', target],
        ['state', state],
      ]);
      const form = confirmation(page);
      // The page lets its form's redirect reach the client (09b finding 15)
      expect(page.headers['content-security-policy'] ?? '').toContain(`form-action 'self' ${new URL(target).origin}`);
      const done = await confirm(browser, form);
      expect(done.status, done.text.slice(0, 300)).toBe(302);
      expect(goesTo(done.location, target), `Location ${done.location ?? ''}`).toBe(true);
      expect(new URL(done.location as string).searchParams.get('state')).toBe(state);
      expect(await showsForm(browser, client)).toBe(true);
    } finally {
      await browser.dispose();
    }
  });

  test('a post-logout URI without a hint needs client_id', async ({ playwright, request }) => {
    const client = need(spa, WAITS_09B.spa);
    const browser = await Browser.open(playwright);
    try {
      const tokens = await signInWith(browser, client);
      const target = postLogoutUri(client);
      // RP-Initiated Logout §3: without a hint nothing else ties the URI to a client
      for (const method of ['GET', 'POST'] as const) {
        const page = await endSession(browser, [['post_logout_redirect_uri', target], ['state', randomToken()]], method);
        expectErrorPage(page);
        expect(goesTo(page.location, target)).toBe(false);
      }
      // A client whose rule does not allow it (the CLI has none)
      expectErrorPage(await endSession(browser, [['client_id', cli().clientId], ['post_logout_redirect_uri', target]]));
      // None of these ended anything
      expect(await silentCode(browser, client)).toBe(true);
      await refreshOk(request, client.clientId, tokens.refreshToken as string);
    } finally {
      await browser.dispose();
    }
  });

  test('a confirmation posted from another site ends nothing', async ({ playwright, request }) => {
    const client = need(spa, WAITS_09B.spa);
    const victim = await Browser.open(playwright);
    const elsewhere = await Browser.open(playwright);
    try {
      const tokens = await signInWith(victim, client);
      const form = confirmation(await endSession(victim, []));
      // A cross-site post carries no SameSite=Lax cookie: the ticket's browser binding fails
      expectErrorPage(await confirm(elsewhere, form));
      expect(await silentCode(victim, client), "the victim's session stays").toBe(true);
      await refreshOk(request, client.clientId, tokens.refreshToken as string);
      // ...and the refusal spent nothing: the victim's own confirmation still works
      const page = await confirm(victim, form);
      expect(page.status, page.text.slice(0, 300)).toBe(200);
      expect(page.text).toContain('<h1>Signed out — Kelta Platform</h1>');
    } finally {
      await victim.dispose();
      await elsewhere.dispose();
    }
  });

  test('a spent confirmation is refused', async ({ playwright }) => {
    const client = need(spa, WAITS_09B.spa);
    const browser = await Browser.open(playwright);
    try {
      await signInWith(browser, client);
      const form = confirmation(await endSession(browser, []));
      expect((await confirm(browser, form)).status).toBe(200);
      // Single use: the ticket is taken once
      expectErrorPage(await confirm(browser, form));
    } finally {
      await browser.dispose();
    }
  });
});
