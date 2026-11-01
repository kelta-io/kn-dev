/**
 * P1.09a — Kelta Next's OIDC provider beyond the external contract (spec:
 * kn-dev/specs/p1/09a-identity-core.md, R6, R14, R17, R24, C1–C3, C9–C15).
 *
 * Kelta Next suite: runs on Kelta Next only, once slices 09a and 10 land. Status: not yet run.
 * Environment: support.ts.
 */
import { expect, test } from '@playwright/test';
import {
  ALLOW_MUTATION,
  Browser,
  UUID_PATTERN,
  WAITS,
  admin,
  audiences,
  authorizeUrl,
  claimUser,
  codeFlow,
  createUser,
  decodeJwt,
  defaultParams,
  env,
  eventually,
  getDiscovery,
  getSetting,
  identityOf,
  need,
  newVerifier,
  optional,
  platform,
  putSetting,
  randomToken,
  reach,
  redeem,
  runAuthorize,
  runsWhen,
  setUserStatus,
  signIn,
  slicesBuilt,
  slugOf,
  userinfo,
} from '../../support';

test.beforeEach(() => {
  test.skip(!slicesBuilt('09a', '10'), runsWhen('09a', '10'));
});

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
    // C9
    expect(document.grant_types_supported).toEqual(['authorization_code']);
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
      'revocation_endpoint',
      'introspection_endpoint',
      'end_session_endpoint',
      'device_authorization_endpoint',
      'registration_endpoint',
    ]) {
      expect(document, absent).not.toHaveProperty(absent);
    }
    expect(response.headers['cache-control'] ?? '').toMatch(/public.*max-age=300|max-age=300.*public/);

    const metadata = await request.get(reach(`${env.issuer}/.well-known/oauth-authorization-server`), { failOnStatusCode: false });
    expect(metadata.status()).toBe(200);
    expect((await metadata.json()).issuer).toBe(env.issuer);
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
      expect(page.title).toBe('Sign-in error');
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
      expect((await errorRedirect(browser, [['state', 'second']])).get('error')).toBe('invalid_request');
      expect((await errorRedirect(browser, [['response_mode', 'fragment']])).get('error')).toBe('invalid_request');
      expect((await errorRedirect(browser, [], { scope: 'profile email' })).get('error')).toBe('invalid_scope');
      expect((await errorRedirect(browser, [['claims', '{not json']])).get('error')).toBe('invalid_request');
    } finally {
      await browser.dispose();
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
  test('sub is the user id in every token', async ({ playwright, request }) => {
    const browser = await Browser.open(playwright);
    try {
      const { accessToken, idToken } = await signIn(browser);
      // C3, P2
      const sub = decodeJwt(idToken).claims.sub;
      expect(String(sub)).toMatch(UUID_PATTERN);
      expect(decodeJwt(accessToken).claims.sub).toBe(sub);
      expect((await userinfo(request, accessToken)).json.sub).toBe(sub);
      if (env.apiBase !== null) {
        expect((await identityOf(request, accessToken)).userId).toBe(sub);
      }
    } finally {
      await browser.dispose();
    }
  });

  test('the access token keeps today\'s header and scope shape', async ({ playwright }) => {
    const browser = await Browser.open(playwright);
    try {
      const { accessToken, idToken } = await signIn(browser);
      const access = decodeJwt(accessToken);
      // spec Tokens, Q12: {kid, alg} only, scope a JSON array, aud the client
      expect(Object.keys(access.header).sort()).toEqual(['alg', 'kid']);
      expect(access.claims.scope).toEqual(expect.arrayContaining(['openid', 'profile', 'email']));
      expect(audiences(access.claims)).toEqual([env.clientId]);
      expect(typeof access.claims.jti).toBe('string');
      const id = decodeJwt(idToken);
      expect(id.claims.azp).toBe(env.clientId);
      expect(typeof id.claims.auth_time).toBe('number');
      expect(typeof id.claims.at_hash).toBe('string');
      // C24: sid is a public id, not the cookie value
      const cookie = await browser.cookie('kelta_auth_session');
      expect(typeof id.claims.sid).toBe('string');
      expect(cookie === null || !cookie.includes(String(id.claims.sid))).toBe(true);
    } finally {
      await browser.dispose();
    }
  });

  test('the SPA\'s ID token keeps today\'s claims', async ({ playwright }) => {
    const clientId = need(optional('OIDC_SPA_CLIENT_ID'), WAITS.spa);
    const redirectUri = need(optional('OIDC_SPA_REDIRECT_URI'), WAITS.spa);
    const browser = await Browser.open(playwright);
    try {
      // R17, C12: the SPA client's idTokenClaims list
      const { idToken } = await signIn(browser, { clientId, redirectUri, scope: 'openid' });
      const claims = decodeJwt(idToken).claims;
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
    const api = need(admin, WAITS.admin);
    test.skip(!ALLOW_MUTATION, WAITS.mutation);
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
    const refused = await getDiscovery(request, env.issuer, { Origin: `https://acc-${randomToken(4).toLowerCase()}.invalid` });
    expect(refused.response.headers['access-control-allow-origin']).toBeUndefined();

    const { document } = allowed;
    const preflight = await request.fetch(reach(document.token_endpoint), {
      method: 'OPTIONS',
      headers: { Origin: origin, 'Access-Control-Request-Method': 'POST', 'Access-Control-Request-Headers': 'content-type' },
      failOnStatusCode: false,
    });
    expect(preflight.status()).toBeLessThan(300);
    expect(preflight.headers()['access-control-allow-origin']).toBe(origin);
  });

  test('a client added to the setting works without a restart', async ({ playwright, request }) => {
    const api = need(platform, WAITS.platform);
    test.skip(!ALLOW_MUTATION, WAITS.mutation);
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
      expect((await putSetting(request, api, 'identity.clients', 'platform', added)).status).toBe(200);
      const browser = await Browser.open(playwright);
      try {
        await eventually('the new client is accepted', async () => {
          const { document } = await getDiscovery(browser.request);
          const page = await browser.get(authorizeUrl(document, defaultParams(newVerifier(), { clientId, redirectUri })));
          return page.status !== 400;
        });
        const { accessToken } = await signIn(browser, { clientId, redirectUri });
        expect(audiences(decodeJwt(accessToken).claims)).toEqual([clientId]);
      } finally {
        await browser.dispose();
      }
    } finally {
      await putSetting(request, api, 'identity.clients', 'platform', before);
    }
  });

  test('a public client without PKCE is refused by the setting', async ({ request }) => {
    const api = need(platform, WAITS.platform);
    test.skip(!ALLOW_MUTATION, WAITS.mutation);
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
