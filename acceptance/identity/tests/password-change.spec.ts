/**
 * P1.09b — self-service password change and the forced change at sign-in (spec:
 * kn-dev/specs/p1/09b-identity-sessions.md, §1 "Password change", "Forced change at sign-in",
 * R13, R14, C15, C16, and (review 2026-11-01, finding 1) the user lock at code redemption).
 *
 * Kelta Next suite: runs on Kelta Next only, once 09b lands (on kn-dev's test stack;
 * the edge checks need slice 10, `edgeChecks()`). The change route is a kn-identity public route:
 * the edge forwards the bearer token and kn-identity verifies it itself (spec Q14). Environment:
 * ../support/sessions.ts.
 *
 * The forced-change case uses up its account: after it, FORCED_PASSWORD no longer signs in. Run
 * acceptance/platform/identity-sessions.sh with a new FORCED_PASSWORD before the next run. Its account is
 * a bootstrap admin, whose password 09a always flags. (review 2026-11-01, finding 9) The lockout
 * case locks a second such account (FORCED_LOCKOUT_*), made by the same script run.
 */
import { expect, test } from '@playwright/test';
import { expectNoCode } from '../../support/no-code';
import {
  API_SLICES,
  Browser,
  LOCKOUT_THRESHOLD,
  WAITS_09B,
  adminForMutation,
  authorizeUrl,
  changePassword,
  expectPasswordChanged,
  defaultParams,
  deleteSetting,
  edgeChecks,
  edgeStatus,
  endSession,
  env,
  errorCodes,
  errorPointers,
  expectInvalidGrant,
  formWith,
  gateOnIdentitySlices,
  gateOnSlices,
  getDiscovery,
  isRecord,
  isRedirectTo,
  need,
  newPassword,
  newUser,
  newVerifier,
  optional,
  putSetting,
  stored,
  redeemLater,
  refresh,
  refreshOk,
  refusedAtEdge,
  runAuthorize,
  setUserStatus,
  showsForm,
  signInWith,
  skipUnlessSettingDefined,
  spa,
  tokenRequest,
  unredeemedCode,
  type ApiResult,
  type Credentials,
  type OidcClient,
  type Page,
} from '../support/sessions';

// 09b on top of 09a; 10 is not in the gate (09a review 2026-11-01, finding 11): `edgeChecks()`
gateOnIdentitySlices('09b');

function details(result: ApiResult): string[] {
  const errors = result.body.errors;
  return Array.isArray(errors) ? errors.filter(isRecord).map((e) => String(e.detail)) : [];
}

/** True when a fresh browser gets a code with these credentials. */
async function signsIn(playwright: Parameters<typeof Browser.open>[0], client: OidcClient, credentials: Credentials, issuer = env.issuer): Promise<boolean> {
  const browser = await Browser.open(playwright, issuer);
  try {
    const { document } = await getDiscovery(browser.request, issuer);
    const params = defaultParams(newVerifier(), { clientId: client.clientId, redirectUri: client.redirectUri });
    const result = await runAuthorize(browser, authorizeUrl(document, params), params.redirectUri, credentials);
    return result.callback !== null;
  } finally {
    await browser.dispose();
  }
}

test.describe('self-service change', () => {
  test('a user changes their password and keeps only this grant', async ({ playwright, request }) => {
    const client = need(spa, WAITS_09B.spa);
    const api = adminForMutation();
    const user = await newUser(playwright, request, api);
    const here = await Browser.open(playwright);
    const there = await Browser.open(playwright);
    try {
      const old: Credentials = { username: user.email, password: user.password };
      const mine = await signInWith(here, client, old);
      const theirs = await signInWith(there, client, old);
      const next = newPassword();
      const answer = await changePassword(request, mine.accessToken, { currentPassword: user.password, newPassword: next });
      expectPasswordChanged(answer);
      // C15: the caller's grant stays exactly as it was...
      await refreshOk(request, client.clientId, mine.refreshToken as string);
      // ...(review 2026-11-01, finding 13) but every browser session ends, this one included
      expect(await showsForm(here, client)).toBe(true);
      if (edgeChecks()) {
        expect(await edgeStatus(request, mine.accessToken)).toBe(200);
      }
      // R13: every other session and grant of the user ends
      expectInvalidGrant(await refresh(request, client.clientId, theirs.refreshToken as string));
      expect(await showsForm(there, client)).toBe(true);
      if (edgeChecks()) {
        await refusedAtEdge(request, theirs.accessToken);
      }
      // The old password is gone, the new one signs in
      expect(await signsIn(playwright, client, old)).toBe(false);
      expect(await signsIn(playwright, client, { username: user.email, password: next })).toBe(true);
    } finally {
      await here.dispose();
      await there.dispose();
      await setUserStatus(request, api, user.id, 'INACTIVE');
    }
  });

  test('a code issued in another browser before the change is refused after it', async ({ playwright, request }) => {
    const client = need(spa, WAITS_09B.spa);
    const api = adminForMutation();
    const user = await newUser(playwright, request, api);
    const here = await Browser.open(playwright);
    const there = await Browser.open(playwright);
    try {
      const old: Credentials = { username: user.email, password: user.password };
      const mine = await signInWith(here, client, old);
      await signInWith(there, client, old);
      // (review 2026-11-01, finding 1) a code taken from the other session and kept unredeemed,
      // as a thief with a copy of that cookie would...
      const kept = await unredeemedCode(there, client);
      const answer = await changePassword(request, mine.accessToken, { currentPassword: user.password, newPassword: newPassword() });
      expectPasswordChanged(answer);
      // ...is refused after the change: redemption re-reads the session under the user lock
      expectInvalidGrant(await redeemLater(request, kept));
    } finally {
      await here.dispose();
      await there.dispose();
      await setUserStatus(request, api, user.id, 'INACTIVE');
    }
  });

  test('a wrong current password is refused and counts toward lockout', async ({ playwright, request }) => {
    const client = need(spa, WAITS_09B.spa);
    const api = adminForMutation();
    gateOnSlices(...API_SLICES.settings);
    await skipUnlessSettingDefined(request, api, 'identity.password.lockout-threshold');
    expect(stored(await putSetting(request, api, 'identity.password.lockout-threshold', 'tenant', 3))).toBe(true);
    const user = await newUser(playwright, request, api);
    const browser = await Browser.open(playwright);
    try {
      const tokens = await signInWith(browser, client, { username: user.email, password: user.password });
      const expectWrong = (result: ApiResult, label: string): void => {
        expect(result.status, `${label}: ${JSON.stringify(result.body)}`).toBe(400);
        expect(errorCodes(result)).toEqual(['CURRENT_PASSWORD_INVALID']);
        expect(errorPointers(result)).toEqual(['/data/attributes/currentPassword']);
        expect(details(result)).toEqual(['Current password is incorrect.']);
      };
      for (let i = 0; i < 3; i++) {
        expectWrong(
          await changePassword(request, tokens.accessToken, { currentPassword: `${user.password}-wrong-${i}`, newPassword: newPassword() }),
          `attempt ${i + 1}`,
        );
      }
      // C15: locked now; the right current password gets the same answer, and sign-in fails too
      expectWrong(await changePassword(request, tokens.accessToken, { currentPassword: user.password, newPassword: newPassword() }), 'locked');
      expect(await signsIn(playwright, client, { username: user.email, password: user.password })).toBe(false);
    } finally {
      await browser.dispose();
      await deleteSetting(request, api, 'identity.password.lockout-threshold', 'tenant');
      await setUserStatus(request, api, user.id, 'INACTIVE');
    }
  });

  test('a new password that breaks a rule or repeats the current one is refused', async ({ playwright, request }) => {
    const client = need(spa, WAITS_09B.spa);
    const api = adminForMutation();
    const user = await newUser(playwright, request, api);
    const browser = await Browser.open(playwright);
    try {
      const tokens = await signInWith(browser, client, { username: user.email, password: user.password });
      // C15: new equal to current
      const same = await changePassword(request, tokens.accessToken, { currentPassword: user.password, newPassword: user.password });
      expect(same.status, JSON.stringify(same.body)).toBe(400);
      expect(errorPointers(same)).toEqual(['/data/attributes/newPassword']);
      expect(details(same)).toEqual(['Password was recently used']);
      // R13: 09a's rules, one error per failed rule, each on newPassword
      for (const weak of ['Kq7', user.email]) {
        const answer = await changePassword(request, tokens.accessToken, { currentPassword: user.password, newPassword: weak });
        expect(answer.status, JSON.stringify(answer.body)).toBe(400);
        expect(errorPointers(answer).length).toBeGreaterThan(0);
        expect(new Set(errorPointers(answer))).toEqual(new Set(['/data/attributes/newPassword']));
      }
      // A missing attribute
      const missing = await changePassword(request, tokens.accessToken, { currentPassword: user.password });
      expect(missing.status, JSON.stringify(missing.body)).toBe(400);
      expect(errorPointers(missing)).toContain('/data/attributes/newPassword');
      // Nothing changed: the old password still signs in, every grant still works
      await refreshOk(request, client.clientId, tokens.refreshToken as string);
      expect(await signsIn(playwright, client, { username: user.email, password: user.password })).toBe(true);
    } finally {
      await browser.dispose();
      await setUserStatus(request, api, user.id, 'INACTIVE');
    }
  });

  test('the call needs a signed-in user', async ({ playwright, request }) => {
    const client = need(spa, WAITS_09B.spa);
    const browser = await Browser.open(playwright);
    try {
      const tokens = await signInWith(browser, client);
      // A wrong current password everywhere: a call that got past authentication would answer
      // 400, never change anything, so 401 is the only passing answer
      const attempt = { currentPassword: `${env.password}-wrong`, newPassword: newPassword() };
      expect((await changePassword(request, null, attempt)).status).toBe(401);
      // The session cookie is not a credential: this browser is signed in, and still 401
      expect((await changePassword(browser.request, null, attempt)).status).toBe(401);
      // An ID token is not an access token (no header typ at+jwt)
      expect((await changePassword(request, tokens.idToken, attempt)).status).toBe(401);
      // An access token whose grant was revoked by end-session
      await endSession(browser, [['id_token_hint', tokens.idToken]]);
      if (edgeChecks()) {
        await refusedAtEdge(request, tokens.accessToken);
      }
      expect((await changePassword(request, tokens.accessToken, attempt)).status).toBe(401);
    } finally {
      await browser.dispose();
    }
  });
});

/** Follows redirects from `page` on the auth host until one goes to `redirectUri`. */
async function follow(browser: Browser, page: Page, redirectUri: string): Promise<{ callback: URL | null; last: Page }> {
  let current = page;
  for (let hop = 0; hop < 12; hop++) {
    if (current.location === null) {
      return { callback: null, last: current };
    }
    if (isRedirectTo(current.location, redirectUri)) {
      return { callback: new URL(current.location), last: current };
    }
    current = await browser.get(current.location);
  }
  throw new Error('more than 12 redirects');
}

test.describe('forced change', () => {
  test('a flagged credential must be changed at sign-in, then continues to the client', async ({ playwright, request }) => {
    const issuer = optional('FORCED_ISSUER');
    const username = optional('FORCED_USERNAME');
    const password = optional('FORCED_PASSWORD');
    const redirectUri = optional('FORCED_REDIRECT_URI');
    test.skip(issuer === null || username === null || password === null || redirectUri === null, WAITS_09B.forced);
    const forcedIssuer = issuer as string;
    const current = password as string;
    const callbackUri = redirectUri as string;
    const browser = await Browser.open(playwright, forcedIssuer);
    const stranger = await Browser.open(playwright, forcedIssuer);
    try {
      const { document } = await getDiscovery(browser.request, forcedIssuer);
      const verifier = newVerifier();
      const params = defaultParams(verifier, { clientId: env.clientId, redirectUri: callbackUri });
      const started = await runAuthorize(browser, authorizeUrl(document, params), callbackUri, { username: username as string, password: current });
      // R14: the right password of a flagged credential gives the change form, no code
      expectNoCode(started.callback);
      expect(started.last.status, started.last.text.slice(0, 300)).toBe(200);
      expect(started.last.text).toContain('<h1>Change Password</h1>');
      expect(started.last.text).toContain('You must change your password before continuing.');
      // (review 2026-11-01, finding 15) form-action allows the client's origin, so the redirect
      // that ends a successful change is not blocked
      expect(started.last.headers['content-security-policy'] ?? '').toContain(new URL(callbackUri).origin);
      let form = formWith(started.last, 'newPassword');
      expect(form, 'the change form').not.toBeNull();
      expect(form?.inputs).toEqual(expect.arrayContaining(['currentPassword', 'newPassword', 'confirmPassword']));
      expect(Object.keys(form?.hidden ?? {})).toEqual(expect.arrayContaining(['change_request', 'authorize_url']));
      const next = newPassword();
      const submit = async (fields: Record<string, string>, from = browser): Promise<Page> => {
        const live = form as NonNullable<typeof form>;
        return from.postForm(live.action, { ...live.hidden, ...fields });
      };
      const expectRerender = (page: Page, message: string): void => {
        expect(page.status, page.text.slice(0, 300)).toBe(200);
        expect(page.text).toContain(message);
        form = formWith(page, 'newPassword');
        expect(form, 'the form again, same ticket').not.toBeNull();
      };
      // C16: the ticket is bound to this browser; another one gets the error page, nothing checked
      const foreign = await submit({ currentPassword: current, newPassword: next, confirmPassword: next }, stranger);
      expect(foreign.status, foreign.text.slice(0, 300)).toBe(400);
      expect(foreign.text).toContain('<h1>Sign-in error</h1>');
      // R14: the form's own errors
      expectRerender(await submit({ currentPassword: current, newPassword: next, confirmPassword: `${next}x` }), 'New passwords do not match.');
      expectRerender(await submit({ currentPassword: `${current}-wrong`, newPassword: next, confirmPassword: next }), 'Current password is incorrect.');
      expectRerender(await submit({ currentPassword: current, newPassword: current, confirmPassword: current }), 'Password was recently used');
      // C16: success continues the authorization request to the client
      const used = form as NonNullable<typeof form>;
      const done = await submit({ currentPassword: current, newPassword: next, confirmPassword: next });
      const { callback } = await follow(browser, done, callbackUri);
      expect(callback, `no redirect to the client: ${done.status} ${done.text.slice(0, 300)}`).not.toBeNull();
      expect(callback?.searchParams.get('state')).toBe(params.state);
      const code = callback?.searchParams.get('code') ?? '';
      const tokens = await tokenRequest(
        request,
        { grant_type: 'authorization_code', code, redirect_uri: callbackUri, client_id: env.clientId, code_verifier: verifier },
        forcedIssuer,
      );
      expect(tokens.status, tokens.text.slice(0, 300)).toBe(200);
      // A used ticket gives nothing in a browser without a session
      const replay = await stranger.postForm(used.action, { ...used.hidden, currentPassword: next, newPassword: newPassword(), confirmPassword: 'x' });
      const replayed = await follow(stranger, replay, callbackUri);
      expect(replayed.callback, 'a used ticket issues no code').toBeNull();
      // The old password is gone; the new one signs in without the change form
      const cli: OidcClient = { clientId: env.clientId, redirectUri: callbackUri };
      expect(await signsIn(playwright, cli, { username: username as string, password: current }, forcedIssuer)).toBe(false);
      expect(await signsIn(playwright, cli, { username: username as string, password: next }, forcedIssuer)).toBe(true);
      test.info().annotations.push({ type: 'forced-account', description: 'used up: rerun acceptance/platform/identity-sessions.sh' });
    } finally {
      await browser.dispose();
      await stranger.dispose();
    }
  });

  test('a wrong current password on the change form counts toward lockout', async ({ playwright }) => {
    const issuer = optional('FORCED_LOCKOUT_ISSUER');
    const username = optional('FORCED_LOCKOUT_USERNAME');
    const password = optional('FORCED_PASSWORD');
    const redirectUri = optional('FORCED_LOCKOUT_REDIRECT_URI');
    test.skip(issuer === null || username === null || password === null || redirectUri === null, WAITS_09B.forcedLockout);
    const forcedIssuer = issuer as string;
    const current = password as string;
    const callbackUri = redirectUri as string;
    const credentials: Credentials = { username: username as string, password: current };
    const browser = await Browser.open(playwright, forcedIssuer);
    try {
      const { document } = await getDiscovery(browser.request, forcedIssuer);
      const params = defaultParams(newVerifier(), { clientId: env.clientId, redirectUri: callbackUri });
      const started = await runAuthorize(browser, authorizeUrl(document, params), callbackUri, credentials);
      expect(started.last.text).toContain('<h1>Change Password</h1>');
      let form = formWith(started.last, 'newPassword');
      expect(form, 'the change form').not.toBeNull();
      const next = newPassword();
      const attempt = async (currentPassword: string, label: string): Promise<void> => {
        const live = form as NonNullable<typeof form>;
        const page = await browser.postForm(live.action, { ...live.hidden, currentPassword, newPassword: next, confirmPassword: next });
        expect(page.status, `${label}: ${page.text.slice(0, 300)}`).toBe(200);
        expect(page.text, label).toContain('Current password is incorrect.');
        form = formWith(page, 'newPassword');
        expect(form, `${label}: the form again`).not.toBeNull();
      };
      // (review 2026-11-01, finding 9) C16: each wrong current password counts, as at sign-in
      for (let i = 0; i < LOCKOUT_THRESHOLD; i++) {
        await attempt(`${current}-wrong-${i}`, `attempt ${i + 1}`);
      }
      // Locked now: the right current password gets the same answer, and changes nothing
      await attempt(current, 'locked');
      // A fresh sign-in with the right password is refused too: no change form, no code
      const fresh = await Browser.open(playwright, forcedIssuer);
      try {
        const again = defaultParams(newVerifier(), { clientId: env.clientId, redirectUri: callbackUri });
        const result = await runAuthorize(fresh, authorizeUrl(document, again), callbackUri, credentials);
        expectNoCode(result.callback);
        expect(formWith(result.last, 'newPassword')).toBeNull();
      } finally {
        await fresh.dispose();
      }
      test.info().annotations.push({ type: 'forced-lockout-account', description: 'locked: rerun acceptance/platform/identity-sessions.sh' });
    } finally {
      await browser.dispose();
    }
  });
});
