/**
 * P1.10 — tenant resolution by slug (spec: kn-dev/specs/p1/10-edge.md, R1, R2, R19, C3).
 *
 * `@contract`: every case must pass on today's Kelta first, then on Kelta Next (tenant
 * resolution by slug is external contract, ROADMAP → Guiding rule 1). The cases check only what
 * both stacks answer the same way. Today an authenticated request under an unknown slug answers
 * `401` (production and the acceptance stack run with `require-prefix` off) and Kelta Next
 * answers `404` `TENANT_NOT_FOUND` (spec C3), so that case accepts either status; the exact
 * Kelta Next answer is `kn/edge/tenant-resolution.spec.ts`.
 * Status: not yet run. Environment: see ../support.ts.
 */
import { test, expect } from '@playwright/test';
import { WAITS, admin, anonymous, at, errorsOf, isRecord, need, send, show, slugA, tenantB, unknownSlug, withToken } from '../support';

test.describe('tenant resolution', () => {
  test('a request under the slug reaches that tenant', { tag: '@contract' }, async ({ request }) => {
    // spec R1: /<slug>/api/tenants answers the caller's own tenant row (spec 06 R7)
    const reply = await send(request, admin, 'GET', '/api/tenants');
    expect(reply.status, show(reply)).toBe(200);
    const data = Array.isArray(reply.body.data) ? reply.body.data.filter(isRecord) : [];
    expect(data, show(reply)).toHaveLength(1);
    const attributes = isRecord(data[0]?.attributes) ? data[0].attributes : {};
    expect(attributes.slug, show(reply)).toBe(slugA);
  });

  test("another tenant's token is refused", { tag: '@contract' }, async ({ request }) => {
    // spec R2: a credential is valid only for the tenant of the URL
    const other = need(tenantB, WAITS.tenantB);
    const reply = await send(request, withToken(admin, other.token, "tenant B's token at tenant A"), 'GET', '/api/tenants');
    expect(reply.status, show(reply)).toBe(401);
    expect(errorsOf(reply)[0]?.code, show(reply)).toBe('UNAUTHORIZED');
    expect(reply.body.data, show(reply)).toBeUndefined();

    // And the other way round.
    const back = await send(request, withToken(other, admin.token, "tenant A's token at tenant B"), 'GET', '/api/tenants');
    expect(back.status, show(back)).toBe(401);
  });

  test('an unknown slug never reaches a tenant', { tag: '@contract' }, async ({ request }) => {
    // spec R19, C3: anonymous → 404 on both stacks; with a token → 401 today, 404 on Kelta Next
    const slug = unknownSlug();
    const anon = await send(request, at(slug), 'GET', '/api/tenants');
    expect(anon.status, show(anon)).toBe(404);
    expect(errorsOf(anon)[0]?.status, show(anon)).toBe('404');
    expect(anon.body.data, show(anon)).toBeUndefined();

    const signedIn = await send(request, at(slug, admin.token), 'GET', '/api/tenants');
    expect([401, 404], show(signedIn)).toContain(signedIn.status);
    expect(errorsOf(signedIn)[0]?.status, show(signedIn)).toBe(String(signedIn.status));
    expect(signedIn.body.data, show(signedIn)).toBeUndefined();

    // The same token still works under its own slug: nothing above was a token problem.
    expect((await send(request, admin, 'GET', '/api/tenants')).status).toBe(200);
    // The anonymous client at tenant A is not refused for the tenant (spec 06 R8).
    expect((await send(request, anonymous, 'GET', '/api/tenants')).status).toBe(200);
  });
});
