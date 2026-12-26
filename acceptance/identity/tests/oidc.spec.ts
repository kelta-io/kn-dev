/**
 * P1.09a — Kelta Next's OIDC provider beyond the external contract (spec:
 * kn-dev/specs/p1/09a-identity-core.md, R1–R4, R6, R7, R14–R17, R19, R24, R25, C1–C3, C9–C15,
 * C28, C29, and the session user check).
 *
 * It holds the provider cases that were `@contract` in kn-acceptance (`api/tests/endpoints/
 * oidc.spec.ts` and three sign-in cases of `identity/tests/sign-in.spec.ts`), ported when Kelta
 * Next dropped compatibility with today's Kelta (kn-dev spec ops/acceptance-in-kn-dev §4): they
 * assert Kelta Next's shape only.
 *
 * Kelta Next suite: runs on Kelta Next only, once slice 09a lands; before slice 10 on the test
 * stack (spec §6). Environment: ../support/identity.ts. The cases that create users also wait
 * for the users API (06, 08); the cases that send a token to /api/me, for 06.
 */
import { expect, test } from '@playwright/test';
import { expectNoCode } from '../../support/no-code';
import { wire } from '../../support/wire';
import {
  API_SLICES,
  KN_PHASE,
  Browser,
  UUID_PATTERN,
  WAITS,
  adminForMutation,
  afterPost,
  attr,
  audiences,
  authorizeUrl,
  claimUser,
  codeFlow,
  createUser,
  decodeEntities,
  decodeJwt,
  defaultParams,
  call,
  env,
  eventually,
  forgedTokens,
  formWith,
  getDiscovery,
  getJwks,
  gateOnIdentitySlices,
  getSetting,
  identityOf,
  need,
  newVerifier,
  optional,
  platformForMutation,
  putSetting,
  stored,
  randomToken,
  reach,
  redeem,
  runAuthorize,
  setUserStatus,
  signIn,
  skipUnlessSettingDefined,
  slicesBuilt,
  slugOf,
  tokenRequest,
  userinfo,
  verifiesWith,
} from '../support/identity';

// review 2026-11-01, finding 11: 10 is not in the gate (the test edge stood in for it until it landed)
gateOnIdentitySlices();

/** API_BASE_URL when the cases may also send a token to the tenant API's /api/me (slice 06), else null. */
function meBase(): string | null {
  return slicesBuilt(...API_SLICES.me) ? env.apiBase : null;
}

/** Runs an authorization request that must end in an error redirect; returns its parameters. */
async function errorRedirect(
  browser: Browser,
  extra: ReadonlyArray<readonly [string, string]>,
  overrides: Parameters<typeof defaultParams>[1] = {},
): Promise<URLSearchParams> {
  const { document } = await getDiscovery(browser.request);
  const params = defaultParams(newVerifier(), { ...overrides, extra });
  const result = await runAuthorize(browser, authorizeUrl(document, params), params.redirectUri, null);
  expect(result.callback, `an error redirect; got ${result.last.status}: ${result.last.text.slice(0, 200)}`).not.toBeNull();
  const query = (result.callback as URL).searchParams;
  expect(query.get('code')).toBeNull();
  expect(query.get('state')).toBe(params.state);
  // C10: every authorization response carries iss (RFC 9207)
  expect(query.get('iss')).toBe(env.issuer);
  return query;
}

test.describe('discovery and keys', () => {
  test('discovery advertises exactly what is served', async ({ request }) => {
    const { response, document } = await getDiscovery(request);
    // Slice 09b adds the refresh grant, revocation and end-session (09b X9): its
    // refresh.spec.ts › discovery advertises exactly the 09b additions checks them.
    const with09b = slicesBuilt('09b');
    // R1: the issuer, and the endpoint paths under it (formerly the @contract discovery case)
    expect(document.issuer).toBe(env.issuer);
    expect(document.authorization_endpoint).toBe(`${env.issuer}/oauth2/authorize`);
    expect(document.token_endpoint).toBe(`${env.issuer}/oauth2/token`);
    expect(document.jwks_uri).toBe(`${env.issuer}/oauth2/jwks`);
    expect(document.userinfo_endpoint).toBe(`${env.issuer}/userinfo`);
    expect(document.id_token_signing_alg_values_supported).toEqual(['RS256']);
    expect(document.subject_types_supported).toEqual(['public']);
    // Spec p5/08 C11 adds the `api` scope and the client_credentials grant from Phase 5.
    const withConnectedApps = KN_PHASE >= 5;
    expect(document.scopes_supported).toEqual(withConnectedApps ? ['openid', 'profile', 'email', 'api'] : ['openid', 'profile', 'email']);
    // C9
    const grants = with09b ? ['authorization_code', 'refresh_token'] : ['authorization_code'];
    const withApps = withConnectedApps ? [...grants, 'client_credentials'] : grants;
    // Kn-dev spec p8/03 R14: the device grant, its endpoint and DPoP's one algorithm. Every
    // build since p8/03 serves them, whatever phase's gate runs it.
    expect(document.grant_types_supported).toEqual([...withApps, 'urn:ietf:params:oauth:grant-type:device_code']);
    expect(document.device_authorization_endpoint).toBe(`${env.issuer}/oauth2/device_authorization`);
    expect(document.dpop_signing_alg_values_supported).toEqual(['ES256']);
    expect(document.response_types_supported).toEqual(['code']);
    expect(document.response_modes_supported).toEqual(['query']);
    expect(document.code_challenge_methods_supported).toEqual(['S256']);
    expect(document.token_endpoint_auth_methods_supported).toEqual(
      expect.arrayContaining(['client_secret_basic', 'client_secret_post', 'none']),
    );
    expect(document.request_parameter_supported).toBe(false);
    expect(document.request_uri_parameter_supported).toBe(false);
    expect(document.authorization_response_iss_parameter_supported).toBe(true);
    for (const absent of [
      ...(with09b ? [] : ['revocation_endpoint', 'end_session_endpoint']),
      'introspection_endpoint',
      'registration_endpoint',
    ]) {
      expect(document, absent).not.toHaveProperty(absent);
    }
    expect(response.headers['cache-control'] ?? '').toMatch(/public.*max-age=300|max-age=300.*public/);

    const metadata = await request.get(reach(`${env.issuer}/.well-known/oauth-authorization-server`), { failOnStatusCode: false });
    expect(metadata.status()).toBe(200);
    expect((await metadata.json()).issuer).toBe(env.issuer);
    // C29 (review 2026-11-01, finding 21): RFC 8414's path-inserted URL
    const issuerUrl = new URL(env.issuer);
    const inserted = await request.get(reach(`${issuerUrl.origin}/.well-known/oauth-authorization-server${issuerUrl.pathname}`), {
      failOnStatusCode: false,
      maxRedirects: 0,
    });
    expect(inserted.status()).toBe(200);
    expect((await inserted.json()).issuer).toBe(env.issuer);
  });

  test('the JWKS publishes public keys that verify the tokens', async ({ playwright, request }) => {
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
      const { accessToken, idToken } = await signIn(browser);
      expect(verifiesWith(decodeJwt(idToken), keys), 'ID token signature').toBe(true);
      expect(verifiesWith(decodeJwt(accessToken), keys), 'access token signature').toBe(true);
    } finally {
      await browser.dispose();
    }
  });

  test('another tenant has its own issuer', async ({ request }) => {
    const issuerB = need(optional('TENANT_B_ISSUER'), WAITS.tenantB);
    // C1: same base, own slug
    const { document } = await getDiscovery(request, issuerB);
    expect(document.issuer).toBe(issuerB.replace(/\/+$/, ''));
    expect(document.issuer).not.toBe(env.issuer);
    expect(slugOf(document.issuer)).not.toBe(slugOf(env.issuer));
  });

  test('an unknown tenant has no issuer', async ({ request }) => {
    // spec Topology 1: the edge answers 404 before kn-identity
    const base = env.issuer.replace(/\/[^/]+$/, '');
    const response = await request.get(reach(`${base}/acc-none-${randomToken(4).toLowerCase()}/.well-known/openid-configuration`), {
      failOnStatusCode: false,
      maxRedirects: 0,
    });
    expect(response.status()).toBe(404);
  });
});

test.describe('authorization endpoint', () => {
  test('a callback of another tenant is refused', async ({ playwright, request }) => {
    // R6, C2: the callback's slug must be the issuer's
    const slug = slugOf(env.issuer);
    expect(env.redirectUri, 'OIDC_REDIRECT_URI must be a /<slug>/auth/callback URI of this tenant').toContain(`/${slug}/auth/callback`);
    const other = env.redirectUri.replace(`/${slug}/auth/callback`, `/acc-other-${randomToken(4).toLowerCase()}/auth/callback`);
    const { document } = await getDiscovery(request);
    const browser = await Browser.open(playwright);
    try {
      const page = await browser.get(authorizeUrl(document, defaultParams(newVerifier(), { redirectUri: other })));
      expect(page.status).toBe(400);
      expect(page.location).toBeNull();
      expect(page.text).toContain('<h1>Sign-in error</h1>');
    } finally {
      await browser.dispose();
    }
  });

  test('a missing redirect_uri is a 400 page', async ({ playwright, request }) => {
    // R4 (review 2026-11-01, finding 4): OIDC Core requires redirect_uri; never a redirect
    const { document } = await getDiscovery(request);
    const url = new URL(authorizeUrl(document, defaultParams(newVerifier())));
    url.searchParams.delete('redirect_uri');
    const browser = await Browser.open(playwright);
    try {
      const page = await browser.get(url.toString());
      expect(page.status).toBe(400);
      expect(page.location).toBeNull();
      expect(page.text).toContain('<h1>Sign-in error</h1>');
    } finally {
      await browser.dispose();
    }
  });

  test('an unknown client or redirect URI is never redirected to', async ({ playwright, request }) => {
    // R4: until the client and its redirect URI are trusted, no redirect at all, and the page
    // does not link the URI. The same with a signed-in session (formerly identity/'s @contract
    // "a redirect URI outside the UI's callbacks is refused without a redirect").
    const { document } = await getDiscovery(request);
    const unregistered = `https://acc-${randomToken(6).toLowerCase()}.invalid/callback`;
    const cases: Array<[string, Parameters<typeof defaultParams>[1]]> = [
      ['unknown client', { clientId: `acc-unknown-${randomToken(6)}` }],
      ['unregistered redirect URI', { redirectUri: unregistered }],
    ];
    const browser = await Browser.open(playwright);
    try {
      const refused = async (label: string): Promise<void> => {
        for (const [name, override] of cases) {
          const page = await browser.get(authorizeUrl(document, defaultParams(newVerifier(), override)));
          expect(page.status, `${label}, ${name}: ${page.text.slice(0, 200)}`).toBe(400);
          expect(page.location, `${label}, ${name}`).toBeNull();
          expect(page.text, `${label}, ${name}`).toContain('<h1>Sign-in error</h1>');
          expect(decodeEntities(page.text), `${label}, ${name}: the page does not link the redirect URI`).not.toContain(unregistered);
        }
      };
      await refused('no session');
      await codeFlow(browser);
      await refused('signed in');
    } finally {
      await browser.dispose();
    }
  });

  test('a public client must send an S256 code challenge', async ({ playwright }) => {
    const browser = await Browser.open(playwright);
    try {
      // R3: no challenge, `plain`, and a challenge without a method (RFC 7636's default is plain)
      const cases: Array<[string, Parameters<typeof defaultParams>[1]]> = [
        ['no code_challenge', { codeChallenge: null, codeChallengeMethod: null }],
        ['plain', { codeChallenge: newVerifier(), codeChallengeMethod: 'plain' }],
        ['no code_challenge_method', { codeChallenge: newVerifier(), codeChallengeMethod: null }],
      ];
      for (const [label, pkce] of cases) {
        expect((await errorRedirect(browser, [], pkce)).get('error'), label).toBe('invalid_request');
      }
    } finally {
      await browser.dispose();
    }
  });

  test('request objects, repeated parameters and non-openid scopes are refused', async ({ playwright }) => {
    const browser = await Browser.open(playwright);
    try {
      // C10
      expect((await errorRedirect(browser, [['request', 'eyJhbGciOiJub25lIn0.e30.']])).get('error')).toBe('request_not_supported');
      expect((await errorRedirect(browser, [['request_uri', 'https://example.com/r']])).get('error')).toBe('request_uri_not_supported');
      // a repeated nonce: a repeated state cannot be echoed, so the redirect would carry none
      expect((await errorRedirect(browser, [['nonce', 'second']])).get('error')).toBe('invalid_request');
      expect((await errorRedirect(browser, [['response_mode', 'fragment']])).get('error')).toBe('invalid_request');
      expect((await errorRedirect(browser, [], { scope: 'profile email' })).get('error')).toBe('invalid_scope');
      expect((await errorRedirect(browser, [['claims', '{not json']])).get('error')).toBe('invalid_request');
    } finally {
      await browser.dispose();
    }
  });

  test('oversized parameters are refused', async ({ playwright, request }) => {
    const browser = await Browser.open(playwright);
    try {
      // C10 (review 2026-11-01, findings 4 and 6): seeded identity.authorize.max-parameter-bytes
      // 512, and a code_challenge of exactly 43 base64url characters
      expect((await errorRedirect(browser, [], { nonce: 'n'.repeat(600) })).get('error')).toBe('invalid_request');
      expect((await errorRedirect(browser, [], { codeChallenge: 'abc' })).get('error')).toBe('invalid_request');
      expect((await errorRedirect(browser, [], { codeChallenge: `${'a'.repeat(42)}=` })).get('error')).toBe('invalid_request');
      // step 0: a request over identity.authorize.max-request-bytes (seeded 8192) is a 400 page
      // when a POST's form body carries it
      const { document } = await getDiscovery(request);
      const oversized = authorizeUrl(document, defaultParams(newVerifier(), { extra: [['ui_locales', 'x'.repeat(9000)]] }));
      const posted = await browser.postForm(document.authorization_endpoint, Object.fromEntries(new URL(oversized).searchParams));
      expect(posted.status).toBe(400);
      expect(posted.location).toBeNull();
      // In the query, the edge refuses it first: a target over edge.request.max-target-bytes
      // (4096) is the edge's 414 URI_TOO_LONG (kn-dev spec p1/10 §9, difference 5)
      const page = await browser.get(oversized);
      expect(page.status).toBe(414);
      expect(page.location).toBeNull();
    } finally {
      await browser.dispose();
    }
  });

  test('prompt values are checked and handled', async ({ playwright }) => {
    const browser = await Browser.open(playwright);
    try {
      // C11 (review 2026-11-01, finding 25)
      expect((await errorRedirect(browser, [['prompt', 'none login']])).get('error')).toBe('invalid_request');
      expect((await errorRedirect(browser, [['prompt', 'acc-unknown']])).get('error')).toBe('invalid_request');
      expect((await codeFlow(browser)).sawForm).toBe(true);
      // Signed in: login requires password, select_account chooses an assignment, and consent changes nothing.
      expect((await codeFlow(browser, { extra: [['prompt', 'login']] })).sawForm).toBe(true);
      // P9/02 R11(a): select_account shows the assignment picker even for one live assignment.
      const selecting = defaultParams(newVerifier(), { extra: [['prompt', 'select_account']] });
      const { document } = await getDiscovery(browser.request, browser.issuer);
      const selected = await runAuthorize(
        browser,
        authorizeUrl(document, selecting),
        selecting.redirectUri,
        { username: env.username, password: env.password },
      );
      expect(selected.sawForm).toBe(false);
      expectNoCode(selected.callback, 'the assignment picker still needs a choice');
      expect(/<form\b[^>]*\bid=["']assignment-picker["']/i.test(selected.last.text)).toBe(true);
      const picker = formWith(selected.last, 'org_assignment');
      if (picker === null) throw new Error('assignment picker missing');
      expect(picker.method).toBe('post');
      expect(typeof picker.hidden.assignment_request).toBe('string');
      const choices = [...selected.last.text.matchAll(/<input\b[^>]*>/gi)]
        .map((match) => match[0])
        .filter((tag) => attr(tag, 'name') === 'org_assignment' && attr(tag, 'type') === 'radio' && !/\bdisabled(?:\s|=|>)/i.test(tag));
      const choice = choices[0] === undefined ? null : attr(choices[0], 'value');
      expect(typeof choice).toBe('string');
      expect(String(choice)).toMatch(UUID_PATTERN);
      const form = { ...picker.hidden, org_assignment: String(choice) };
      // The picker inherits P5/09 C8's same-origin form check (P9/02 R12).
      // A request without browser origin evidence is refused without spending the ticket.
      const refused = await browser.postForm(picker.action, form);
      expect(refused.status).toBe(400);
      expect(refused.location).toBeNull();
      const posted = await browser.postForm(picker.action, form, { 'Sec-Fetch-Site': 'same-origin' });
      const assigned = await afterPost(browser, posted, selecting.redirectUri);
      expect(assigned.callback?.searchParams.has('code')).toBe(true);
      expect((await codeFlow(browser, { extra: [['prompt', 'consent']] })).sawForm).toBe(false);
    } finally {
      await browser.dispose();
    }
  });

  test('a deactivated user\'s session gets no code', async ({ playwright, request }) => {
    const api = adminForMutation();
    const user = await createUser(request, api);
    try {
      const password = await claimUser(playwright, request, api, user.id);
      const browser = await Browser.open(playwright);
      try {
        await codeFlow(browser, {}, { username: user.email, password });
        expect((await setUserStatus(request, api, user.id, 'INACTIVE')).status).toBe(200);
        // review 2026-11-01, finding 3: the user check before a session gets a code
        await eventually('the session gets no code', async () => {
          const { document } = await getDiscovery(browser.request);
          const params = defaultParams(newVerifier(), { extra: [['prompt', 'none']] });
          const result = await runAuthorize(browser, authorizeUrl(document, params), params.redirectUri, null);
          return result.callback?.searchParams.get('error') === 'login_required';
        });
      } finally {
        await browser.dispose();
      }
    } finally {
      await setUserStatus(request, api, user.id, 'INACTIVE');
    }
  });

  test('the authorization response carries iss', async ({ playwright }) => {
    const browser = await Browser.open(playwright);
    try {
      const flow = await codeFlow(browser);
      expect(flow.callback.searchParams.get('iss')).toBe(env.issuer);
    } finally {
      await browser.dispose();
    }
  });

  test('prompt=none without a session answers login_required', async ({ playwright }) => {
    const browser = await Browser.open(playwright);
    try {
      // C11
      expect((await errorRedirect(browser, [['prompt', 'none']])).get('error')).toBe('login_required');
    } finally {
      await browser.dispose();
    }
  });

  test('a signed-in browser gets a code at once, and max_age=0 asks again', async ({ playwright }) => {
    const browser = await Browser.open(playwright);
    try {
      const first = await codeFlow(browser);
      expect(first.sawForm).toBe(true);
      // the session (spec Sessions) answers without the form
      const again = await codeFlow(browser);
      expect(again.sawForm).toBe(false);
      const fresh = await codeFlow(browser, { extra: [['max_age', '0']] });
      expect(fresh.sawForm, 'max_age=0 counts as prompt=login').toBe(true);
    } finally {
      await browser.dispose();
    }
  });
});

test.describe('tokens and userinfo', () => {
  test('authorization code with PKCE yields signed tokens', async ({ playwright }) => {
    const browser = await Browser.open(playwright);
    try {
      // R25: an unauthenticated request shows the sign-in form, then continues to the code
      const flow = await codeFlow(browser);
      expect(flow.sawForm, 'the password form was shown').toBe(true);
      // R2: state comes back unchanged
      expect(flow.callback.searchParams.get('state')).toBe(flow.params.state);

      const response = await redeem(browser.request, flow);
      // R14: the token answer
      expect(response.status, `token request: ${response.text.slice(0, 300)}`).toBe(200);
      expect(String(response.json.token_type).toLowerCase()).toBe('bearer');
      expect(typeof response.json.access_token).toBe('string');
      expect(typeof response.json.id_token).toBe('string');
      expect(Number(response.json.expires_in)).toBeGreaterThan(0);

      const id = decodeJwt(String(response.json.id_token));
      expect(id.header.alg).toBe('RS256');
      expect(id.claims.iss).toBe(env.issuer);
      expect(audiences(id.claims)).toContain(env.clientId);
      expect(id.claims.nonce).toBe(flow.params.nonce);
      expect(Number(id.claims.exp)).toBeGreaterThan(Number(id.claims.iat));

      const access = decodeJwt(String(response.json.access_token));
      expect(access.header.alg).toBe('RS256');
      expect(access.claims.iss).toBe(env.issuer);
      expect(access.claims.sub).toBe(id.claims.sub);
    } finally {
      await browser.dispose();
    }
  });

  test('the access token carries the tenant and the user\'s email', async ({ playwright }) => {
    const browser = await Browser.open(playwright);
    try {
      const { accessToken } = await signIn(browser);
      const claims = decodeJwt(accessToken).claims;
      // R16
      expect(String(claims.email).toLowerCase()).toBe(env.username.toLowerCase());
      expect(claims.preferred_username).toBe(claims.email);
      expect(String(claims.tenant_id)).toMatch(UUID_PATTERN);
      expect(typeof claims.profile_id).toBe('string');
      expect(typeof claims.profile_name).toBe('string');
      expect(typeof claims.user_type).toBe('string');
      expect(claims.auth_method).toBe('internal');
      // The tenant is the issuer's: its session cookie is named for the same tenant id (spec Q18)
      const cookie = await browser.sessionCookie();
      expect(cookie, "the tenant's session cookie").not.toBeNull();
      expect(cookie?.name.endsWith(`-${String(claims.tenant_id)}`), cookie?.name).toBe(true);
    } finally {
      await browser.dispose();
    }
  });

  test('userinfo answers the signed-in user on GET and POST', async ({ playwright, request }) => {
    const browser = await Browser.open(playwright);
    try {
      const { accessToken, idToken } = await signIn(browser);
      const sub = decodeJwt(idToken).claims.sub;
      // R19: GET and POST, the bearer token in the header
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

  test('sub is the user id in every token', async ({ playwright, request }) => {
    const browser = await Browser.open(playwright);
    try {
      const { accessToken, idToken } = await signIn(browser);
      // C3, P2
      const sub = decodeJwt(idToken).claims.sub;
      expect(String(sub)).toMatch(UUID_PATTERN);
      expect(decodeJwt(accessToken).claims.sub).toBe(sub);
      expect((await userinfo(request, accessToken)).json.sub).toBe(sub);
      if (meBase() !== null) {
        // the tenant API takes the token as the same user, with the token's profile (formerly
        // identity/'s @contract "a password sign-in returns a code whose tokens the gateway accepts")
        const identity = await identityOf(request, accessToken);
        expect(identity.id).toBe(wire('usr', String(sub)));
        const profile = decodeJwt(accessToken).claims.profile_id;
        expect(String(profile)).toMatch(UUID_PATTERN);
        expect(identity.profileId).toBe(wire('prf', String(profile)));
      }
    } finally {
      await browser.dispose();
    }
  });

  test('the access token header is typ at+jwt and its scope keeps today\'s shape', async ({ playwright }) => {
    const browser = await Browser.open(playwright);
    try {
      const { accessToken, idToken } = await signIn(browser);
      const access = decodeJwt(accessToken);
      // spec Tokens, C28, Q12 as amended (review 2026-11-01, finding 1): the access token's
      // header is {kid, alg, typ: at+jwt}, the ID token's {kid, alg}; scope a JSON array.
      // (spec 10 review 2026-11-01, C34) The access token's aud is no longer the client: see
      // `the access token's aud is the tenant API and it carries client_id`.
      expect(Object.keys(access.header).sort()).toEqual(['alg', 'kid', 'typ']);
      expect(access.header.typ).toBe('at+jwt');
      expect(Object.keys(decodeJwt(idToken).header).sort()).toEqual(['alg', 'kid']);
      expect(access.claims.scope).toEqual(expect.arrayContaining(['openid', 'profile', 'email']));
      expect(typeof access.claims.jti).toBe('string');
      const id = decodeJwt(idToken);
      expect(id.claims.azp).toBe(env.clientId);
      expect(typeof id.claims.auth_time).toBe('number');
      expect(typeof id.claims.at_hash).toBe('string');
      // C24: sid is a public id, not the cookie value
      const cookie = await browser.sessionCookie();
      expect(typeof id.claims.sid).toBe('string');
      expect(cookie === null || !cookie.value.includes(String(id.claims.sid))).toBe(true);
    } finally {
      await browser.dispose();
    }
  });

  test('the access token\'s aud is the tenant API and it carries client_id', async ({ playwright }) => {
    // spec C34, Q12 (spec 10 review 2026-11-01, its finding 12): RFC 9068 §2.2, §3. OIDC_CLIENT_ID
    // is the seeded SPA or CLI client, both with `apiAccess` true, so `aud` is `I/api`; the ID
    // token's `aud` stays the client. The lifetime is at most one day (spec 10 check 8a).
    const browser = await Browser.open(playwright);
    try {
      const { accessToken, idToken } = await signIn(browser);
      const access = decodeJwt(accessToken);
      expect(audiences(access.claims)).toEqual([`${env.issuer}/api`]);
      expect(access.claims.client_id).toBe(env.clientId);
      expect(Number(access.claims.exp) - Number(access.claims.iat)).toBeLessThanOrEqual(86_400);
      expect(audiences(decodeJwt(idToken).claims)).toEqual([env.clientId]);
    } finally {
      await browser.dispose();
    }
  });

  test('the SPA\'s ID token keeps today\'s claims', async ({ playwright }) => {
    const clientId = need(optional('OIDC_SPA_CLIENT_ID'), WAITS.spa);
    const redirectUri = need(optional('OIDC_SPA_REDIRECT_URI'), WAITS.spa);
    const browser = await Browser.open(playwright);
    try {
      // R17, C12: the SPA client's idTokenClaims list. (spec 11 review 2026-11-01) Once 09b lands
      // the SPA is a refresh-cookie client, whose token requests need a listed Origin, as a
      // browser's fetch sends (spec 09b Refresh cookie); the header changes nothing before that.
      const flow = await codeFlow(browser, { clientId, redirectUri, scope: 'openid' });
      const origin = optional('OIDC_SPA_ORIGIN') ?? new URL(redirectUri).origin;
      const response = await redeem(browser.request, flow, {}, browser.issuer, { Origin: origin });
      expect(response.status, response.text.slice(0, 300)).toBe(200);
      const claims = decodeJwt(String(response.json.id_token)).claims;
      for (const name of ['email', 'name', 'preferred_username', 'tenant_id', 'profile_id', 'user_type', 'profile_name']) {
        expect(claims, name).toHaveProperty(name);
      }
    } finally {
      await browser.dispose();
    }
  });

  test('a client without extra claims gets only the scope\'s claims', async ({ playwright }) => {
    test.skip(optional('OIDC_SPA_CLIENT_ID') === env.clientId, 'OIDC_CLIENT_ID is the SPA client, which lists extra claims');
    const browser = await Browser.open(playwright);
    try {
      // C12: scope openid alone carries no profile or email claim
      const { idToken } = await signIn(browser, { scope: 'openid' });
      const claims = decodeJwt(idToken).claims;
      for (const name of ['email', 'name', 'preferred_username', 'tenant_id', 'profile_id']) {
        expect(claims, name).not.toHaveProperty(name);
      }
    } finally {
      await browser.dispose();
    }
  });

  test('token and userinfo answers are not cached', async ({ playwright, request }) => {
    const browser = await Browser.open(playwright);
    try {
      const { accessToken, response } = await signIn(browser);
      // R14
      expect(response.headers['cache-control'] ?? '').toContain('no-store');
      expect(response.headers.pragma ?? '').toContain('no-cache');
      const answer = await userinfo(request, accessToken);
      expect(answer.headers['cache-control'] ?? '').toContain('no-store');
    } finally {
      await browser.dispose();
    }
  });

  test('a failed redemption keeps the code', async ({ playwright }) => {
    const browser = await Browser.open(playwright);
    try {
      // spec Token endpoint: any failure answers invalid_grant and the code stays unused
      const flow = await codeFlow(browser);
      const wrong = await redeem(browser.request, flow, { code_verifier: newVerifier() });
      expect(wrong.json.error).toBe('invalid_grant');
      // R7: a code is bound to its redirect URI (formerly the @contract "a code works once and
      // only with its verifier and redirect URI"; once is `reusing a code revokes its tokens`)
      const other = new URL(flow.params.redirectUri);
      other.pathname = `${other.pathname.replace(/\/+$/, '')}-other`;
      const wrongRedirect = await redeem(browser.request, flow, { redirect_uri: other.toString() });
      expect(wrongRedirect.status, wrongRedirect.text).toBe(400);
      expect(wrongRedirect.json.error).toBe('invalid_grant');
      // ...and to its verifier: without one there are no tokens (formerly identity/'s
      // @contract "the code is refused without its PKCE verifier")
      const missing = await tokenRequest(browser.request, {
        grant_type: 'authorization_code',
        code: flow.code,
        redirect_uri: flow.params.redirectUri,
        client_id: flow.params.clientId,
      });
      expect(missing.status, missing.text).toBe(400);
      expect(missing.json.access_token).toBeUndefined();
      const right = await redeem(browser.request, flow);
      expect(right.status, right.text).toBe(200);
    } finally {
      await browser.dispose();
    }
  });

  test('reusing a code revokes its tokens at userinfo', async ({ playwright, request }) => {
    const browser = await Browser.open(playwright);
    try {
      // C13
      const flow = await codeFlow(browser);
      const first = await redeem(browser.request, flow);
      expect(first.status).toBe(200);
      const accessToken = String(first.json.access_token);
      expect((await userinfo(request, accessToken)).status).toBe(200);
      const reuse = await redeem(browser.request, flow);
      expect(reuse.json.error).toBe('invalid_grant');
      const after = await userinfo(request, accessToken);
      expect(after.status).toBe(401);
      expect(after.headers['www-authenticate'] ?? '').toContain('invalid_token');
    } finally {
      await browser.dispose();
    }
  });

  test('an ID token is not a bearer token', async ({ playwright, request }) => {
    const browser = await Browser.open(playwright);
    try {
      // C28 (review 2026-11-01, finding 1): same key and iss, but no typ at+jwt; (spec 10 review
      // 2026-11-01, C34) and its aud is the client, not the tenant API
      const { idToken } = await signIn(browser);
      const answer = await userinfo(request, idToken);
      expect(answer.status).toBe(401);
      expect(answer.headers['www-authenticate'] ?? '').toContain('invalid_token');
      const base = meBase();
      if (base !== null) {
        const api = await call(request, { label: 'id token', base, token: idToken }, 'GET', '/api/me');
        expect(api.status).toBe(401);
      }
    } finally {
      await browser.dispose();
    }
  });

  test('alg none, HS256 and an unknown kid are refused at userinfo', async ({ playwright, request }) => {
    const browser = await Browser.open(playwright);
    try {
      // C28 (review 2026-11-01, finding 1): bearer verification
      const { accessToken } = await signIn(browser);
      expect((await userinfo(request, accessToken)).status).toBe(200);
      const base = meBase();
      for (const [label, forged] of Object.entries(forgedTokens(accessToken, await getJwks(request)))) {
        expect((await userinfo(request, forged)).status, label).toBe(401);
        if (base !== null) {
          const api = await call(request, { label, base, token: forged }, 'GET', '/api/me');
          expect(api.status, label).toBe(401);
        }
      }
    } finally {
      await browser.dispose();
    }
  });

  test('userinfo refuses a token in the query string', async ({ playwright, request }) => {
    const browser = await Browser.open(playwright);
    try {
      // R19 (review 2026-11-01, finding 25): a query token is ignored, as if none were sent
      const { accessToken } = await signIn(browser);
      const { document } = await getDiscovery(request);
      const url = new URL(document.userinfo_endpoint);
      url.searchParams.set('access_token', accessToken);
      const response = await request.get(reach(url.toString()), { failOnStatusCode: false, maxRedirects: 0 });
      expect(response.status()).toBe(401);
    } finally {
      await browser.dispose();
    }
  });

  test('another tenant\'s token is refused at userinfo', async ({ playwright, request }) => {
    const issuerB = need(optional('TENANT_B_ISSUER'), WAITS.tenantB);
    const username = need(optional('TENANT_B_USERNAME'), WAITS.tenantB);
    const password = need(optional('TENANT_B_PASSWORD'), WAITS.tenantB);
    const redirectUri = need(optional('TENANT_B_REDIRECT_URI'), WAITS.tenantB);
    const browser = await Browser.open(playwright, issuerB.replace(/\/+$/, ''));
    try {
      // C1: a token of tenant B never verifies at tenant A's issuer
      const { accessToken } = await signIn(browser, { redirectUri }, { username, password });
      expect(decodeJwt(accessToken).claims.iss).toBe(issuerB.replace(/\/+$/, ''));
      expect((await userinfo(request, accessToken)).status).toBe(401);
    } finally {
      await browser.dispose();
    }
  });

  test('userinfo refuses a deactivated user\'s token', async ({ playwright, request }) => {
    const api = adminForMutation();
    const user = await createUser(request, api);
    try {
      const password = await claimUser(playwright, request, api, user.id);
      const browser = await Browser.open(playwright);
      try {
        const { accessToken } = await signIn(browser, {}, { username: user.email, password });
        expect((await userinfo(request, accessToken)).status).toBe(200);
        expect((await setUserStatus(request, api, user.id, 'INACTIVE')).status).toBe(200);
        // C14: the lookup answers 404 for a user who is not ACTIVE
        await eventually('userinfo refuses the token', async () => (await userinfo(request, accessToken)).status === 401);
      } finally {
        await browser.dispose();
      }
    } finally {
      await setUserStatus(request, api, user.id, 'INACTIVE');
    }
  });
});

test.describe('CORS and clients', () => {
  test('CORS answers only the configured origins', async ({ request }) => {
    const origin = need(optional('CORS_ALLOWED_ORIGIN'), WAITS.cors);
    // R24
    const allowed = await getDiscovery(request, env.issuer, { Origin: origin });
    expect(allowed.response.headers['access-control-allow-origin']).toBe(origin);
    expect(allowed.response.headers['access-control-allow-credentials']).toBeUndefined();
    // review 2026-11-01, finding 25: a disallowed origin gets no CORS header at all
    const refused = await getDiscovery(request, env.issuer, { Origin: `https://acc-${randomToken(4).toLowerCase()}.invalid` });
    for (const name of Object.keys(refused.response.headers)) {
      expect(name.startsWith('access-control-'), name).toBe(false);
    }

    // the token request is a form post, which needs no preflight: the answer itself carries
    // the header, even an error (spec 09a, Endpoints; the credentials header is 09b's)
    const token = await tokenRequest(request, { grant_type: 'authorization_code', code: randomToken(32), client_id: env.clientId }, env.issuer, { Origin: origin });
    expect(token.status).toBe(400);
    expect(token.headers['access-control-allow-origin']).toBe(origin);
  });

  test('a userinfo call with a bearer token passes the CORS preflight', async ({ request }) => {
    const origin = need(optional('CORS_ALLOWED_ORIGIN'), WAITS.cors);
    // R24: the Authorization header makes a browser preflight the call
    const { document } = await getDiscovery(request);
    const preflight = await request.fetch(reach(document.userinfo_endpoint), {
      method: 'OPTIONS',
      headers: { Origin: origin, 'Access-Control-Request-Method': 'GET', 'Access-Control-Request-Headers': 'authorization' },
      failOnStatusCode: false,
    });
    expect(preflight.status()).toBeLessThan(300);
    expect(preflight.headers()['access-control-allow-origin']).toBe(origin);
    expect((preflight.headers()['access-control-allow-headers'] ?? '').toLowerCase()).toContain('authorization');
  });

  test('a client added to the setting works without a restart', async ({ playwright, request }) => {
    const api = platformForMutation(...API_SLICES.settings);
    await skipUnlessSettingDefined(request, api, 'identity.clients');
    // C15, Q1: clients are the platform setting identity.clients
    const before = await getSetting(request, api, 'identity.clients');
    expect(Array.isArray(before), JSON.stringify(before)).toBe(true);
    const clientId = `acc-p109a-${randomToken(6).toLowerCase()}`;
    const added = [
      ...(before as unknown[]),
      {
        clientId,
        name: 'Acceptance client',
        type: 'public',
        redirectRule: 'loopback-tenant-callback',
        redirectUris: [],
        scopes: ['openid', 'profile', 'email'],
        requirePkce: true,
        accessTokenTtlSeconds: 300,
        idTokenTtlSeconds: 300,
        idTokenClaims: [],
      },
    ];
    const redirectUri = `http://127.0.0.1:53999/${slugOf(env.issuer)}/auth/callback`;
    try {
      expect(stored(await putSetting(request, api, 'identity.clients', 'platform', added))).toBe(true);
      const browser = await Browser.open(playwright);
      try {
        await eventually('the new client is accepted', async () => {
          const { document } = await getDiscovery(browser.request);
          const page = await browser.get(authorizeUrl(document, defaultParams(newVerifier(), { clientId, redirectUri })));
          return page.status !== 400;
        });
        const { accessToken } = await signIn(browser, { clientId, redirectUri });
        // C34 (spec 10 review 2026-11-01): a client without apiAccess gets the userinfo audience
        const claims = decodeJwt(accessToken).claims;
        expect(audiences(claims)).toEqual([`${env.issuer}/userinfo`]);
        expect(claims.client_id).toBe(clientId);
      } finally {
        await browser.dispose();
      }
    } finally {
      await putSetting(request, api, 'identity.clients', 'platform', before);
    }
  });

  test('a redirect URI with a fragment, userinfo or wildcard is refused by the setting', async ({ request }) => {
    const api = platformForMutation(...API_SLICES.settings);
    await skipUnlessSettingDefined(request, api, 'identity.clients');
    // C15 (review 2026-11-01, finding 20): the validator hook
    const before = await getSetting(request, api, 'identity.clients');
    for (const uri of ['https://example.com/cb#x', 'https://user@example.com/cb', 'https://*.example.com/cb', 'http://example.com/cb', '/cb']) {
      const bad = [
        ...(before as unknown[]),
        { clientId: `acc-p109a-${randomToken(6).toLowerCase()}`, name: 'Bad', type: 'public', redirectRule: 'exact', redirectUris: [uri], scopes: ['openid'], requirePkce: true, accessTokenTtlSeconds: 300, idTokenTtlSeconds: 300, idTokenClaims: [] },
      ];
      const result = await putSetting(request, api, 'identity.clients', 'platform', bad);
      expect(result.status, `${uri}: ${JSON.stringify(result.body)}`).toBe(400);
    }
    expect(await getSetting(request, api, 'identity.clients')).toEqual(before);
  });

  test('a public client without PKCE is refused by the setting', async ({ request }) => {
    const api = platformForMutation(...API_SLICES.settings);
    await skipUnlessSettingDefined(request, api, 'identity.clients');
    const before = await getSetting(request, api, 'identity.clients');
    const bad = [
      ...(before as unknown[]),
      { clientId: `acc-p109a-${randomToken(6).toLowerCase()}`, name: 'Bad', type: 'public', redirectRule: 'exact', redirectUris: ['https://example.com/cb'], scopes: ['openid'], requirePkce: false, accessTokenTtlSeconds: 300, idTokenTtlSeconds: 300, idTokenClaims: [] },
    ];
    const result = await putSetting(request, api, 'identity.clients', 'platform', bad);
    expect(result.status, JSON.stringify(result.body)).toBe(400);
    const after = await getSetting(request, api, 'identity.clients');
    expect(after).toEqual(before);
  });
});
