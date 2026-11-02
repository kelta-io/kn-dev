/**
 * P1.10 — access-token checks on Kelta Next (spec: kn-dev/specs/p1/10-edge.md, Credentials → Access
 * tokens, R5, C8, C9, C18, C29; spec 09a review decision 1).
 *
 * Kelta Next only. Every refusal answers `401` `UNAUTHORIZED` with the one detail `Invalid or
 * expired JWT token` and `WWW-Authenticate: Bearer error="invalid_token"`, never `5xx` while
 * kn-identity is up.
 *
 * A black-box client cannot sign, so a changed header (no `typ`, another `kid`) also breaks the
 * signature: these cases prove the token is refused, and kn-edge's unit tests
 * (`jwt::tests::requires_typ_at_jwt`, `::unknown_kid_refreshes_once_then_401`) prove which check
 * refuses it. The ID token is the black-box case with a real signature: kn-identity signed it, but
 * its `typ` is not `at+jwt` (and its `aud` is the client, not the tenant API: check 6a). (review
 * 2026-11-01, finding 12) The real access token names the tenant API audience `<OIDC_ISSUER>/api`
 * and carries `client_id` (RFC 9068; spec 09a as amended). (finding 31) An `optional` route
 * verifies a sent credential like a `required` one. Status: not yet run; every case waits for 06 /
 * 08 / 09a / 10 (gateOnEdgeSlices). Environment: see ../support/edge.ts.
 */
import { createHmac, createPublicKey, type webcrypto } from 'node:crypto';
import { test, expect, type APIRequestContext } from '@playwright/test';
import {
  REVOCATION_BOUND_MS,
  WAITS,
  admin,
  breakSignature,
  decodeJwt,
  encodeJwt,
  expectEdgeError,
  gateOnEdgeSlices,
  isRecord,
  need,
  optional,
  send,
  show,
  sleep,
  tenantB,
  withToken,
} from '../support/edge';

gateOnEdgeSlices();

const JWT_REFUSED = 'Invalid or expired JWT token';

async function expectRefused(request: APIRequestContext, token: string, label: string): Promise<void> {
  const reply = await send(request, withToken(admin, token, label), 'GET', '/api/collections');
  expectEdgeError(reply, 401, 'UNAUTHORIZED', JWT_REFUSED);
  expect(reply.headers['www-authenticate'] ?? '', `${label}: ${show(reply)}`).toContain('error="invalid_token"');
}

function adminJwt() {
  return decodeJwt(admin.token ?? '');
}

test.describe('access tokens', () => {
  test('the real access token has typ at+jwt, alg RS256 and a kid', async ({ request }) => {
    // spec R5: the shape every other case breaks
    const jwt = adminJwt();
    expect(jwt.header.typ).toBe('at+jwt');
    expect(jwt.header.alg).toBe('RS256');
    expect(typeof jwt.header.kid).toBe('string');
    // (review 2026-11-01, finding 8) iat and jti are present; the lifetime is at most one day
    expect(typeof jwt.claims.jti).toBe('string');
    expect(Number(jwt.claims.exp) - Number(jwt.claims.iat)).toBeLessThanOrEqual(86_400);
    expect((await send(request, admin, 'GET', '/api/collections')).status).toBe(200);
  });

  test('the real access token names the tenant API audience and its client', async () => {
    // spec check 6a, C29 (review 2026-11-01, finding 12): aud contains `{issuer base}/{slug}/api`,
    // and the token carries the client it was issued to in `client_id` (RFC 9068 §2.2, §3)
    const issuer = need(optional('OIDC_ISSUER'), WAITS.issuer).replace(/\/+$/, '');
    const claims = adminJwt().claims;
    const audiences = Array.isArray(claims.aud) ? claims.aud.map(String) : [String(claims.aud)];
    expect(audiences, JSON.stringify(claims)).toContain(`${issuer}/api`);
    expect(typeof claims.client_id, JSON.stringify(claims)).toBe('string');
    expect(String(claims.client_id), JSON.stringify(claims)).not.toBe('');
  });

  test('an optional route with an invalid token is 401, not anonymous', async ({ request }) => {
    // spec Credentials → Modes (review 2026-11-01, finding 31): the anonymous tenant view is
    // `optional`; a sent credential is verified, and a bad one never falls back to anonymous
    const anonymousView = await send(request, withToken(admin, null, 'anonymous'), 'GET', '/api/tenants');
    expect(anonymousView.status, show(anonymousView)).toBe(200);
    const reply = await send(request, withToken(admin, breakSignature(admin.token ?? ''), 'broken signature'), 'GET', '/api/tenants');
    expectEdgeError(reply, 401, 'UNAUTHORIZED', JWT_REFUSED);
    expect(reply.headers['www-authenticate'] ?? '', show(reply)).toContain('error="invalid_token"');
  });

  test('an ID token is refused', async ({ request }) => {
    // spec C8: a real kn-identity signature, but not an access token
    const idToken = need(optional('ID_TOKEN'), WAITS.idToken);
    expect(decodeJwt(idToken).header.typ).not.toBe('at+jwt');
    await expectRefused(request, idToken, 'ID token');
  });

  test('a token without typ is refused', async ({ request }) => {
    const jwt = adminJwt();
    const header: Record<string, unknown> = { ...jwt.header };
    delete header.typ;
    await expectRefused(request, encodeJwt(header, jwt.claims, jwt.signature), 'no typ');
  });

  test('alg none is refused', async ({ request }) => {
    const jwt = adminJwt();
    for (const alg of ['none', 'None', 'NONE']) {
      await expectRefused(request, encodeJwt({ ...jwt.header, alg }, jwt.claims), `alg ${alg}`);
    }
  });

  test('alg HS256 signed with a public key is refused', async ({ request }) => {
    // The algorithm-confusion attack: the published RSA key used as an HMAC secret.
    const issuer = need(optional('OIDC_ISSUER'), WAITS.issuer);
    const jwks = await request.get(`${issuer.replace(/\/+$/, '')}/oauth2/jwks`, { failOnStatusCode: false });
    expect(jwks.status()).toBe(200);
    const body: unknown = await jwks.json();
    const keys = isRecord(body) && Array.isArray(body.keys) ? (body.keys as (webcrypto.JsonWebKey & { kid?: string })[]) : [];
    expect(keys.length).toBeGreaterThan(0);
    const jwt = adminJwt();
    for (const key of keys) {
      const publicKey = createPublicKey({ key, format: 'jwk' });
      const secrets: [string, string | Buffer][] = [
        ['pem', publicKey.export({ type: 'spki', format: 'pem' })],
        ['der', publicKey.export({ type: 'spki', format: 'der' })],
        ['jwk n', String(key.n ?? '')],
      ];
      for (const [label, secret] of secrets) {
        const unsigned = encodeJwt({ ...jwt.header, alg: 'HS256', kid: key.kid }, jwt.claims).slice(0, -1);
        const signature = createHmac('sha256', secret).update(unsigned).digest('base64url');
        await expectRefused(request, `${unsigned}.${signature}`, `HS256 with the ${label} of ${String(key.kid)}`);
      }
    }
  });

  test('an unknown kid is refused', async ({ request }) => {
    // spec Keys: an unknown kid starts one refresh; kn-identity is up, so the answer is 401, not 503
    const jwt = adminJwt();
    const token = encodeJwt({ ...jwt.header, kid: 'acc-p110-unknown-kid' }, jwt.claims, jwt.signature);
    await expectRefused(request, token, 'unknown kid');
    // Again inside edge.jwks.min-refresh-interval-seconds: no refresh, still 401.
    await expectRefused(request, token, 'unknown kid, second time');
  });

  test("another tenant's issuer is refused", async ({ request }) => {
    // spec C9: a valid token of tenant B under tenant A's slug (iss and tenant_id do not match)
    const other = need(tenantB, WAITS.tenantB);
    expect((await send(request, other, 'GET', '/api/collections')).status).toBe(200);
    await expectRefused(request, other.token ?? '', "tenant B's token at tenant A");
  });

  test('an expired token is refused', async ({ request }) => {
    const expired = need(optional('EXPIRED_TOKEN'), WAITS.expired);
    expect(Number(decodeJwt(expired).claims.exp) * 1000).toBeLessThan(Date.now() - 60_000);
    await expectRefused(request, expired, 'expired');
  });

  test('a revoked access token is refused', async ({ request }) => {
    // spec C18; spec 09b → Revocation endpoint: revoking the token's grant writes j.<jti>, and the
    // edge refuses the token within 1 s. REVOCABLE_TOKEN comes from its own sign-in: this case
    // revokes its whole grant, so no other case may use it.
    const token = need(optional('REVOCABLE_TOKEN'), WAITS.revocable);
    const revocable = withToken(admin, token, 'revocable token');
    const before = await send(request, revocable, 'GET', '/api/collections');
    expect(before.status, `before the revocation: ${show(before)}`).toBe(200);
    const { claims } = decodeJwt(token);
    const discovery = await request.get(`${String(claims.iss)}/.well-known/openid-configuration`);
    expect(discovery.status(), await discovery.text()).toBe(200);
    const endpoint = (await discovery.json()) as Record<string, unknown>;
    expect(typeof endpoint.revocation_endpoint).toBe('string');
    const revoked = await request.post(String(endpoint.revocation_endpoint), {
      form: { token, client_id: String(claims.client_id) },
    });
    expect(revoked.status(), await revoked.text()).toBe(200);
    const deadline = Date.now() + REVOCATION_BOUND_MS;
    while ((await send(request, revocable, 'GET', '/api/collections')).status !== 401 && Date.now() < deadline) {
      await sleep(100);
    }
    await expectRefused(request, token, 'revoked');
  });
});
