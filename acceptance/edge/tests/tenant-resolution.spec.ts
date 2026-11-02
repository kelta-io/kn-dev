/**
 * P1.10 — tenant resolution on Kelta Next (spec: kn-dev/specs/p1/10-edge.md, Tenant resolution, R1,
 * C2, C3).
 *
 * Kelta Next only; no case is `@contract` (the `@contract` cases are
 * ../../../api/tests/edge/tenant-resolution.spec.ts). The cases that create a tenant need
 * ALLOW_MUTATION on a throwaway stack: Kelta Next has no tenant delete, so each ends by
 * decommissioning its tenant. Status: not yet run; every case waits for 06 / 08 / 09a / 10
 * (gateOnEdgeSlices). Environment: see ../support/edge.ts.
 */
import { test, expect, type APIRequestContext } from '@playwright/test';
import {
  ALLOW_MUTATION,
  WAITS,
  admin,
  anonymous,
  at,
  createTenant,
  edgeRoot,
  eventually,
  expectEdgeError,
  gateOnEdgeSlices,
  isRecord,
  need,
  platform,
  send,
  setTenantStatus,
  show,
  slugA,
  tenantB,
  unknownSlug,
  type Client,
} from '../support/edge';

gateOnEdgeSlices();

async function statusAt(request: APIRequestContext, slug: string): Promise<number> {
  return (await send(request, at(slug), 'GET', '/api/tenants')).status;
}

function mutating(): Client {
  return need(ALLOW_MUTATION ? platform : null, WAITS.mutation);
}

test.describe('tenant resolution', () => {
  test('an unknown slug is 404 TENANT_NOT_FOUND with or without a token', async ({ request }) => {
    // spec C3: before any credential is read, so a bad token changes nothing
    const slug = unknownSlug();
    for (const token of [null, admin.token, 'not-a-token']) {
      const reply = await send(request, at(slug, token), 'GET', '/api/collections');
      expectEdgeError(reply, 404, 'TENANT_NOT_FOUND', `Tenant not found: ${slug}`);
      expect(reply.headers['www-authenticate'], show(reply)).toBeUndefined();
    }
  });

  test('X-Tenant-ID selects nothing', async ({ request }) => {
    // spec C2: the URL is the only tenant source; X-Tenant-Slug is checked with it
    const other = need(tenantB, WAITS.tenantB);
    const otherView = await send(request, other, 'GET', '/api/tenants');
    const otherData = Array.isArray(otherView.body.data) ? otherView.body.data.filter(isRecord) : [];
    const otherId = String(otherData[0]?.id ?? '');
    const otherSlug = other.base.replace(/^.*\//, '');
    const forged = { 'X-Tenant-ID': otherId, 'X-Tenant-Slug': otherSlug };

    // Without a slug, the headers do not make a tenant.
    const slugless = await send(request, { ...edgeRoot, token: admin.token }, 'GET', '/api/tenants', { headers: forged });
    expectEdgeError(slugless, 404, 'NOT_FOUND');

    // Under tenant A's slug, the headers do not move the request to tenant B.
    for (const client of [admin, anonymous]) {
      const reply = await send(request, client, 'GET', '/api/tenants', { headers: forged });
      expect(reply.status, show(reply)).toBe(200);
      const data = Array.isArray(reply.body.data) ? reply.body.data.filter(isRecord) : [];
      const slugs = data.map((row) => (isRecord(row.attributes) ? row.attributes.slug : undefined));
      expect(slugs, show(reply)).toEqual([slugA]);
    }
  });

  test('a new tenant becomes reachable within SETTLE_MS', async ({ request }) => {
    // spec Tenant resolution: the registry follows kn.config.tenants.> (rule 3)
    const client = mutating();
    const tenant = await createTenant(request, client);
    try {
      await eventually('the new tenant is routable', async () => (await statusAt(request, tenant.slug)) === 200);
    } finally {
      await setTenantStatus(request, client, tenant.id, 'DECOMMISSIONED');
    }
  });

  test('a suspended tenant is 404 within SETTLE_MS', async ({ request }) => {
    // spec C3; spec 06 C3
    const client = mutating();
    const tenant = await createTenant(request, client);
    try {
      await eventually('the new tenant is routable', async () => (await statusAt(request, tenant.slug)) === 200);
      const suspended = await setTenantStatus(request, client, tenant.id, 'SUSPENDED');
      expect(suspended.status, show(suspended)).toBe(200);
      await eventually('the suspended tenant is not routable', async () => (await statusAt(request, tenant.slug)) === 404);
      expectEdgeError(await send(request, at(tenant.slug), 'GET', '/api/tenants'), 404, 'TENANT_NOT_FOUND', `Tenant not found: ${tenant.slug}`);
    } finally {
      await setTenantStatus(request, client, tenant.id, 'DECOMMISSIONED');
    }
  });

  test('a decommissioned tenant is 404', async ({ request }) => {
    // spec C3; spec 06 R6, R10
    const client = mutating();
    const tenant = await createTenant(request, client);
    await eventually('the new tenant is routable', async () => (await statusAt(request, tenant.slug)) === 200);
    const decommissioned = await setTenantStatus(request, client, tenant.id, 'DECOMMISSIONED');
    expect(decommissioned.status, show(decommissioned)).toBe(200);
    await eventually('the decommissioned tenant is not routable', async () => (await statusAt(request, tenant.slug)) === 404);
    expectEdgeError(await send(request, at(tenant.slug), 'GET', '/api/tenants'), 404, 'TENANT_NOT_FOUND', `Tenant not found: ${tenant.slug}`);
  });
});
