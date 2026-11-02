/**
 * P1.06 — caller identity through the edge (spec: kn-dev/specs/p1/06-tenants-users-me.md,
 * Caller identity contract, C22, internal API; review 2026-11-01, findings 2 and 13).
 *
 * Kelta Next suite; no case is `@contract`. It needs slice 10: the edge signs `Kn-Assertion` and
 * strips client identity headers; core never reads them. The assertion's own checks (audience,
 * expiry, key rotation, tenant) are kn-sdk-rust and kn-core tests (spec §6, C22), since a
 * black-box client cannot sign one. Status: not yet run; every case waits for 06 / 08 / 09a / 10
 * (gateOnTenancySlices). Environment: see ../support/tenancy.ts.
 */
import { test, expect } from '@playwright/test';
import {
  gateOnTenancySlices,
  WAITS,
  admin,
  anonymous,
  call,
  edgeRoot,
  identityOf,
  member,
  need,
  ownTenantId,
  runsWhen,
  slicesBuilt,
  uniqueEmail,
} from '../support/tenancy';

gateOnTenancySlices();

/** A JWT with `alg: none` and the admin's claims: what a forger would send. */
function forgedAssertion(tenantId: string, userId: string): string {
  const part = (value: unknown) => Buffer.from(JSON.stringify(value)).toString('base64url');
  const now = Math.floor(Date.now() / 1000);
  return `${part({ alg: 'none', typ: 'JWT' })}.${part({
    iss: 'kn-edge',
    aud: 'kn-core',
    iat: now,
    exp: now + 60,
    tid: tenantId,
    sub: userId,
    amr: 'oidc',
  })}.`;
}

test.describe('caller identity', () => {
  test('client identity headers are ignored', async ({ request }) => {
    // spec C22: the edge strips Kn-Assertion and identity-like headers; core reads none
    test.skip(!slicesBuilt('10'), runsWhen('10'));
    const adminIdentity = await identityOf(request, admin);
    const tenantId = await ownTenantId(request, admin);
    const forged: Record<string, string> = {
      'Kn-Assertion': forgedAssertion(tenantId, adminIdentity.userId),
      'X-User-Id': adminIdentity.userId,
      'X-User-Email': adminIdentity.email,
      'X-User-Profile-Id': adminIdentity.profileId ?? '',
      'X-Tenant-Id': tenantId,
      'X-Forwarded-User': adminIdentity.email,
    };

    // No token: the forged headers do not make the caller anyone.
    for (const path of ['/api/me/identity', '/api/users']) {
      const result = await call(request, anonymous, 'GET', path, undefined, forged);
      expect(result.status, `${path}: ${JSON.stringify(result.body)}`).toBe(401);
    }

    // A member's token plus the admin's headers is still the member.
    const memberClient = need(member, WAITS.member);
    const own = await identityOf(request, memberClient);
    const asMember = await call(request, memberClient, 'GET', '/api/me/identity', undefined, forged);
    expect(asMember.status, JSON.stringify(asMember.body)).toBe(200);
    expect(asMember.body.userId).toBe(own.userId);
    const write = await call(
      request,
      memberClient,
      'POST',
      '/api/users',
      { data: { type: 'users', attributes: { email: uniqueEmail() } } },
      forged,
    );
    expect(write.status, JSON.stringify(write.body)).toBe(403);
  });

  test('the edge never routes the internal API', async ({ request }) => {
    // spec internal tenancy API (review finding 13): /internal/** and /<slug>/internal/** are 404
    test.skip(!slicesBuilt('10'), runsWhen('10'));
    const paths = ['/internal/tenants', '/internal/principals/x/y', '/internal/users/lookup'];
    for (const client of [edgeRoot, anonymous, admin]) {
      for (const path of paths) {
        const method = path.endsWith('lookup') ? 'POST' : 'GET';
        const body = method === 'POST' ? { tenantId: 'x', login: 'x' } : undefined;
        const result = await call(request, client, method, path, body);
        expect(result.status, `${client.label} ${method} ${path}: ${JSON.stringify(result.body)}`).toBe(404);
      }
    }
  });
});
