/**
 * P1.09a — direct login, the test-only token endpoint (spec:
 * kn-dev/specs/p1/09a-identity-core.md, "Direct login", R21, R22, C17).
 *
 * Kelta Next suite: runs on Kelta Next only, once slice 09a lands; before slice 10 on the test
 * stack (spec §6). DIRECT_LOGIN says which state the stack is in: "1" (both keys on: only
 * kn-dev's `compose/overlays/test.yaml` allows it, review 2026-11-01, finding 24) runs the "on" cases,
 * "0" runs the "off" case; unset, every case skips. No stack can turn direct login on yet: the
 * platform setting identity.direct-login.enabled cannot be written until kn-core installs module
 * setting definitions (spec §9, item 2). `../../platform/identity-startup.sh` checks both keys on
 * one stack.
 */
import { expect, test } from '@playwright/test';
import {
  DIRECT_LOGIN,
  MIN_FAILURE_MS,
  UUID_PATTERN,
  WAITS,
  audiences,
  decodeJwt,
  directLogin,
  env,
  getJwks,
  gateOnIdentitySlices,
  randomToken,
  slugOf,
  verifiesWith,
} from '../support/identity';

// review 2026-11-01, finding 11: 10 is not in the gate (the test edge stood in for it until it landed)
gateOnIdentitySlices();
test.skip(DIRECT_LOGIN === null, WAITS.directLogin);

// The gate runs this case in a pass of its own (acceptance/gate/p1.yaml, kn-identity-direct-login-off):
// acceptance/gate/env.sh turns the platform setting off around it, since the gate stacks have direct
// login on for every other suite.
test('off answers 404', { tag: '@direct-login-off' }, async ({ request }) => {
  test.skip(DIRECT_LOGIN !== false, 'the stack has direct login on (DIRECT_LOGIN=1)');
  // R22, C17: off is a plain 404, like an unknown path, whatever the body
  const answer = await directLogin(request, { username: env.username, password: env.password });
  expect(answer.status).toBe(404);
  expect(answer.json).not.toHaveProperty('access_token');
});

test.describe('on', () => {
  test.beforeEach(() => {
    test.skip(DIRECT_LOGIN !== true, 'the stack has direct login off (DIRECT_LOGIN=0)');
  });

  test('a missing field answers 400', async ({ request }) => {
    // R21
    for (const body of [{ username: env.username }, { password: env.password }, {}]) {
      const answer = await directLogin(request, body);
      expect(answer.status, JSON.stringify(body)).toBe(400);
      expect(answer.json).toEqual({ error: 'username and password are required' });
    }
  });

  test('every credential failure answers the same 401', async ({ request }) => {
    // R21, R11
    const expected = { error: 'invalid_credentials', error_description: 'Authentication failed' };
    const start = performance.now();
    const wrong = await directLogin(request, { username: env.username, password: `${env.password}-wrong` });
    // review 2026-11-01, finding 8: the same minimum failure time as the form
    expect(performance.now() - start).toBeGreaterThanOrEqual(MIN_FAILURE_MS);
    expect(wrong.status).toBe(401);
    expect(wrong.json).toEqual(expected);
    const unknown = await directLogin(request, { username: `acc-none-${randomToken(6).toLowerCase()}@example.com`, password: env.password });
    expect(unknown.status).toBe(401);
    expect(unknown.text).toBe(wrong.text);
  });

  test('success answers tokens of the tenant issuer and no refresh token', async ({ request }) => {
    const answer = await directLogin(request, { username: env.username, password: env.password });
    // R21, C17
    expect(answer.status, answer.text.slice(0, 300)).toBe(200);
    expect(String(answer.json.token_type)).toBe('Bearer');
    expect(Number(answer.json.expires_in)).toBeGreaterThan(0);
    expect(answer.json).not.toHaveProperty('refresh_token');
    expect(answer.headers['cache-control'] ?? '').toContain('no-store');

    const keys = await getJwks(request);
    const access = decodeJwt(String(answer.json.access_token));
    const id = decodeJwt(String(answer.json.id_token));
    expect(verifiesWith(access, keys)).toBe(true);
    expect(verifiesWith(id, keys)).toBe(true);
    // C28 (review 2026-11-01, finding 1)
    expect(access.header.typ).toBe('at+jwt');
    expect(id.header).not.toHaveProperty('typ');
    expect(access.claims.iss).toBe(env.issuer);
    expect(id.claims.iss).toBe(env.issuer);
    expect(String(access.claims.sub)).toMatch(UUID_PATTERN);
    expect(id.claims.sub).toBe(access.claims.sub);
    expect(access.claims.auth_method).toBe('internal');
    expect(typeof access.claims.tenant_id).toBe('string');
    expect(typeof access.claims.user_type).toBe('string');
    expect(String(access.claims.email).toLowerCase()).toBe(env.username.toLowerCase());
    // aud and lifetimes come from identity.direct-login.client-id's client. (spec 10 review
    // 2026-11-01, C34) The access token's aud is the resource (`I/api` for a client with
    // `apiAccess`, else `I/userinfo`) and `client_id` names the client; the ID token's aud is the
    // client.
    expect(audiences(id.claims).length).toBe(1);
    expect(access.claims.client_id).toBe(audiences(id.claims)[0]);
    expect([[`${env.issuer}/api`], [`${env.issuer}/userinfo`]]).toContainEqual(audiences(access.claims));
  });

  test('a tenantSlug field must name the path\'s tenant', async ({ request }) => {
    // C17: today's helpers send tenantSlug; the path decides the tenant
    const same = await directLogin(request, { username: env.username, password: env.password, tenantSlug: slugOf(env.issuer) });
    expect(same.status, same.text.slice(0, 300)).toBe(200);
    const other = await directLogin(request, {
      username: env.username,
      password: env.password,
      tenantSlug: `acc-other-${randomToken(4).toLowerCase()}`,
    });
    expect(other.status).toBe(400);
    expect(other.json).not.toHaveProperty('access_token');
  });
});
