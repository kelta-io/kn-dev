/**
 * P1.10 — what the edge strips and what core sees (spec: kn-dev/specs/p1/10-edge.md, Forwarding,
 * R10, C7; spec 06 Caller identity contract).
 *
 * Kelta Next only. Extends spec 06's `caller-identity.spec.ts` with every header family of the
 * spec's Stripped headers table. That core accepts the real signer's assertion is proven end to end
 * here (the token's user is the caller core reports) and by kn-edge's and `kn`'s integration tests
 * (spec 09a review decision 2). Status: not yet run; every case waits for 06 / 08 / 09a / 10
 * (gateOnEdgeSlices). Environment: see ../support/edge.ts.
 */
import { test, expect } from '@playwright/test';
import { storedId } from '../../support/wire';
import { WAITS, admin, anonymous, decodeJwt, gateOnEdgeSlices, meId, need, noApiAccess, send, show } from '../support/edge';

gateOnEdgeSlices();

function forgedHeaders(userId: string): Record<string, string> {
  const now = Math.floor(Date.now() / 1000);
  const part = (value: unknown) => Buffer.from(JSON.stringify(value)).toString('base64url');
  return {
    'Kn-Assertion': `${part({ alg: 'none', typ: 'JWT' })}.${part({ iss: 'kn-edge', aud: 'kn-core', iat: now, exp: now + 60, sub: userId, amr: 'oidc' })}.`,
    'Kn-Acc-Probe': '1',
    'X-User-Id': userId,
    'X-User-Email': 'admin@example.com',
    'X-User-Profile-Id': userId,
    'X-Tenant-Id': userId,
    'X-Kelta-Client-Ip': '192.0.2.1',
    'X-Forwarded-User': 'admin@example.com',
    'X-Forwarded-Groups': 'admins',
    'X-Forwarded-Roles': 'admin',
    'X-Connected-App-Id': userId,
    'X-Cerbos-Scope': userId,
    'X-Geo-Country': 'ZZ',
  };
}

test.describe('caller identity through the edge', () => {
  test("a token's user is the caller core sees", async ({ request }) => {
    const reply = await send(request, admin, 'GET', '/api/me');
    expect(reply.status, show(reply)).toBe(200);
    // P10/09 R40 preserves raw UUIDs in standard OIDC claims and typed IDs in JSON:API.
    expect(storedId('usr', meId(reply))).toBe(decodeJwt(admin.token ?? '').claims.sub);
  });

  test('forged identity headers do not change the caller', async ({ request }) => {
    const adminId = meId(await send(request, admin, 'GET', '/api/me'));
    const forged = forgedHeaders(storedId('usr', adminId));

    // Anonymous plus every forged header is still anonymous.
    const anon = await send(request, anonymous, 'GET', '/api/me', { headers: forged });
    expect(anon.status, show(anon)).toBe(401);

    // A user without API_ACCESS plus the admin's headers is still refused at the route check.
    const client = need(noApiAccess, WAITS.noApiAccess);
    const weak = await send(request, client, 'GET', '/api/users', { headers: forged });
    expect(weak.status, show(weak)).toBe(403);
  });
});
