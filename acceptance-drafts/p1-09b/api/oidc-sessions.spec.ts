/**
 * P1.09b — refresh and end-session, the external contract (spec:
 * kn-dev/specs/p1/09b-identity-sessions.md, R1–R3, R5–R11, C9).
 *
 * @contract: runs on today's Kelta first (`make contract-oracle`, twice, fresh stacks), then on
 * Kelta Next. Status: not yet run.
 *
 * Every case needs the platform SPA client (OIDC_SPA_CLIENT_ID, OIDC_SPA_REDIRECT_URI): it is
 * the client with refresh tokens and a post-logout rule on both stacks. The cases check only what
 * both stacks share:
 *
 * - Kelta Next also revokes on sign-out and on reuse (spec C1, C5); today's Kelta does not, so
 *   those checks are in `kn/identity/`.
 * - (review 2026-11-01, finding 8) kn-acceptance's `identity/` suite already has the `@contract`
 *   rotation cases (a refresh returns a new refresh token the gateway accepts; the replaced one
 *   is refused). They are not copied here. Its two quarantined cases (reuse revokes the
 *   successor; sign-out refuses the refresh token) are the C1 and C5 holes today's Kelta has: a
 *   `@contract` case asserts only what today's Kelta passes.
 * - Error bodies are not compared beyond the RFC 6749 `error` code; end-session error pages only
 *   by status and by "no redirect to the requested URI".
 */
import { expect, test } from '@playwright/test';
import {
  Browser,
  WAITS_09B,
  audiences,
  cli,
  decodeJwt,
  endSession,
  env,
  expectInvalidGrant,
  fakeRefreshToken,
  foreignPostLogoutUri,
  getDiscovery,
  goesTo,
  identityOf,
  need,
  oauthError,
  postLogoutUri,
  randomToken,
  refresh,
  refreshOk,
  revoke,
  showsForm,
  signInWith,
  silentCode,
  spa,
} from '../support';

const contract = { tag: '@contract' } as const;

test.describe('OIDC refresh and end-session', () => {
  test('discovery advertises refresh, revocation and end-session', contract, async ({ request }) => {
    const { document } = await getDiscovery(request);
    // R1: the SPA reads end_session_endpoint from discovery; the paths are under the issuer
    expect(document.grant_types_supported).toEqual(expect.arrayContaining(['authorization_code', 'refresh_token']));
    expect(document.revocation_endpoint).toBe(`${env.issuer}/oauth2/revoke`);
    expect(document.end_session_endpoint).toBe(`${env.issuer}/connect/logout`);
  });

  test('a refresh answer is a full token response with an ID token of the same user', contract, async ({ playwright, request }) => {
    const client = need(spa, WAITS_09B.spa);
    const browser = await Browser.open(playwright);
    try {
      const first = await signInWith(browser, client);
      // R2: the SPA's code redemption returns a refresh token
      expect(first.refreshToken, 'the code redemption returns a refresh_token').not.toBeNull();
      const next = await refreshOk(request, client.clientId, first.refreshToken as string);
      const body = next.answer.json;
      expect(next.answer.headers['cache-control'] ?? '').toContain('no-store');
      expect(String(body.token_type).toLowerCase()).toBe('bearer');
      expect(Number(body.expires_in)).toBeGreaterThan(0);
      expect(typeof body.access_token).toBe('string');
      // (review 2026-11-01, finding 8) rotation itself is identity/'s @contract case
      expect(next.refreshToken.length).toBeGreaterThan(0);
      // R7: the refreshed ID token keeps iss, sub and aud
      expect(next.idToken, 'the refresh answer has an id_token').not.toBeNull();
      const before = decodeJwt(first.idToken).claims;
      const after = decodeJwt(next.idToken as string).claims;
      expect(after.iss).toBe(before.iss);
      expect(after.sub).toBe(before.sub);
      expect(audiences(after)).toEqual(audiences(before));
      // The new access token is the same user's
      const oldAccess = decodeJwt(first.accessToken).claims;
      const newAccess = decodeJwt(next.accessToken).claims;
      expect(newAccess.sub).toBe(oldAccess.sub);
      expect(newAccess.tenant_id).toBe(oldAccess.tenant_id);
      expect(newAccess.email).toBe(oldAccess.email);
      if (env.apiBase !== null) {
        const was = await identityOf(request, first.accessToken);
        const now = await identityOf(request, next.accessToken);
        expect(now.email).toBe(was.email);
        expect(now.profileId).toBe(was.profileId);
      }
    } finally {
      await browser.dispose();
    }
  });

  test("the CLI's code redemption returns no refresh token", contract, async ({ playwright }) => {
    const browser = await Browser.open(playwright);
    try {
      // (review 2026-11-01, finding 8) R6: the CLI client has no refresh grant on either stack
      const tokens = await signInWith(browser, cli());
      expect(tokens.refreshToken, 'no refresh_token for the CLI').toBeNull();
    } finally {
      await browser.dispose();
    }
  });

  test('an unknown refresh token is refused', contract, async ({ request }) => {
    const client = need(spa, WAITS_09B.spa);
    expectInvalidGrant(await refresh(request, client.clientId, fakeRefreshToken()));
  });

  test('a refresh without client_id is refused', contract, async ({ playwright, request }) => {
    const client = need(spa, WAITS_09B.spa);
    const browser = await Browser.open(playwright);
    try {
      const first = await signInWith(browser, client);
      // R5: the client must identify itself; the refresh token alone is not enough
      const answer = await refresh(request, null, first.refreshToken as string);
      expect(answer.status, answer.text.slice(0, 300)).toBe(401);
      expect(oauthError(answer)).toBe('invalid_client');
      // ...and the refused request did not spend the token
      await refreshOk(request, client.clientId, first.refreshToken as string);
    } finally {
      await browser.dispose();
    }
  });

  test('the revocation endpoint refuses a caller without client authentication', contract, async ({ playwright, request }) => {
    const client = need(spa, WAITS_09B.spa);
    const browser = await Browser.open(playwright);
    try {
      const first = await signInWith(browser, client);
      // (review 2026-11-01, finding 8) C9: no client_id is 401 invalid_client on both stacks
      const answer = await revoke(request, { token: first.refreshToken as string, token_type_hint: 'refresh_token' });
      expect(answer.status, answer.text.slice(0, 300)).toBe(401);
      expect(oauthError(answer)).toBe('invalid_client');
      // ...and the refused request revoked nothing
      await refreshOk(request, client.clientId, first.refreshToken as string);
    } finally {
      await browser.dispose();
    }
  });

  test('end-session signs the browser out and returns to the client', contract, async ({ playwright }) => {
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
      // R8: redirect to the post-logout URI with state
      expect(page.status, page.text.slice(0, 300)).toBe(302);
      expect(goesTo(page.location, target), `Location ${page.location ?? ''}`).toBe(true);
      expect(new URL(page.location as string).searchParams.get('state')).toBe(state);
      // R9: the browser is signed out: the next authorization request shows the form
      expect(await showsForm(browser, client), 'after end-session the form shows again').toBe(true);
    } finally {
      await browser.dispose();
    }
  });

  test('end-session refuses a post-logout URI on another origin', contract, async ({ playwright }) => {
    const client = need(spa, WAITS_09B.spa);
    const browser = await Browser.open(playwright);
    try {
      const tokens = await signInWith(browser, client);
      const foreign = foreignPostLogoutUri();
      const page = await endSession(browser, [
        ['id_token_hint', tokens.idToken],
        ['post_logout_redirect_uri', foreign],
        ['state', randomToken()],
      ]);
      // R11: refused with 400, never redirected to, and the session stays signed in
      expect(page.status, page.text.slice(0, 300)).toBe(400);
      expect(page.location === null || new URL(page.location).origin !== new URL(foreign).origin).toBe(true);
      expect(await silentCode(browser, client), 'a refused end-session ends nothing').toBe(true);
    } finally {
      await browser.dispose();
    }
  });

  test('end-session without id_token_hint is refused', contract, async ({ playwright }) => {
    const client = need(spa, WAITS_09B.spa);
    const browser = await Browser.open(playwright);
    try {
      await signInWith(browser, client);
      const target = postLogoutUri(client);
      const page = await endSession(browser, [
        ['post_logout_redirect_uri', target],
        ['state', randomToken()],
      ]);
      // R10: the hint is required
      expect(page.status, page.text.slice(0, 300)).toBe(400);
      expect(goesTo(page.location, target)).toBe(false);
      expect(await silentCode(browser, client), 'a refused end-session ends nothing').toBe(true);
    } finally {
      await browser.dispose();
    }
  });
});
