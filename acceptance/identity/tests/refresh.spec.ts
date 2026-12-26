import { credentialRequest } from '../../support/credential-results';
/**
 * P1.09b — refresh rotation, reuse, lifetimes and ending grants on status changes (spec:
 * kn-dev/specs/p1/09b-identity-sessions.md, R1–R3, R5–R7, R12, R15, C1, C4, C10, C12, C13, X9,
 * and (review 2026-11-01, finding 9) tenant isolation). The refresh cases that were `@contract`
 * in kn-acceptance's `api/tests/endpoints/oidc-sessions.spec.ts` are here (kn-dev spec
 * ops/acceptance-in-kn-dev §4).
 *
 * Kelta Next suite: runs on Kelta Next only, once 09b lands (behind the real edge of slice 10 in
 * the all-in-one `kn`; the edge checks need slice 10 in KN_SLICES, `edgeChecks()`).
 * Environment: ../support/sessions.ts.
 */
import { expect, test } from '@playwright/test';
import { wire } from '../../support/wire';
import {
  API_SLICES,
  KN_PHASE,
  Browser,
  SETTLE_MS,
  WAITS,
  WAITS_09B,
  adminForMutation,
  audiences,
  changePassword,
  claimUrlOf,
  codeFlow,
  cli,
  createTenant,
  decodeJwt,
  edgeBaseFor,
  edgeChecks,
  edgeStatus,
  endSession,
  env,
  eventually,
  expectInvalidGrant,
  fakeRefreshToken,
  gateOnIdentitySlices,
  getDiscovery,
  identityOf,
  issuerBase,
  mintClaimLink,
  need,
  newPassword,
  newUser,
  oauthError,
  optional,
  platformForMutation,
  reach,
  redeemClaimLink,
  refresh,
  refreshOk,
  refusedAtEdge,
  revoke,
  setTenantStatus,
  setUserStatus,
  signInWith,
  slicesBuilt,
  spa,
  spaFor,
  userinfo,
} from '../support/sessions';
import { forSlice } from '../support/slices';
import { DpopKey, NATIVE_APP_SCHEME, NATIVE_CLIENT_ID, WAITS_P8, nativeRedeem, nativeRedirect, nativeRefresh, nextRefresh } from '../support/native';

// 09b on top of 09a; 10 is not in the gate (the test edge stood in for it until it landed; 09a
// review 2026-11-01, finding 11)
gateOnIdentitySlices('09b');

/** How long the edge may take to serve a tenant created in the case (its policy fetch retries). */
const NEW_TENANT_MS = Math.max(SETTLE_MS, 30_000);

function scopeOf(accessToken: string): string[] {
  const scope = decodeJwt(accessToken).claims.scope;
  return Array.isArray(scope) ? scope.map(String) : String(scope ?? '').split(' ').filter((s) => s !== '');
}

test('discovery advertises exactly the 09b additions', async ({ request }) => {
  const { document } = await getDiscovery(request);
  // X9: refresh and revocation, with the public-client method; nothing that is not served
  // Spec p5/08 C11 adds client_credentials from Phase 5.
  // Kn-dev spec p8/03 R14 adds the device grant, which every build since p8/03 serves.
  const grants = KN_PHASE >= 5 ? ['authorization_code', 'refresh_token', 'client_credentials'] : ['authorization_code', 'refresh_token'];
  expect(document.grant_types_supported).toEqual([...grants, 'urn:ietf:params:oauth:grant-type:device_code']);
  expect(document.revocation_endpoint_auth_methods_supported).toEqual(['client_secret_basic', 'client_secret_post', 'none']);
  // R1: the paths under the issuer; the SPA reads end_session_endpoint from discovery
  expect(document.revocation_endpoint).toBe(`${env.issuer}/oauth2/revoke`);
  expect(document.end_session_endpoint).toBe(`${env.issuer}/connect/logout`);
  expect(document).not.toHaveProperty('introspection_endpoint');
  expect(document).not.toHaveProperty('frontchannel_logout_supported');
});

test('a refresh answer is a full token response of the same user', async ({ playwright, request }) => {
  const client = need(spa, WAITS_09B.spa);
  const browser = await Browser.open(playwright);
  try {
    const first = await signInWith(browser, client);
    // R2: the refresh client's code redemption returns a refresh token
    expect(first.refreshToken, 'the code redemption returns a refresh_token').not.toBeNull();
    const next = await refreshOk(request, client.clientId, first.refreshToken as string);
    const body = next.answer.json;
    expect(next.answer.headers['cache-control'] ?? '').toContain('no-store');
    expect(String(body.token_type).toLowerCase()).toBe('bearer');
    expect(Number(body.expires_in)).toBeGreaterThan(0);
    expect(typeof body.access_token).toBe('string');
    expect(next.refreshToken.length).toBeGreaterThan(0);
    expect(next.refreshToken).not.toBe(first.refreshToken);
    // R7: the refreshed ID token keeps iss, sub and aud
    expect(next.idToken, 'the refresh answer has an id_token').not.toBeNull();
    const before = decodeJwt(first.idToken).claims;
    const after = decodeJwt(next.idToken as string).claims;
    expect(after.iss).toBe(before.iss);
    expect(after.sub).toBe(before.sub);
    expect(audiences(after)).toEqual(audiences(before));
    // the new access token is the same user's...
    const oldAccess = decodeJwt(first.accessToken).claims;
    const newAccess = decodeJwt(next.accessToken).claims;
    expect(newAccess.sub).toBe(oldAccess.sub);
    expect(newAccess.tenant_id).toBe(oldAccess.tenant_id);
    expect(newAccess.email).toBe(oldAccess.email);
    // ...and the tenant API takes it as that user
    if (env.apiBase !== null && slicesBuilt(...API_SLICES.me)) {
      expect((await identityOf(request, next.accessToken)).id).toBe(wire('usr', String(newAccess.sub)));
    }
  } finally {
    await browser.dispose();
  }
});

test('an unknown refresh token is refused', async ({ request }) => {
  const client = need(spa, WAITS_09B.spa);
  // R3
  expectInvalidGrant(await refresh(request, client.clientId, fakeRefreshToken()));
});

test('a refresh without client_id is refused and spends nothing', async ({ playwright, request }) => {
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

test('a refreshed ID token keeps sid and auth_time and has no nonce', async ({ playwright, request }) => {
  const client = need(spa, WAITS_09B.spa);
  const browser = await Browser.open(playwright);
  try {
    const first = await signInWith(browser, client);
    const next = await refreshOk(request, client.clientId, first.refreshToken as string);
    const before = decodeJwt(first.idToken).claims;
    const after = decodeJwt(next.idToken as string).claims;
    // R7 and OIDC Core §12.2
    expect(typeof before.sid).toBe('string');
    expect(after.sid).toBe(before.sid);
    expect(after.auth_time).toBe(before.auth_time);
    expect(after.azp).toBe(before.azp);
    expect(after).not.toHaveProperty('nonce');
    expect(Number(after.iat)).toBeGreaterThanOrEqual(Number(before.iat));
    expect(typeof after.at_hash).toBe('string');
    expect(after.at_hash).not.toBe(before.at_hash);
    // A new access token with a new jti
    expect(decodeJwt(next.accessToken).claims.jti).not.toBe(decodeJwt(first.accessToken).claims.jti);
  } finally {
    await browser.dispose();
  }
});

test('reusing a rotated refresh token revokes the whole family', async ({ playwright, request }) => {
  const client = need(spa, WAITS_09B.spa);
  const browser = await Browser.open(playwright);
  try {
    const first = await signInWith(browser, client);
    const second = await refreshOk(request, client.clientId, first.refreshToken as string);
    // C1: the reuse is refused...
    expectInvalidGrant(await refresh(request, client.clientId, first.refreshToken as string));
    // ...and kills the newer token too
    expectInvalidGrant(await refresh(request, client.clientId, second.refreshToken));
  } finally {
    await browser.dispose();
  }
});

test("a revoked family's access token is refused at userinfo and at the edge", async ({ playwright, request }) => {
  const client = need(spa, WAITS_09B.spa);
  const browser = await Browser.open(playwright);
  try {
    const first = await signInWith(browser, client);
    const second = await refreshOk(request, client.clientId, first.refreshToken as string);
    expect((await userinfo(request, second.accessToken)).status).toBe(200);
    if (edgeChecks()) {
      expect(await edgeStatus(request, second.accessToken)).toBe(200);
    }
    expectInvalidGrant(await refresh(request, client.clientId, first.refreshToken as string));
    // C11: userinfo reads the grant, so it refuses at once
    expect((await userinfo(request, second.accessToken)).status).toBe(401);
    // C10: the edge refuses within the bound
    if (edgeChecks()) {
      const took = await refusedAtEdge(request, second.accessToken);
      test.info().annotations.push({ type: 'revocation-ms', description: String(took) });
      // ...and the first access token of the family too
      expect(await edgeStatus(request, first.accessToken)).toBe(401);
    }
  } finally {
    await browser.dispose();
  }
});

test('a refresh may narrow the scope, never widen it', async ({ playwright, request }) => {
  const client = need(spa, WAITS_09B.spa);
  const browser = await Browser.open(playwright);
  try {
    const first = await signInWith(browser, client);
    // R15: narrower applies to the new access token only
    const narrow = await refreshOk(request, client.clientId, first.refreshToken as string, { scope: 'openid email' });
    expect(scopeOf(narrow.accessToken).sort()).toEqual(['email', 'openid']);
    const full = await refreshOk(request, client.clientId, narrow.refreshToken);
    expect(scopeOf(full.accessToken).sort()).toEqual(['email', 'openid', 'profile']);
    // Wider is refused and spends nothing
    const wider = await refresh(request, client.clientId, full.refreshToken, { scope: 'openid profile email phone' });
    expect(wider.status, wider.text.slice(0, 300)).toBe(400);
    expect(oauthError(wider)).toBe('invalid_scope');
    await refreshOk(request, client.clientId, full.refreshToken);
  } finally {
    await browser.dispose();
  }
});

test('a client without refresh tokens cannot refresh', async ({ playwright, request }) => {
  // R6 (review 2026-11-01, finding 8): the CLI's code redemption returns no refresh token
  const browser = await Browser.open(playwright);
  try {
    const tokens = await signInWith(browser, cli());
    expect(tokens.refreshToken, 'no refresh_token for the CLI').toBeNull();
  } finally {
    await browser.dispose();
  }
  // R5: the grant is refused before any token lookup
  const answer = await refresh(request, cli().clientId, fakeRefreshToken());
  expect(answer.status, answer.text.slice(0, 300)).toBe(400);
  expect(oauthError(answer)).toBe('unauthorized_client');
});

test("a refresh token sent with another client's id spends and revokes nothing", async ({ playwright, request }) => {
  const client = need(spa, WAITS_09B.spa);
  const browser = await Browser.open(playwright);
  try {
    const first = await signInWith(browser, client);
    // (review 2026-11-01, finding 9) R5: the CLI has no refresh grant (step 2); a client with one
    // would get invalid_grant (step 5). Either way the SPA's family stays live.
    const answer = await refresh(request, cli().clientId, first.refreshToken as string);
    expect(answer.status, answer.text.slice(0, 300)).toBe(400);
    expect(['unauthorized_client', 'invalid_grant']).toContain(oauthError(answer));
    await refreshOk(request, client.clientId, first.refreshToken as string);
  } finally {
    await browser.dispose();
  }
});

test('tokens of another tenant are refused everywhere', async ({ playwright, request }) => {
  const client = need(spa, WAITS_09B.spa);
  const issuerB = need(optional('TENANT_B_ISSUER'), WAITS.tenantB);
  const browser = await Browser.open(playwright);
  const browserB = await Browser.open(playwright, issuerB);
  try {
    const first = await signInWith(browser, client);
    const refreshToken = first.refreshToken as string;
    // (review 2026-11-01, finding 9) agent guide rule 4: tenant B's TenantTx never sees A's grant
    expectInvalidGrant(await refresh(request, client.clientId, refreshToken, {}, issuerB));
    const revoked = await revoke(request, { token: refreshToken, client_id: client.clientId }, issuerB);
    expect(revoked.status, revoked.text.slice(0, 300)).toBe(200);
    const revokedAccess = await revoke(request, { token: first.accessToken, client_id: client.clientId }, issuerB);
    expect(revokedAccess.status, revokedAccess.text.slice(0, 300)).toBe(200);
    // A's hint does not verify as B's (iss), so B shows the error page and ends nothing
    const page = await endSession(browserB, [['id_token_hint', first.idToken]]);
    expect(page.status, page.text.slice(0, 300)).toBe(400);
    const changed = await changePassword(
      request,
      first.accessToken,
      { currentPassword: env.password, newPassword: newPassword() },
      issuerB,
    );
    expect(changed.status, JSON.stringify(changed.body)).toBe(401);
    // ...and nothing at B touched A's grant
    expect((await userinfo(request, first.accessToken)).status).toBe(200);
    await refreshOk(request, client.clientId, refreshToken);
  } finally {
    await browserB.dispose();
    await browser.dispose();
  }
});

test('refresh after deactivation is refused, and reactivation revives nothing', async ({ playwright, request }) => {
  const client = need(spa, WAITS_09B.spa);
  const api = adminForMutation();
  const user = await newUser(playwright, request, api);
  const browser = await Browser.open(playwright);
  try {
    const first = await signInWith(browser, client, { username: user.email, password: user.password });
    const second = await refreshOk(request, client.clientId, first.refreshToken as string);
    expect((await setUserStatus(request, api, user.id, 'INACTIVE')).status).toBe(200);
    // Let kn-identity handle kn.inval.principal while the user is inactive...
    await new Promise((resolve) => setTimeout(resolve, SETTLE_MS));
    expect((await setUserStatus(request, api, user.id, 'ACTIVE')).status).toBe(200);
    // R12, C12: ...then nothing from before revives
    expectInvalidGrant(await refresh(request, client.clientId, second.refreshToken));
    if (edgeChecks()) {
      expect(await edgeStatus(request, second.accessToken)).toBe(401);
    }
    // A new sign-in works again
    const again = await signInWith(browser, client, { username: user.email, password: user.password });
    await refreshOk(request, client.clientId, again.refreshToken as string);
  } finally {
    await browser.dispose();
    await setUserStatus(request, api, user.id, 'INACTIVE');
  }
});

test('a deactivation undone at once still ends the older grants', async ({ playwright, request }) => {
  const client = need(spa, WAITS_09B.spa);
  const api = adminForMutation();
  const user = await newUser(playwright, request, api);
  const browser = await Browser.open(playwright);
  try {
    const first = await signInWith(browser, client, { username: user.email, password: user.password });
    // Q13: the statusChangedAt rule; no pause between the two writes
    expect((await setUserStatus(request, api, user.id, 'INACTIVE')).status).toBe(200);
    expect((await setUserStatus(request, api, user.id, 'ACTIVE')).status).toBe(200);
    expectInvalidGrant(await refresh(request, client.clientId, first.refreshToken as string));
    if (edgeChecks()) {
      await refusedAtEdge(request, first.accessToken);
    }
  } finally {
    await browser.dispose();
    await setUserStatus(request, api, user.id, 'INACTIVE');
  }
});

test('a tenant that leaves ACTIVE loses every grant', async ({ playwright, request }) => {
  const client = need(spa, WAITS_09B.spa);
  // the platform tenant API (slice 06) creates, suspends and reactivates the tenant
  const api = platformForMutation('06');
  const tenant = await createTenant(request, api);
  const issuer = `${issuerBase()}/${tenant.slug}`;
  // Give the new tenant's admin a password: a platform admin mints for any tenant (09a)
  const password = newPassword();
  const claimer = await Browser.open(playwright, issuer);
  try {
    let minted = await mintClaimLink(request, api, tenant.adminUserId, tenant.id);
    await eventually('kn-identity knows the new tenant', async () => {
      if (minted.status === 201) {
        return true;
      }
      minted = await mintClaimLink(request, api, tenant.adminUserId, tenant.id);
      return minted.status === 201;
    });
    const { page } = await redeemClaimLink(claimer, claimUrlOf(minted), password);
    expect(page.status, page.text.slice(0, 300)).toBe(200);
  } finally {
    await claimer.dispose();
  }
  const tenantClient = spaFor(client, tenant.slug);
  const browser = await Browser.open(playwright, issuer);
  try {
    const first = await signInWith(browser, tenantClient, { username: tenant.adminEmail, password });
    const second = await refreshOk(request, tenantClient.clientId, first.refreshToken as string, {}, issuer);
    const edgeBase = edgeChecks() ? edgeBaseFor(tenant.slug) : null;
    if (edgeBase !== null) {
      // The edge answers 404 (TENANT_NOT_FOUND) until its own tenant registry holds the new
      // tenant, which converges apart from kn-identity's (a local split run, 2026-12-12), 503 while
      // its policy snapshot of the new tenant converges, and 403 while the snapshot it holds is not
      // yet usable (it fails closed: gate 42808228438, split); then 200. Any of them lasting past
      // the bound still fails below. The bound is NEW_TENANT_MS, not SETTLE_MS: one policy fetch the
      // edge retries takes its 2000 ms call timeout alone (gate 43736481011, split).
      let status = 503;
      await eventually('the edge serves the new tenant', async () => {
        status = await edgeStatus(request, second.accessToken, edgeBase);
        return status !== 404 && status !== 503 && status !== 403;
      }, NEW_TENANT_MS).catch(() => undefined);
      expect(status).toBe(200);
    }
    // The token endpoint, read while the tenant is ACTIVE: behind the edge (slice 10) discovery
    // of a suspended tenant answers 404 too, so `refresh` could not find the endpoint
    const { document } = await getDiscovery(request, issuer);
    const tokenStatus = async (refreshToken: string): Promise<number> =>
      (
        await credentialRequest(reach(document.token_endpoint, issuer), () => request.post(reach(document.token_endpoint, issuer), {
          form: { grant_type: 'refresh_token', refresh_token: refreshToken, client_id: tenantClient.clientId },
          headers: { Accept: 'application/json' },
          failOnStatusCode: false,
          maxRedirects: 0,
        }), "POST")
      ).status();
    expect((await setTenantStatus(request, api, tenant.id, 'SUSPENDED')).status).toBe(200);
    // C13: while suspended the issuer is not routable
    await eventually('the suspended tenant is not routable', async () => (await tokenStatus(second.refreshToken)) === 404);
    expect((await setTenantStatus(request, api, tenant.id, 'ACTIVE')).status).toBe(200);
    // ...and after reactivation the grant made before is dead
    await eventually('the reactivated tenant is routable', async () => (await tokenStatus(fakeRefreshToken())) === 400);
    expectInvalidGrant(await refresh(request, tenantClient.clientId, second.refreshToken, {}, issuer));
    // (review 2026-11-01, finding 9) the access token from before is dead at userinfo and at the edge
    expect((await userinfo(request, second.accessToken, 'GET', issuer)).status).toBe(401);
    if (edgeBase !== null) {
      expect(await edgeStatus(request, second.accessToken, edgeBase)).toBe(401);
    }
  } finally {
    await browser.dispose();
  }
});

// ---------------------------------------------------------------------------------------------
// Kn-dev spec p8/03: the native client's DPoP-bound family
// ---------------------------------------------------------------------------------------------

/** A native sign-in bound to `key`: its first refresh token. */
async function nativeFamily(playwright: Parameters<typeof Browser.open>[0], key: DpopKey): Promise<string> {
  const scheme = need(NATIVE_APP_SCHEME, WAITS_P8.scheme);
  const browser = await Browser.open(playwright);
  try {
    const flow = await codeFlow(browser, { clientId: NATIVE_CLIENT_ID, redirectUri: nativeRedirect(scheme), extra: [['dpop_jkt', key.jkt]] });
    return nextRefresh(await nativeRedeem(browser.request, flow.code, flow.verifier, flow.params.redirectUri, key));
  } finally {
    await browser.dispose();
  }
}

test.describe('P8.03 bound refresh families', forSlice('p8/03'), () => {
  test('a bound family refuses a refresh without a proof and spends nothing', async ({ playwright, request }) => {
    const key = new DpopKey();
    const token = await nativeFamily(playwright, key);
    const bare = await nativeRefresh(request, token, null);
    expect(bare.status).toBe(400);
    expect(oauthError(bare)).toBe('invalid_dpop_proof');
    nextRefresh(await nativeRefresh(request, token, key));
  });

  test('a proof by another key revokes the family', async ({ playwright, request }) => {
    const key = new DpopKey();
    const token = await nativeFamily(playwright, key);
    expectInvalidGrant(await nativeRefresh(request, token, new DpopKey()));
    expectInvalidGrant(await nativeRefresh(request, token, key));
  });

  test("a spent token with the family's key is retried while its successor is unused", async ({ playwright, request }) => {
    const key = new DpopKey();
    const first = await nativeFamily(playwright, key);
    nextRefresh(await nativeRefresh(request, first, key)); // the answer a device lost
    const retried = nextRefresh(await nativeRefresh(request, first, key));
    nextRefresh(await nativeRefresh(request, retried, key));
  });

  test('once the successor is used, the spent token is reuse and revokes', async ({ playwright, request }) => {
    const key = new DpopKey();
    const first = await nativeFamily(playwright, key);
    const second = nextRefresh(await nativeRefresh(request, first, key));
    const third = nextRefresh(await nativeRefresh(request, second, key));
    expectInvalidGrant(await nativeRefresh(request, first, key));
    expectInvalidGrant(await nativeRefresh(request, third, key));
  });

  test('without the key a spent token is reuse', async ({ playwright, request }) => {
    const key = new DpopKey();
    const first = await nativeFamily(playwright, key);
    const second = nextRefresh(await nativeRefresh(request, first, key));
    expectInvalidGrant(await nativeRefresh(request, first, new DpopKey()));
    expectInvalidGrant(await nativeRefresh(request, second, key));
  });
});
