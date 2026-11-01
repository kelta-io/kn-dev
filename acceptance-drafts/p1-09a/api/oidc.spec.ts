/**
 * P1.09a — the OIDC provider's external contract (spec: kn-dev/specs/p1/09a-identity-core.md,
 * "OIDC contract", R1–R4, R7, R14–R16, R19, R25, C1).
 *
 * @contract: runs on today's Kelta first (`make contract-oracle`, twice, fresh stacks), then on
 * Kelta Next. Status: not yet run.
 *
 * Every value that differs per install comes from the environment (support.ts): the issuer,
 * the client, the redirect URI and the account. On Kelta Next the issuer is the tenant issuer
 * "<KELTA_AUTH_ISSUER_URI>/<slug>" (spec C1, P1); on today's Kelta it is the one issuer. The
 * cases check only what both stacks share:
 *
 * - `sub` is compared, never parsed: today's code flow sends the email, Kelta Next the user id
 *   (spec C3, P2; `kn/identity/oidc.spec.ts` checks the id).
 * - Error bodies are not compared beyond the RFC 6749 `error` code.
 * - Kelta Next adds `iss` to every authorization response (spec C10); it is not checked here.
 */
import { expect, test } from '@playwright/test';
import {
  Browser,
  audiences,
  authorizeUrl,
  codeFlow,
  decodeEntities,
  decodeJwt,
  defaultParams,
  env,
  getDiscovery,
  getJwks,
  identityOf,
  newVerifier,
  randomToken,
  redeem,
  runAuthorize,
  signIn,
  userinfo,
  verifiesWith,
} from '../support';

const contract = { tag: '@contract' } as const;

test.describe('OIDC provider', () => {
  test('discovery names the issuer and its endpoints', contract, async ({ request }) => {
    const { document } = await getDiscovery(request);
    // R1: issuer and endpoints are Spring Authorization Server's paths under the issuer
    expect(document.issuer).toBe(env.issuer);
    expect(document.authorization_endpoint).toBe(`${env.issuer}/oauth2/authorize`);
    expect(document.token_endpoint).toBe(`${env.issuer}/oauth2/token`);
    expect(document.jwks_uri).toBe(`${env.issuer}/oauth2/jwks`);
    expect(document.userinfo_endpoint).toBe(`${env.issuer}/userinfo`);
    expect(document.response_types_supported).toContain('code');
    expect(document.code_challenge_methods_supported).toContain('S256');
    expect(document.id_token_signing_alg_values_supported).toContain('RS256');
    expect(document.subject_types_supported).toContain('public');
    expect(document.scopes_supported).toEqual(expect.arrayContaining(['openid', 'profile', 'email']));
  });

  test('the JWKS publishes public keys that verify the tokens', contract, async ({ playwright, request }) => {
    const keys = await getJwks(request);
    expect(keys.length).toBeGreaterThan(0);
    for (const key of keys) {
      // R15: RSA public members only, each with a kid
      expect(key.kty).toBe('RSA');
      expect(typeof key.kid).toBe('string');
      expect(typeof key.n).toBe('string');
      expect(typeof key.e).toBe('string');
      for (const secret of ['d', 'p', 'q', 'dp', 'dq', 'qi']) {
        expect(key, `JWKS member ${secret}`).not.toHaveProperty(secret);
      }
    }
    const browser = await Browser.open(playwright);
    try {
      const tokens = await signIn(browser);
      expect(verifiesWith(decodeJwt(tokens.idToken), keys), 'ID token signature').toBe(true);
      expect(verifiesWith(decodeJwt(tokens.accessToken), keys), 'access token signature').toBe(true);
    } finally {
      await browser.dispose();
    }
  });

  test('authorization code with PKCE yields signed tokens', contract, async ({ playwright }) => {
    const browser = await Browser.open(playwright);
    try {
      // R25: an unauthenticated request shows the sign-in form, then continues to the code
      const flow = await codeFlow(browser);
      expect(flow.sawForm, 'the password form was shown').toBe(true);
      // R2: state comes back unchanged
      expect(flow.callback.searchParams.get('state')).toBe(flow.params.state);

      const response = await redeem(browser.request, flow);
      // R14: the token answer
      expect(response.status, response.text.slice(0, 300)).toBe(200);
      expect(String(response.json.token_type).toLowerCase()).toBe('bearer');
      expect(typeof response.json.access_token).toBe('string');
      expect(typeof response.json.id_token).toBe('string');
      expect(Number(response.json.expires_in)).toBeGreaterThan(0);
      expect(response.headers['cache-control'] ?? '').toContain('no-store');

      const id = decodeJwt(String(response.json.id_token));
      expect(id.header.alg).toBe('RS256');
      expect(id.claims.iss).toBe(env.issuer);
      expect(audiences(id.claims)).toContain(env.clientId);
      expect(id.claims.nonce).toBe(flow.params.nonce);
      expect(Number(id.claims.exp)).toBeGreaterThan(Number(id.claims.iat));
      expect(typeof id.claims.sub).toBe('string');

      const access = decodeJwt(String(response.json.access_token));
      expect(access.header.alg).toBe('RS256');
      expect(access.claims.iss).toBe(env.issuer);
      // both tokens name the same subject (its form differs per stack: see the file header)
      expect(access.claims.sub).toBe(id.claims.sub);
    } finally {
      await browser.dispose();
    }
  });

  test('the access token carries the tenant and the user\'s email', contract, async ({ playwright }) => {
    const browser = await Browser.open(playwright);
    try {
      const { accessToken } = await signIn(browser);
      const claims = decodeJwt(accessToken).claims;
      // R16
      expect(String(claims.email).toLowerCase()).toBe(env.username.toLowerCase());
      expect(claims.preferred_username).toBe(claims.email);
      expect(typeof claims.tenant_id).toBe('string');
      expect(typeof claims.profile_id).toBe('string');
      expect(typeof claims.profile_name).toBe('string');
      expect(typeof claims.user_type).toBe('string');
      expect(claims.auth_method).toBe('internal');
    } finally {
      await browser.dispose();
    }
  });

  test('userinfo answers the signed-in user', contract, async ({ playwright, request }) => {
    const browser = await Browser.open(playwright);
    try {
      const { accessToken, idToken } = await signIn(browser);
      const sub = decodeJwt(idToken).claims.sub;
      // R19: GET and POST, bearer in the header
      for (const method of ['GET', 'POST'] as const) {
        const answer = await userinfo(request, accessToken, method);
        expect(answer.status, `${method}: ${answer.text.slice(0, 300)}`).toBe(200);
        expect(answer.json.sub, method).toBe(sub);
        expect(String(answer.json.email).toLowerCase(), method).toBe(env.username.toLowerCase());
      }
      const refused = await userinfo(request, `${accessToken.slice(0, -4)}AAAA`);
      expect(refused.status, 'a token with a broken signature').toBe(401);
    } finally {
      await browser.dispose();
    }
  });

  test('the access token is accepted by the API as the same user', contract, async ({ playwright, request }) => {
    test.skip(env.apiBase === null, 'needs API_BASE_URL of the same tenant');
    const browser = await Browser.open(playwright);
    try {
      const { accessToken } = await signIn(browser);
      const identity = await identityOf(request, accessToken);
      expect(String(identity.email).toLowerCase()).toBe(env.username.toLowerCase());
      expect(identity.profileId).toBe(decodeJwt(accessToken).claims.profile_id);
    } finally {
      await browser.dispose();
    }
  });

  test('a public client must send an S256 code challenge', contract, async ({ playwright, request }) => {
    const { document } = await getDiscovery(request);
    // R3: no challenge, `plain`, and a challenge without a method (RFC 7636's default is plain)
    const cases: Array<[string, { codeChallenge: string | null; codeChallengeMethod: string | null }]> = [
      ['no code_challenge', { codeChallenge: null, codeChallengeMethod: null }],
      ['plain', { codeChallenge: newVerifier(), codeChallengeMethod: 'plain' }],
      ['no code_challenge_method', { codeChallenge: newVerifier(), codeChallengeMethod: null }],
    ];
    for (const [label, pkce] of cases) {
      const browser = await Browser.open(playwright);
      try {
        const params = defaultParams(newVerifier(), pkce);
        const result = await runAuthorize(browser, authorizeUrl(document, params), params.redirectUri, null);
        expect(result.callback, `${label}: an error redirect to the client; got ${result.last.status}`).not.toBeNull();
        const callback = result.callback as URL;
        expect(callback.searchParams.get('error'), label).toBe('invalid_request');
        expect(callback.searchParams.get('state'), label).toBe(params.state);
        expect(callback.searchParams.get('code'), label).toBeNull();
      } finally {
        await browser.dispose();
      }
    }
  });

  test('an unknown client or redirect URI is never redirected to', contract, async ({ playwright, request }) => {
    const { document } = await getDiscovery(request);
    // R4: before the client and redirect URI are trusted, no redirect at all
    const cases: Array<[string, { clientId?: string; redirectUri?: string }]> = [
      ['unknown client', { clientId: `acc-unknown-${randomToken(6)}` }],
      ['unregistered redirect URI', { redirectUri: `https://acc-${randomToken(6).toLowerCase()}.invalid/callback` }],
    ];
    for (const [label, override] of cases) {
      const browser = await Browser.open(playwright);
      try {
        const params = defaultParams(newVerifier(), override);
        const page = await browser.get(authorizeUrl(document, params));
        expect(page.status, `${label}: ${page.text.slice(0, 200)}`).toBe(400);
        expect(page.location, label).toBeNull();
        if (override.redirectUri !== undefined) {
          expect(decodeEntities(page.text), `${label}: the page does not link the redirect URI`).not.toContain(override.redirectUri);
        }
      } finally {
        await browser.dispose();
      }
    }
  });

  test('a code works once and only with its verifier and redirect URI', contract, async ({ playwright }) => {
    const browser = await Browser.open(playwright);
    try {
      // R7. Each failure uses its own code, so the case does not depend on whether a failed
      // redemption spends the code (Kelta Next keeps it; spec "Token endpoint").
      const wrongVerifier = await codeFlow(browser);
      const verifierAnswer = await redeem(browser.request, wrongVerifier, { code_verifier: newVerifier() });
      expect(verifierAnswer.status, verifierAnswer.text).toBe(400);
      expect(verifierAnswer.json.error).toBe('invalid_grant');

      const wrongRedirect = await codeFlow(browser);
      const other = new URL(env.redirectUri);
      other.pathname = `${other.pathname.replace(/\/+$/, '')}-other`;
      const redirectAnswer = await redeem(browser.request, wrongRedirect, { redirect_uri: other.toString() });
      expect(redirectAnswer.status, redirectAnswer.text).toBe(400);
      expect(redirectAnswer.json.error).toBe('invalid_grant');

      const once = await codeFlow(browser);
      const first = await redeem(browser.request, once);
      expect(first.status, first.text).toBe(200);
      const second = await redeem(browser.request, once);
      expect(second.status, second.text).toBe(400);
      expect(second.json.error).toBe('invalid_grant');
    } finally {
      await browser.dispose();
    }
  });
});
