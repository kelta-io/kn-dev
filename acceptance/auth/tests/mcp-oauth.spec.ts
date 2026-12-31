/**
 * P8.07 MCP OAuth discovery: URL clients (client ID metadata documents), `resource` at authorize
 * and token, the consent page for a resource, and the resource token (kn-dev
 * specs/p8/07-mcp-oauth-discovery.md §6).
 *
 * Kelta Next only. Black-box through the edge: tenant A's issuer metadata, its code flow with a URL
 * client whose document the client document host `client-docs.test` publishes
 * (compose/overlays/p8.test.yaml), the token endpoint, kn-mcp's endpoint (the resource), the user's
 * `I/app-consents`, and the tenant settings `identity.client-metadata-documents.*`. One worker runs
 * the file in order (playwright.config.ts). `beforeAll` installs kn-mcp, or upgrades an older
 * install, to the version whose route sets `oauthResource` (1.6.0, spec C18). Each case takes its
 * own URL client (support/mcp-oauth.ts `familyClient`), and `afterEach` withdraws the admin's
 * consents of the clients it used.
 */
import { expect, test } from '@playwright/test';
import {
  api,
  audiences,
  decodeJwt,
  env,
  isRecord,
  mintPat,
  needMutation,
  newVerifier,
  reach,
  resourceOf,
  show,
  until,
  userinfoStatus,
  type Resource,
} from '../support/issuer';
import { adminForMutation, withTenantSettings } from '../support/auth';
import { clientIdOf, deleteApp, REDIRECT_URI } from '../support/connected-apps';
import { consentApp, tokensFor, withdraw } from '../support/consent';
import { realtimeHandshake } from '../support/delegation';
import {
  ADMIN_ADDRESS_VERSION,
  CALLBACK,
  CLIENT_NAME,
  DOCS,
  SUBDOMAIN_CALLBACK,
  authorizeUrl,
  callbackError,
  cimdSupported,
  codeOf,
  ensureMcpFlagged,
  expectErrorPage,
  familyClient,
  fixtureClient,
  forgetClients,
  issuerMetadataUrls,
  jar,
  loopbackClient,
  mcpEndpoint,
  mcpPing,
  mcpResource,
  mcpStatusSoon,
  redeem,
  refresh,
  setMcpEnabled,
  signInUrlClient,
  unknownResource,
  urlAuthorize,
  urlConsent,
  withoutMcpUser,
} from '../support/mcp-oauth';
import { forSlice } from '../support/slices';
import { storedId } from '../../support/wire';

const ENABLED = 'identity.client-metadata-documents.enabled';
const ALLOWED_HOSTS = 'identity.client-metadata-documents.allowed-hosts';

/** Connected apps a case made; `afterEach` deletes them. */
const apps: Resource[] = [];

test.describe('P8.07 MCP OAuth', forSlice('p8/07'), () => {
  let installId = '';
  let resource = '';

  test.beforeAll(async ({ request }) => {
    needMutation();
    installId = await ensureMcpFlagged(request);
    resource = await mcpResource(request);
  });

  test.beforeEach(() => needMutation());

  test.afterEach(async ({ request }) => {
    await forgetClients(request);
    while (apps.length > 0) await deleteApp(request, apps.pop() ?? null);
  });

  // -------------------------------------------------------------------------------------------
  // Discovery and the URL client's sign-in (C7, C9)
  // -------------------------------------------------------------------------------------------

  test('the issuer metadata says client ID metadata documents are supported, and false when the tenant turns them off', async ({ request, playwright }) => {
    const urls = issuerMetadataUrls();
    for (const url of urls) expect(await cimdSupported(request, url), url).toBe(true);
    await withTenantSettings(request, adminForMutation(), { [ENABLED]: false }, async () => {
      for (const url of urls) {
        const deadline = Date.now() + 15_000;
        let value = await cimdSupported(request, url);
        while (value !== false && Date.now() < deadline) {
          await new Promise((resolve) => setTimeout(resolve, 500));
          value = await cimdSupported(request, url);
        }
        expect(value, url).toBe(false);
      }
      const refused = await urlAuthorize(playwright, { clientId: familyClient(), redirectUri: CALLBACK, resources: [resource] });
      expectErrorPage(refused, 'a URL client while the tenant has them off');
    });
  });

  test('a URL client signs in with PKCE and resource and gets a resource token', async ({ request, playwright }) => {
    const withoutPkce = await urlAuthorize(playwright, { clientId: familyClient(), redirectUri: CALLBACK, resources: [resource], verifier: null });
    expectErrorPage(withoutPkce, 'a URL client without PKCE');

    const tokens = await signInUrlClient(request, playwright);
    expect(tokens.outcome.consentPage !== null, 'a URL client always asks for consent').toBe(true);
    const callback = tokens.outcome.callback as URL;
    expect(callback.searchParams.get('state')).not.toBeNull();
    expect(callback.searchParams.get('iss')).toBe(env.issuer);
    expect(tokens.answer.json.id_token, 'no ID token: a resource token has no openid scope').toBeUndefined();
    expect(typeof tokens.answer.json.refresh_token).toBe('string');

    const { header, claims } = decodeJwt(tokens.access);
    expect(header.typ).toBe('at+jwt');
    expect(audiences(claims)).toEqual([resource]);
    expect(claims.scope).toEqual([]);
    expect(claims.auth_method).toBe('app');
    expect(claims.client_id).toBe(tokens.clientId);
    expect(claims.email).toBeUndefined();
    const me = await api(request, env.adminToken, 'GET', '/api/me');
    expect(me.status, show(me)).toBe(200);
    // A token's `sub` is the stored user id; the API answers its wire form (spec p10/09).
    expect(claims.sub).toBe(storedId('usr', resourceOf(me).id));

    expect((await mcpPing(request, tokens.access)).status, 'the token reaches its resource').toBe(200);
  });

  // Amendment 2026-12-02 (C8, C17): no URL-client budget is seeded, so a URL client's authorize is
  // an unlimited path, which spec p2/18 never sends to the rate admission authority. This stack
  // runs one (compose/overlays/p2.yaml); the case shows the path never reaches it: no rate headers, and
  // well past the 30-a-minute rule an operator may add, neither `429` nor `503`. Staging, which
  // runs no authority, answered `503 RATE_LIMIT_UNAVAILABLE` here while the rule was seeded.
  test('a URL client signs in on a stack with no rate admission authority', async ({ request, playwright }) => {
    const clientId = familyClient();
    const context = await jar(playwright);
    try {
      for (let i = 0; i < 40; i++) {
        const url = reach(await authorizeUrl(context, { clientId, redirectUri: CALLBACK, resources: [resource] }, newVerifier()), env.issuer);
        const answer = await context.get(url, { headers: { Accept: 'text/html' }, maxRedirects: 0, failOnStatusCode: false });
        expect([429, 503], `authorize ${i}: not rate limited (${answer.status()})`).not.toContain(answer.status());
        expect(answer.status(), `authorize ${i}`).toBeLessThan(500);
        expect(answer.headers()['x-ratelimit-limit'], `authorize ${i}: an unlimited path reports no limit`).toBeUndefined();
      }
    } finally {
      await context.dispose();
    }
    const tokens = await signInUrlClient(request, playwright, { clientId });
    expect((await mcpPing(request, tokens.access)).status, 'the token reaches its resource').toBe(200);
  });

  // -------------------------------------------------------------------------------------------
  // The resource audience (C5)
  // -------------------------------------------------------------------------------------------

  test('a resource token is refused on the API, the realtime socket and userinfo', async ({ request, playwright }) => {
    const tokens = await signInUrlClient(request, playwright);
    const me = await api(request, tokens.access, 'GET', '/api/me');
    expect(me.status, show(me)).toBe(401);
    expect(await realtimeHandshake(env.apiBase, tokens.access)).toBe(401);
    expect(await userinfoStatus(request, env.issuer, tokens.access)).toBe(401);
  });

  test("a connected app's API token is 403 on the MCP endpoint and still reaches a non-acting module route", async ({ request, playwright }) => {
    const app = await consentApp(request);
    apps.push(app);
    const tokens = await tokensFor(request, playwright, app, 'openid api');
    const answer = await mcpPing(request, tokens.access);
    expect(answer.status, answer.text.slice(0, 300)).toBe(403);
    // kn-observability's request log: a `required`, non-acting module route (spec p5/08 C17 kept).
    const other = await api(request, tokens.access, 'GET', '/modules/kn-observability/requests');
    expect([401, 403], show(other)).not.toContain(other.status);
  });

  // -------------------------------------------------------------------------------------------
  // The authorization request (C8–C11)
  // -------------------------------------------------------------------------------------------

  test('a connected app that sends resource gets invalid_target', async ({ request, playwright }) => {
    const app = await consentApp(request);
    apps.push(app);
    const outcome = await urlAuthorize(playwright, {
      clientId: clientIdOf(app),
      redirectUri: REDIRECT_URI,
      scope: 'openid api',
      resources: [resource],
    });
    expect(callbackError(outcome)).toBe('invalid_target');
    expect((outcome.callback as URL).searchParams.has('code'), 'no code').toBe(false);
  });

  test("a URL client's errors before consent are the error page, never a redirect", async ({ request, playwright }) => {
    expectErrorPage(
      await urlAuthorize(playwright, { clientId: familyClient(), redirectUri: CALLBACK, resources: [unknownResource(resource)] }),
      'invalid_target',
    );
    await withoutMcpUser(playwright, request, async (user) => {
      expectErrorPage(
        await urlAuthorize(playwright, { clientId: familyClient(), redirectUri: CALLBACK, resources: [resource], user }),
        'access_denied',
      );
    });
    const context = await jar(playwright);
    try {
      // Sign in through one client and deny: the jar keeps the session, and the denial, the
      // user's own decision, is the one error that goes to the redirect URI.
      const denied = await urlAuthorize(playwright, { clientId: familyClient(), redirectUri: CALLBACK, resources: [resource], consent: 'deny', context });
      expect(callbackError(denied)).toBe('access_denied');
      expect((denied.callback as URL).searchParams.get('iss')).toBe(env.issuer);
      const silent = await urlAuthorize(playwright, { clientId: familyClient(), redirectUri: CALLBACK, resources: [resource], prompt: 'none', context });
      expect(silent.signInShown, 'the session was kept').toBe(false);
      expectErrorPage(silent, 'prompt=none without consent');
    } finally {
      await context.dispose();
    }
  });

  test('a document with a wrong client_id, a redirect, an over-cap body or private_key_jwt fails on the error page', async ({ playwright }) => {
    const valid = await urlAuthorize(playwright, { clientId: fixtureClient('valid'), redirectUri: CALLBACK, resources: [resource], consent: 'stop' });
    expect(valid.consentPage !== null, 'the valid document of the same host signs in').toBe(true);
    for (const stem of ['wrong-client-id', 'redirecting', 'over-cap', 'private-key-jwt']) {
      expectErrorPage(await urlAuthorize(playwright, { clientId: fixtureClient(stem), redirectUri: CALLBACK, resources: [resource] }), stem);
    }
  });

  test('a redirect URI not in the document or on another site is refused', async ({ playwright }) => {
    const client = familyClient();
    const listed = await urlAuthorize(playwright, { clientId: client, redirectUri: SUBDOMAIN_CALLBACK, resources: [resource], consent: 'stop' });
    expect(listed.consentPage !== null, 'a listed redirect URI on a subdomain of the client_id host').toBe(true);
    expectErrorPage(await urlAuthorize(playwright, { clientId: client, redirectUri: `${DOCS}/not-listed`, resources: [resource] }), 'a redirect URI the document does not list');
    expectErrorPage(await urlAuthorize(playwright, { clientId: client, redirectUri: 'https://acme.example.test/callback', resources: [resource] }), 'a redirect URI on another site');
    expectErrorPage(
      await urlAuthorize(playwright, { clientId: fixtureClient('foreign-redirect'), redirectUri: 'https://acme.example.test/callback', resources: [resource] }),
      'a document that lists a redirect URI on another site',
    );
  });

  test('a loopback redirect may change its port', async ({ request, playwright }) => {
    const client = loopbackClient();
    const moved = 'http://127.0.0.1:53697/p807/callback';
    const outcome = await urlAuthorize(playwright, { clientId: client, redirectUri: moved, resources: [resource] });
    const code = codeOf(outcome);
    expect((outcome.callback as URL).port).toBe('53697');
    const answer = await redeem(request, client, moved, code, outcome.verifier as string);
    expect(answer.status, String(answer.json.error ?? '')).toBe(200);
    const localhost = await urlAuthorize(playwright, { clientId: client, redirectUri: 'http://localhost:53698/p807/callback', resources: [resource], consent: 'stop' });
    expect(localhost.consentPage !== null, 'localhost, on another port').toBe(true);
    expectErrorPage(
      await urlAuthorize(playwright, { clientId: client, redirectUri: 'http://127.0.0.1:53697/p807/other', resources: [resource] }),
      'a loopback redirect on another path',
    );
  });

  test('authorize without resource, with two, or with an unknown resource is invalid_target', async ({ playwright }) => {
    const client = familyClient();
    expectErrorPage(await urlAuthorize(playwright, { clientId: client, redirectUri: CALLBACK, resources: [] }), 'no resource');
    expectErrorPage(await urlAuthorize(playwright, { clientId: client, redirectUri: CALLBACK, resources: [resource, resource] }), 'two resources');
    expectErrorPage(await urlAuthorize(playwright, { clientId: client, redirectUri: CALLBACK, resources: [unknownResource(resource)] }), 'an unknown resource');
    const slash = await urlAuthorize(playwright, { clientId: client, redirectUri: CALLBACK, resources: [`${resource}/`], consent: 'stop' });
    expect(slash.consentPage !== null, 'one trailing slash names the same resource').toBe(true);
  });

  test('a user without KN_MCP__USE gets access_denied and no consent page', async ({ request, playwright }) => {
    await withoutMcpUser(playwright, request, async (user) => {
      const outcome = await urlAuthorize(playwright, { clientId: familyClient(), redirectUri: CALLBACK, resources: [resource], user });
      expect(outcome.signInShown, 'the user signed in first').toBe(true);
      expectErrorPage(outcome, 'a user without the route permission');
    });
  });

  // Amendment 2026-12-03 (C11): a URL client's scope is ignored, never refused. Claude's connector
  // asks for the issuer's whole `scopes_supported`, since kn-mcp's metadata names no scope.
  test("a URL client's scope is ignored", async ({ request, playwright }) => {
    const client = familyClient();
    for (const scope of ['', 'openid', 'admin']) {
      const outcome = await urlAuthorize(playwright, { clientId: client, redirectUri: CALLBACK, resources: [resource], scope, consent: 'stop' });
      expect(outcome.consentPage !== null, `scope ${JSON.stringify(scope)} reaches consent`).toBe(true);
    }
    const tokens = await signInUrlClient(request, playwright, { scope: 'openid profile email api' });
    expect(tokens.outcome.consentPage !== null, 'the consent page').toBe(true);
    expect(tokens.answer.json.id_token, 'no ID token').toBeUndefined();
    expect(decodeJwt(tokens.access).claims.scope).toEqual([]);
    expect((await mcpPing(request, tokens.access)).status, 'the token reaches its resource').toBe(200);
  });

  // -------------------------------------------------------------------------------------------
  // Consent (C12)
  // -------------------------------------------------------------------------------------------

  test("the consent page shows the publisher's host and the resource", async ({ playwright }) => {
    const outcome = await urlAuthorize(playwright, { clientId: familyClient(), redirectUri: CALLBACK, resources: [resource], consent: 'stop' });
    const page = outcome.consentPage;
    expect(page !== null, 'the consent page').toBe(true);
    const html = page?.html ?? '';
    expect(page?.status).toBe(200);
    expect(html).toContain(CLIENT_NAME);
    expect(html).toMatch(/published by/i);
    expect(html).toContain('client-docs.test');
    expect(html, 'the module the client acts through').toContain('Kelta MCP');
    expect(html, "the document's path is not shown").not.toContain('/family/');
    const csp = page?.headers['content-security-policy'] ?? '';
    expect(csp).toContain("frame-ancestors 'none'");
    expect(csp, 'the decision redirects to the client, so form-action names its origin').toMatch(/form-action [^;]*https:\/\/client-docs\.test/);
  });

  test('a loopback URL client asks every time', async ({ playwright }) => {
    const loopback = loopbackClient();
    const redirectUri = 'http://127.0.0.1:53690/p807/callback';
    codeOf(await urlAuthorize(playwright, { clientId: loopback, redirectUri, resources: [resource] }));
    const again = await urlAuthorize(playwright, { clientId: loopback, redirectUri, resources: [resource], consent: 'stop' });
    expect(again.consentPage !== null, 'a loopback client is asked again').toBe(true);
    // An https URL client that consented for the resource is not asked again.
    const https = familyClient();
    codeOf(await urlAuthorize(playwright, { clientId: https, redirectUri: CALLBACK, resources: [resource] }));
    const later = await urlAuthorize(playwright, { clientId: https, redirectUri: CALLBACK, resources: [resource], consent: 'stop' });
    expect(later.consentPage === null, 'an https client with consent is not asked').toBe(true);
    codeOf(later);
  });

  test('a URL client is listed under connected apps and withdrawing it ends its tokens', async ({ request, playwright }) => {
    const tokens = await signInUrlClient(request, playwright);
    const row = await urlConsent(request, tokens.clientId);
    expect(row, 'the consent is listed').not.toBeNull();
    const consent = row as Resource;
    expect(consent.type).toBe('app-consents');
    expect(consent.attributes.appName).toBe(CLIENT_NAME);
    expect(consent.attributes.clientName).toBe(CLIENT_NAME);
    expect(consent.attributes.resources).toEqual([resource]);
    const link = consent.relationships.connectedApp;
    expect(isRecord(link) ? link.data : undefined, 'no connected app').toBeNull();

    expect((await withdraw(request, consent.id)).status).toBe(204);
    expect(await mcpStatusSoon(request, tokens.access, 401)).toBe(401);
    const refreshed = await refresh(request, tokens.clientId, tokens.refresh);
    expect(refreshed.status).toBe(400);
    expect(refreshed.json.error).toBe('invalid_grant');
    expect(await urlConsent(request, tokens.clientId), 'the consent is gone').toBeNull();
  });

  // -------------------------------------------------------------------------------------------
  // Codes and tokens (C13, C14, C17)
  // -------------------------------------------------------------------------------------------

  test('a token request with another resource is invalid_target', async ({ request, playwright }) => {
    const client = familyClient();
    const first = await urlAuthorize(playwright, { clientId: client, redirectUri: CALLBACK, resources: [resource] });
    const wrong = await redeem(request, client, CALLBACK, codeOf(first), first.verifier as string, unknownResource(resource));
    expect(wrong.status).toBe(400);
    expect(wrong.json.error).toBe('invalid_target');
    const second = await urlAuthorize(playwright, { clientId: client, redirectUri: CALLBACK, resources: [resource] });
    const same = await redeem(request, client, CALLBACK, codeOf(second), second.verifier as string, resource);
    expect(same.status, String(same.json.error ?? '')).toBe(200);
  });

  test('refresh rotates and keeps the resource', async ({ request, playwright }) => {
    const tokens = await signInUrlClient(request, playwright);
    const rotated = await refresh(request, tokens.clientId, tokens.refresh);
    expect(rotated.status, String(rotated.json.error ?? '')).toBe(200);
    expect(typeof rotated.json.refresh_token).toBe('string');
    expect(rotated.json.refresh_token !== tokens.refresh, 'a new refresh token').toBe(true);
    expect(rotated.json.id_token).toBeUndefined();
    const { claims } = decodeJwt(String(rotated.json.access_token));
    expect(audiences(claims)).toEqual([resource]);
    expect(claims.auth_method).toBe('app');
    expect(claims.client_id).toBe(tokens.clientId);
    expect((await mcpPing(request, String(rotated.json.access_token))).status).toBe(200);
    const other = await refresh(request, tokens.clientId, String(rotated.json.refresh_token), unknownResource(resource));
    expect(other.status).toBe(400);
    expect(other.json.error).toBe('invalid_target');
  });

  test('turning URL clients off refuses the next refresh', async ({ request, playwright }) => {
    const tokens = await signInUrlClient(request, playwright);
    await withTenantSettings(request, adminForMutation(), { [ENABLED]: false }, async () => {
      const refreshed = await refresh(request, tokens.clientId, tokens.refresh);
      expect(refreshed.status).toBe(400);
      expect(refreshed.json.error).toBe('invalid_grant');
    });
  });

  test('a host outside allowed-hosts is refused', async ({ request, playwright }) => {
    await withTenantSettings(request, adminForMutation(), { [ALLOWED_HOSTS]: ['client-docs.test'] }, async () => {
      const allowed = await urlAuthorize(playwright, { clientId: familyClient(), redirectUri: CALLBACK, resources: [resource], consent: 'stop' });
      expect(allowed.consentPage !== null, 'a listed host signs in').toBe(true);
    });
    await withTenantSettings(request, adminForMutation(), { [ALLOWED_HOSTS]: ['acme.example.test'] }, async () => {
      expectErrorPage(await urlAuthorize(playwright, { clientId: familyClient(), redirectUri: CALLBACK, resources: [resource] }), 'a host outside allowed-hosts');
    });
  });

  test('a host removed from allowed-hosts refuses the next refresh', async ({ request, playwright }) => {
    await withTenantSettings(request, adminForMutation(), { [ALLOWED_HOSTS]: ['client-docs.test'] }, async () => {
      const tokens = await signInUrlClient(request, playwright);
      await withTenantSettings(request, adminForMutation(), { [ALLOWED_HOSTS]: ['acme.example.test'] }, async () => {
        const refreshed = await refresh(request, tokens.clientId, tokens.refresh);
        expect(refreshed.status).toBe(400);
        expect(refreshed.json.error).toBe('invalid_grant');
      });
    });
  });

  test('disabling the install refuses the token at once and the next refresh', async ({ request, playwright }) => {
    const tokens = await signInUrlClient(request, playwright);
    await setMcpEnabled(request, installId, false);
    try {
      // A person's own token sees that the address is gone. A resource token is good for its resource
      // only (C5), and that no longer exists, so it is refused before the edge says what is there.
      const gone = await until(() => mcpPing(request, env.adminToken), (answer) => answer.status === 404, 15_000);
      expect(gone.status, 'a disabled install is 404').toBe(404);
      expect((await mcpPing(request, tokens.access)).status, "the client's token is refused").toBe(401);
      const refreshed = await refresh(request, tokens.clientId, tokens.refresh);
      expect(refreshed.status).toBe(400);
      expect(refreshed.json.error).toBe('invalid_grant');
    } finally {
      await setMcpEnabled(request, installId, true);
    }
    const back = await mcpStatusSoon(request, (await signInUrlClient(request, playwright)).access, 200, 30_000);
    expect(back, 'enabled again, a new sign-in reaches kn-mcp').toBe(200);
  });

  test('a resource token cannot mint a PAT', async ({ request, playwright }) => {
    const tokens = await signInUrlClient(request, playwright);
    const minted = await mintPat(request, tokens.access);
    expect(minted.status, show(minted)).toBe(401);
  });
});

// kn-dev spec p8/41 R26, R27: the admin address is an OAuth resource of its own.
test.describe('P8.41 OAuth', forSlice('p8/41'), () => {
  let user = '';
  let setup = '';

  test.beforeAll(async ({ request }) => {
    needMutation();
    await ensureMcpFlagged(request, ADMIN_ADDRESS_VERSION);
    user = await mcpResource(request);
    setup = await mcpResource(request, 'admin');
  });

  test.beforeEach(() => needMutation());

  test.afterEach(async ({ request }) => {
    await forgetClients(request);
  });

  test('the admin address has its own resource metadata', async ({ request }) => {
    expect(setup).toBe(`${user}/admin`);
    expect(new URL(setup).pathname).toBe(new URL(mcpEndpoint('admin')).pathname);
    const refused = await mcpPing(request, null, 'admin');
    expect(refused.status).toBe(401);
    expect(refused.headers['www-authenticate']).toContain('/modules/kn-mcp/admin"');
  });

  test('a token for the user address is 401 at the admin address, and the reverse', async ({ request, playwright }) => {
    const everyday = await signInUrlClient(request, playwright);
    expect((await mcpPing(request, everyday.access)).status, 'its own address').toBe(200);
    expect((await mcpPing(request, everyday.access, 'admin')).status, 'the admin address').toBe(401);
    const admin = await signInUrlClient(request, playwright, { address: 'admin' });
    expect(audiences(decodeJwt(admin.access).claims)).toEqual([setup]);
    expect((await mcpPing(request, admin.access, 'admin')).status, 'its own address').toBe(200);
    expect((await mcpPing(request, admin.access)).status, 'the user address').toBe(401);
  });

  test('a user without KN_MCP__ADMIN gets access_denied there and no consent page', async ({ request, playwright }) => {
    const permissions = ['API_ACCESS', 'KN_MCP__USE'];
    await withoutMcpUser(playwright, request, async (person) => {
      const refused = await urlAuthorize(playwright, { clientId: familyClient(), redirectUri: CALLBACK, resources: [setup], user: person });
      expect(refused.signInShown, 'the user signed in first').toBe(true);
      expectErrorPage(refused, 'a user without the admin route\'s permission');
      const everyday = await urlAuthorize(playwright, { clientId: familyClient(), redirectUri: CALLBACK, resources: [user], user: person, consent: 'stop' });
      expect(everyday.consentPage !== null, 'the user address asks for consent').toBe(true);
    }, permissions);
  });

  test('the consent page of the admin address says workspace setup', async ({ playwright }) => {
    const pageOf = async (resource: string): Promise<string> => {
      const outcome = await urlAuthorize(playwright, { clientId: familyClient(), redirectUri: CALLBACK, resources: [resource], consent: 'stop' });
      expect(outcome.consentPage !== null, 'the consent page').toBe(true);
      return outcome.consentPage?.html ?? '';
    };
    expect(await pageOf(setup)).toContain('Kelta MCP: workspace setup');
    const everyday = await pageOf(user);
    expect(everyday).toContain('Kelta MCP');
    expect(everyday).not.toContain('workspace setup');
  });
});
