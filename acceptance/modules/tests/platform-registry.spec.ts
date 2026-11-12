/**
 * P4.01 — the platform registry: the platform admin registers module versions by URL, and every
 * tenant may install from it (spec: kn-dev/specs/p4/01-manifest-registry.md, §6).
 *
 * Kelta Next only. Black-box through `/api/admin/module-versions` (the platform admin, a signed-in
 * user with the platform-admin grant: the routes are session-only) and `/api/module-versions`
 * (tenant A's admin, and tenant B's when configured). Status (2026-11-11): slice p4/01 is
 * specified, not built; every case skips until it lands. Environment: support/api.ts. Every case
 * needs PLATFORM_BASE_URL and PLATFORM_TOKEN and deletes what it registered.
 */
import { admin, call, expectError, need, platformAdmin, resourceOf, show, tenantB, update, type Client } from '../support/api';
import {
  REGISTRY,
  TYPE,
  VERSIONS,
  Versions,
  expectStored,
  fetchVersion,
  listVersions,
  metaOf,
  publishModule,
  storedOf,
  versionsOf,
} from '../support/modules';
import { forSlice } from '../support/slices';
import { expect, test } from '../support/test';

function operator(): Client {
  return need(platformAdmin, 'PLATFORM_BASE_URL and PLATFORM_TOKEN are not set');
}

test.describe('P4.01 platform registry', forSlice('p4/01'), () => {
  const versions = new Versions();
  test.afterEach(async ({ request }) => {
    await versions.drop(request);
  });

  test('the platform admin registers a version by URL, and every tenant sees it', async ({ request, moduleFixture }) => {
    const platform = operator();
    const published = publishModule(moduleFixture);
    const result = await fetchVersion(request, platform, published.url, published.manifestSha256, REGISTRY);
    versions.add(platform, result, REGISTRY);
    const stored = storedOf(result);
    expect(result.headers.location ?? '', show(result)).toContain(`${REGISTRY}/${stored.id}`);
    expectStored(stored, published, 'platform');
    expect(published.space.requests().length, 'each file is fetched once').toBe(published.files.length);

    const listed = await versionsOf(request, admin, published.id);
    expect(listed.map((v) => [v.id, v.attributes.source])).toEqual([[stored.id, 'platform']]);
    const read = await call(request, admin, 'GET', `${VERSIONS}/${stored.id}`);
    expect(read.status, show(read)).toBe(200);
    expectStored(resourceOf(read), published, 'platform');
    if (tenantB !== null) {
      const ofB = await call(request, tenantB, 'GET', `${VERSIONS}/${stored.id}`);
      expect(ofB.status, show(ofB)).toBe(200);
    }
  });

  test('the operator may register platform and tenant tiers, never system', async ({ request, moduleFixture }) => {
    const platform = operator();
    for (const tier of ['platform', 'tenant'] as const) {
      const published = publishModule(moduleFixture, { tier });
      const result = await fetchVersion(request, platform, published.url, undefined, REGISTRY);
      versions.add(platform, result, REGISTRY);
      expect(storedOf(result).attributes.tier, tier).toBe(tier);
    }
    const system = publishModule(moduleFixture, { tier: 'system' });
    const refused = await fetchVersion(request, platform, system.url, undefined, REGISTRY);
    versions.add(platform, refused, REGISTRY);
    expect(metaOf(expectError(refused, 422, 'TIER_NOT_ALLOWED')).pointer).toBe('/tier');
  });

  test('a tenant fetch of an id the registry holds is 422 MODULE_ID_RESERVED', async ({ request, moduleFixture }) => {
    const platform = operator();
    const registered = publishModule(moduleFixture);
    versions.add(platform, await fetchVersion(request, platform, registered.url, undefined, REGISTRY), REGISTRY);
    const newer = publishModule(moduleFixture, { id: registered.id, version: '2.0.0' });

    const result = await fetchVersion(request, admin, newer.url);
    versions.add(admin, result);
    expect(metaOf(expectError(result, 422, 'MODULE_ID_RESERVED')).pointer).toBe('/id');
    expect((await versionsOf(request, admin, registered.id)).map((v) => v.attributes.source)).toEqual(['platform']);
  });

  test('registering the same version with other bytes is 409 MODULE_VERSION_EXISTS', async ({ request, moduleFixture }) => {
    const platform = operator();
    const first = publishModule(moduleFixture);
    versions.add(platform, await fetchVersion(request, platform, first.url, undefined, REGISTRY), REGISTRY);
    const other = publishModule(moduleFixture, { id: first.id, name: 'Other bytes, same version' });

    const result = await fetchVersion(request, platform, other.url, undefined, REGISTRY);
    versions.add(platform, result, REGISTRY);
    expectError(result, 409, 'MODULE_VERSION_EXISTS');
    const listed = await versionsOf(request, platform, first.id, REGISTRY);
    expect(listed.map((v) => v.attributes.manifestSha256)).toEqual([first.manifestSha256]);
  });

  test("a withdrawn version leaves the tenants' list and stays readable by id", async ({ request, moduleFixture }) => {
    const platform = operator();
    const published = publishModule(moduleFixture);
    const result = await fetchVersion(request, platform, published.url, undefined, REGISTRY);
    versions.add(platform, result, REGISTRY);
    const stored = storedOf(result);

    const withdrawn = await update(request, platform, `${REGISTRY}/${stored.id}`, TYPE, stored.id, { withdrawn: true });
    expect(withdrawn.status, show(withdrawn)).toBe(200);
    expect(resourceOf(withdrawn).attributes.withdrawn).toBe(true);
    expect(await versionsOf(request, admin, published.id)).toEqual([]);
    const read = await call(request, admin, 'GET', `${VERSIONS}/${stored.id}`);
    expect(read.status, show(read)).toBe(200);
    expect(resourceOf(read).attributes.withdrawn).toBe(true);
    const registry = await listVersions(request, platform, `filter[moduleId]=${published.id}&filter[withdrawn]=true`, REGISTRY);
    expect(registry.map((v) => v.id)).toEqual([stored.id]);

    const restored = await update(request, platform, `${REGISTRY}/${stored.id}`, TYPE, stored.id, { withdrawn: false });
    expect(restored.status, show(restored)).toBe(200);
    expect((await versionsOf(request, admin, published.id)).map((v) => v.id)).toEqual([stored.id]);

    const renamed = await update(request, platform, `${REGISTRY}/${stored.id}`, TYPE, stored.id, { name: 'Renamed' });
    expectError(renamed, 400, 'immutable', '/data/attributes/name');
  });

  test('the platform admin deletes a registered version; a distribution version is 409 MODULE_VERSION_READ_ONLY', async ({
    request,
    moduleFixture,
  }) => {
    const platform = operator();
    const published = publishModule(moduleFixture);
    const result = await fetchVersion(request, platform, published.url, undefined, REGISTRY);
    versions.add(platform, result, REGISTRY);
    const stored = storedOf(result);

    const deleted = await call(request, platform, 'DELETE', `${REGISTRY}/${stored.id}`);
    expect(deleted.status, show(deleted)).toBe(204);
    const gone = await call(request, platform, 'GET', `${REGISTRY}/${stored.id}`);
    expect(gone.status, show(gone)).toBe(404);
    expect(await versionsOf(request, admin, published.id)).toEqual([]);

    const [seeded] = (await versionsOf(request, platform, 'kn-shell', REGISTRY)).filter(
      (v) => v.attributes.origin === 'distribution',
    );
    expect(seeded, 'the distribution seeds kn-shell').toBeDefined();
    expectError(await call(request, platform, 'DELETE', `${REGISTRY}/${seeded.id}`), 409, 'MODULE_VERSION_READ_ONLY');
    expectError(
      await update(request, platform, `${REGISTRY}/${seeded.id}`, TYPE, seeded.id, { withdrawn: true }),
      409,
      'MODULE_VERSION_READ_ONLY',
    );
  });

  test('a tenant admin without the platform grant is 403 on the registry', async ({ request, moduleFixture }) => {
    const published = publishModule(moduleFixture);
    const list = await call(request, admin, 'GET', REGISTRY);
    expect(list.status, show(list)).toBe(403);
    const result = await fetchVersion(request, admin, published.url, undefined, REGISTRY);
    versions.add(admin, result, REGISTRY);
    expect(result.status, show(result)).toBe(403);
    expect(published.space.requests()).toEqual([]);
  });
});
