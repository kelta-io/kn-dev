/**
 * P4.01 — module versions: a tenant admin fetches a version by URL, once, pinned by digest (spec:
 * kn-dev/specs/p4/01-manifest-registry.md, §6).
 *
 * Kelta Next only. Black-box through `/api/module-versions` and the module fixture
 * (support/module-fixture.mjs), which serves each case's version in its own space and records
 * every request the stack makes. Status (2026-11-11): slice p4/01 is specified, not built; every
 * case skips until it lands. Environment: support/api.ts.
 *
 * The admin (System Administrator: `MANAGE_MODULES`, `VIEW_SETUP`) fetches; the member (Standard
 * User) is refused. The cross-tenant case needs tenant B, the rate case the platform admin. Each
 * case deletes what it stored.
 */
import { gzipSync } from 'node:zlib';

import {
  admin,
  anonymous,
  call,
  expectError,
  member,
  need,
  platformAdmin,
  resourceOf,
  resourcesOf,
  show,
  sleep,
  tenantB,
} from '../support/api';
import {
  DISTRIBUTION,
  MANIFEST_PATH,
  PACKAGE_PATH,
  VERSIONS,
  type Json,
  Versions,
  expectStored,
  fetchVersion,
  listVersions,
  metaOf,
  moduleId,
  packageDocument,
  publishModule,
  storedOf,
  versionsOf,
} from '../support/modules';
import { forSlice } from '../support/slices';
import { expect, test } from '../support/test';

/** `modules.manifest.max-bytes` and `modules.package.max-bytes` defaults (spec C19). */
const MANIFEST_MAX_BYTES = 262_144;
const PACKAGE_MAX_BYTES = 4_194_304;
/** `modules.fetch.timeout-ms` default (spec C19). */
const FETCH_TIMEOUT_MS = 15_000;

/** One Annex D manifest: what the case changes, and the error it expects. */
interface InvalidManifest {
  readonly fixture: string;
  readonly change: (manifest: Json, baseUrl: string) => Json;
  readonly constraint: string;
  readonly path: string;
}

/** A before-create hook (spec p4/11 defines the hook fields; each case targets one rule). */
function hook(rule: Json): Json {
  return { key: 'check', collections: ['accounts'], events: ['beforeCreate'], ...rule };
}

const INVALID_MANIFESTS: readonly InvalidManifest[] = [
  {
    fixture: 'missing-id',
    change: ({ id: _id, ...rest }) => rest,
    constraint: 'required',
    path: '',
  },
  { fixture: 'bad-id', change: (m) => ({ ...m, id: 'Example' }), constraint: 'pattern', path: '/id' },
  { fixture: 'unknown-field', change: (m) => ({ ...m, metadata: {} }), constraint: 'additionalProperties', path: '/metadata' },
  { fixture: 'bad-version', change: (m) => ({ ...m, version: '1.0' }), constraint: 'pattern', path: '/version' },
  {
    fixture: 'bad-digest',
    change: (m) => ({ ...m, package: { ...(m.package as Json), sha256: String((m.package as Json).sha256).toUpperCase() } }),
    constraint: 'pattern',
    path: '/package/sha256',
  },
  {
    fixture: 'escaping-path',
    change: (m) => ({ ...m, package: { ...(m.package as Json), path: `../${PACKAGE_PATH}` } }),
    constraint: 'pattern',
    path: '/package/path',
  },
  {
    fixture: 'http-without-base-url',
    change: (m) => ({ ...m, actions: [{ key: 'go', runtime: 'http' }] }),
    constraint: 'baseUrlRequired',
    path: '/actions/0/runtime',
  },
  {
    fixture: 'wasm-without-entry',
    change: (m) => ({ ...m, hooks: [hook({ runtime: 'wasm' })] }),
    constraint: 'required',
    path: '/hooks/0',
  },
  {
    fixture: 'wasm-unknown-component',
    change: (m) => ({ ...m, hooks: [hook({ runtime: 'wasm', wasm: { component: 'nope' } })] }),
    constraint: 'wasmComponentUnknown',
    path: '/hooks/0/wasm/component',
  },
  {
    fixture: 'http-hook',
    change: (m) => ({ ...m, hooks: [hook({ runtime: 'http' })] }),
    constraint: 'enum',
    path: '/hooks/0/runtime',
  },
  {
    fixture: 'duplicate-action-key',
    change: (m, baseUrl) => ({ ...m, baseUrl, actions: [{ key: 'go' }, { key: 'go' }] }),
    constraint: 'unique',
    path: '/actions/1/key',
  },
  {
    fixture: 'action-timeout-too-long',
    change: (m, baseUrl) => ({ ...m, baseUrl, actions: [{ key: 'go', timeoutMs: 120_001 }] }),
    constraint: 'maxValue',
    path: '/actions/0/timeoutMs',
  },
];

test.describe('P4.01 module versions', forSlice('p4/01'), () => {
  const versions = new Versions();
  test.afterEach(async ({ request }) => {
    await versions.drop(request);
  });

  test('a tenant admin fetches a module version by URL, and every pinned file is fetched once without credentials', async ({
    request,
    moduleFixture,
  }) => {
    const published = publishModule(moduleFixture);
    const result = await fetchVersion(request, admin, published.url, published.manifestSha256);
    versions.add(admin, result);
    const stored = storedOf(result);
    expect(result.headers.location ?? '', show(result)).toContain(`${VERSIONS}/${stored.id}`);
    expectStored(stored, published, 'tenant');
    expect(stored.attributes.tier).toBe('tenant');

    const seen = published.space.requests();
    expect(seen.map((r) => r.path).sort()).toEqual(published.files.map((f) => `${published.space.prefix}${f.path}`).sort());
    for (const r of seen) {
      expect(r.method, r.path).toBe('GET');
      expect(r.query, r.path).toBe('');
      expect(r.headers.authorization, `${r.path} carries no credential`).toBeUndefined();
      expect(r.headers.cookie, `${r.path} carries no cookie`).toBeUndefined();
      expect(r.headers['kn-assertion'], `${r.path} carries no assertion`).toBeUndefined();
      expect(r.headers['accept-encoding'] ?? 'identity', r.path).toBe('identity');
    }

    const read = await call(request, admin, 'GET', `${VERSIONS}/${stored.id}`);
    expect(read.status, show(read)).toBe(200);
    expectStored(resourceOf(read), published, 'tenant');
    expect(resourceOf(read).attributes.manifest).toEqual(published.manifest);

    const [listed] = await versionsOf(request, admin, published.id);
    expect(listed?.id).toBe(stored.id);
    expect(listed?.attributes.manifest, 'a list leaves the manifest out').toBeUndefined();
    const sparse = await listVersions(request, admin, `filter[moduleId]=${published.id}&fields[module-versions]=moduleId,manifest`);
    expect(sparse.map((v) => v.attributes.manifest)).toEqual([published.manifest]);
  });

  test('the stored version answers with the fixture gone, and reads fetch nothing', async ({ request, moduleFixture }) => {
    const published = publishModule(moduleFixture);
    const result = await fetchVersion(request, admin, published.url);
    versions.add(admin, result);
    const stored = storedOf(result);
    const fetched = published.space.requests().length;
    published.space.forget();

    const read = await call(request, admin, 'GET', `${VERSIONS}/${stored.id}`);
    expect(read.status, show(read)).toBe(200);
    expectStored(resourceOf(read), published, 'tenant');
    expect((await versionsOf(request, admin, published.id)).map((v) => v.id)).toEqual([stored.id]);
    expect(published.space.requests().length, 'a read fetches nothing').toBe(fetched);
  });

  test('fetching the same bytes again answers 200 with the same version', async ({ request, moduleFixture }) => {
    const published = publishModule(moduleFixture);
    const first = await fetchVersion(request, admin, published.url);
    versions.add(admin, first);
    const again = await fetchVersion(request, admin, published.url);
    expect(storedOf(again, 200).id).toBe(storedOf(first).id);
    expect((await versionsOf(request, admin, published.id)).length).toBe(1);
  });

  test('the same version with other bytes is 409 MODULE_VERSION_EXISTS', async ({ request, moduleFixture }) => {
    const first = publishModule(moduleFixture);
    versions.add(admin, await fetchVersion(request, admin, first.url));
    const other = publishModule(moduleFixture, { id: first.id, name: 'Other bytes, same version' });

    expectError(await fetchVersion(request, admin, other.url), 409, 'MODULE_VERSION_EXISTS');
    const listed = await versionsOf(request, admin, first.id);
    expect(listed.map((v) => v.attributes.manifestSha256)).toEqual([first.manifestSha256]);
  });

  test('a package that differs from its digest is 422 MODULE_DIGEST_MISMATCH and nothing is stored', async ({
    request,
    moduleFixture,
  }) => {
    const id = moduleId();
    const tampered = `${packageDocument(id)} `;
    const published = publishModule(moduleFixture, { id, serve: { package: { body: tampered } } });

    const result = await fetchVersion(request, admin, published.url);
    versions.add(admin, result);
    const meta = metaOf(expectError(result, 422, 'MODULE_DIGEST_MISMATCH'));
    expect(meta.file).toBe(PACKAGE_PATH);
    expect(meta.expected).toBe(published.packageSha256);
    expect(meta.actual).not.toBe(published.packageSha256);
    expect(await versionsOf(request, admin, id)).toEqual([]);
  });

  test('a UI asset that differs from its SRI hash is 422 MODULE_DIGEST_MISMATCH', async ({ request, moduleFixture }) => {
    const published = publishModule(moduleFixture, { serve: { 'ui-asset': { body: 'export const tampered = 1;\n' } } });
    const asset = published.files.find((f) => f.kind === 'ui-asset');

    const result = await fetchVersion(request, admin, published.url);
    versions.add(admin, result);
    expect(metaOf(expectError(result, 422, 'MODULE_DIGEST_MISMATCH')).file).toBe(asset?.path);
    expect(await versionsOf(request, admin, published.id)).toEqual([]);
  });

  test("a manifest that differs from the caller's sha256 is 422 at /data/attributes/sha256", async ({ request, moduleFixture }) => {
    const published = publishModule(moduleFixture);

    const result = await fetchVersion(request, admin, published.url, '0'.repeat(64));
    versions.add(admin, result);
    const meta = metaOf(expectError(result, 422, 'MODULE_DIGEST_MISMATCH', '/data/attributes/sha256'));
    expect(meta.actual).toBe(published.manifestSha256);
    expect(published.space.requests().map((r) => r.path), 'only the manifest was fetched').toEqual([
      `${published.space.prefix}${MANIFEST_PATH}`,
    ]);
    expect(await versionsOf(request, admin, published.id)).toEqual([]);
  });

  test('a redirect is not followed: 502 MODULE_FETCH_FAILED REDIRECT', async ({ request, moduleFixture }) => {
    const target = publishModule(moduleFixture);
    const hop = moduleFixture.space('p4-01-hop');
    const url = hop.serve(MANIFEST_PATH, { status: 302, redirectTo: target.url });

    const result = await fetchVersion(request, admin, url);
    versions.add(admin, result);
    const meta = metaOf(expectError(result, 502, 'MODULE_FETCH_FAILED'));
    expect(meta.reason).toBe('REDIRECT');
    expect(meta.file).toBe(MANIFEST_PATH);
    expect(target.space.requests(), 'the redirect target is never fetched').toEqual([]);
  });

  test('a status other than 200 is 502 MODULE_FETCH_FAILED STATUS', async ({ request, moduleFixture }) => {
    const empty = moduleFixture.space('p4-01-missing');
    const missing = metaOf(expectError(await fetchVersion(request, admin, empty.url(MANIFEST_PATH)), 502, 'MODULE_FETCH_FAILED'));
    expect(missing).toMatchObject({ reason: 'STATUS', status: 404, file: MANIFEST_PATH });

    const broken = publishModule(moduleFixture, { serve: { package: { status: 500, body: 'unavailable' } } });
    const result = await fetchVersion(request, admin, broken.url);
    versions.add(admin, result);
    expect(metaOf(expectError(result, 502, 'MODULE_FETCH_FAILED'))).toMatchObject({ reason: 'STATUS', status: 500, file: PACKAGE_PATH });
  });

  test('a manifest that is not application/json is 502 MODULE_FETCH_FAILED CONTENT_TYPE', async ({ request, moduleFixture }) => {
    for (const contentType of ['text/html', null]) {
      const published = publishModule(moduleFixture);
      published.space.serve(MANIFEST_PATH, { body: published.manifestBody, contentType });
      const result = await fetchVersion(request, admin, published.url);
      versions.add(admin, result);
      expect(metaOf(expectError(result, 502, 'MODULE_FETCH_FAILED')), String(contentType)).toMatchObject({
        reason: 'CONTENT_TYPE',
        file: MANIFEST_PATH,
      });
    }
  });

  test('a compressed answer is 502 MODULE_FETCH_FAILED CONTENT_ENCODING', async ({ request, moduleFixture }) => {
    const published = publishModule(moduleFixture);
    published.space.serve(MANIFEST_PATH, {
      body: gzipSync(Buffer.from(published.manifestBody, 'utf8')),
      headers: { 'content-encoding': 'gzip' },
    });
    const result = await fetchVersion(request, admin, published.url);
    versions.add(admin, result);
    expect(metaOf(expectError(result, 502, 'MODULE_FETCH_FAILED'))).toMatchObject({ reason: 'CONTENT_ENCODING', file: MANIFEST_PATH });
  });

  test('a manifest over modules.manifest.max-bytes is TOO_LARGE, with or without Content-Length', async ({
    request,
    moduleFixture,
  }) => {
    for (const omitContentLength of [false, true]) {
      const space = moduleFixture.space('p4-01-large');
      const url = space.serve(MANIFEST_PATH, { filler: { bytes: MANIFEST_MAX_BYTES + 4096 }, omitContentLength });
      const result = await fetchVersion(request, admin, url);
      versions.add(admin, result);
      expect(metaOf(expectError(result, 502, 'MODULE_FETCH_FAILED')), `omitContentLength ${omitContentLength}`).toMatchObject({
        reason: 'TOO_LARGE',
        file: MANIFEST_PATH,
      });
    }
  });

  test('a package over modules.package.max-bytes is TOO_LARGE', async ({ request, moduleFixture }) => {
    const published = publishModule(moduleFixture, {
      serve: { package: { filler: { bytes: PACKAGE_MAX_BYTES + 4096 }, omitContentLength: true } },
    });
    const result = await fetchVersion(request, admin, published.url);
    versions.add(admin, result);
    expect(metaOf(expectError(result, 502, 'MODULE_FETCH_FAILED'))).toMatchObject({ reason: 'TOO_LARGE', file: PACKAGE_PATH });
    expect(await versionsOf(request, admin, published.id)).toEqual([]);
  });

  test('a manifest slower than modules.fetch.timeout-ms is TIMEOUT', async ({ request, moduleFixture }) => {
    test.setTimeout(4 * FETCH_TIMEOUT_MS + 60_000);
    const slow = publishModule(moduleFixture);
    slow.space.serve(MANIFEST_PATH, { body: slow.manifestBody, delayMs: FETCH_TIMEOUT_MS + 5_000 });
    const trickled = publishModule(moduleFixture);
    // The whole answer counts: headers at once, then 16 bytes a second.
    trickled.space.serve(MANIFEST_PATH, { body: trickled.manifestBody, trickle: { chunkBytes: 16, intervalMs: 1_000 } });
    expect(Buffer.byteLength(trickled.manifestBody) / 16).toBeGreaterThan(FETCH_TIMEOUT_MS / 1_000 + 5);

    for (const published of [slow, trickled]) {
      const result = await fetchVersion(request, admin, published.url);
      versions.add(admin, result);
      expect(metaOf(expectError(result, 502, 'MODULE_FETCH_FAILED'))).toMatchObject({ reason: 'TIMEOUT', file: MANIFEST_PATH });
    }
  });

  test('a URL that is not https, has userinfo, a query or a fragment is 400 format at /data/attributes/url', async ({
    request,
    moduleFixture,
  }) => {
    const space = moduleFixture.space('p4-01-url');
    const url = space.url(MANIFEST_PATH);
    const origin = new URL(url);
    const bad = [
      url.replace(/^https:/, 'http:'),
      `https://user:secret@${origin.host}${origin.pathname}`,
      `${url}?v=1`,
      `${url}#top`,
      origin.pathname,
      `${origin.origin}/${'a'.repeat(2049)}`,
    ];
    for (const value of bad) {
      expectError(await fetchVersion(request, admin, value), 400, 'format', '/data/attributes/url');
    }
    expectError(await fetchVersion(request, admin, url, 'ABC'), 400, 'format', '/data/attributes/sha256');
    expect(space.requests(), 'a refused request fetches nothing').toEqual([]);
  });

  test('a private address is 422 DESTINATION_BLOCKED, and only the allowed host:port passes', async ({ request, moduleFixture }) => {
    const published = publishModule(moduleFixture);
    const path = `${published.space.prefix}${MANIFEST_PATH}`;
    const blocked = [
      `https://127.0.0.1${path}`,
      `https://169.254.169.254${path}`,
      // The stack lists `module-fixture:8443` alone in net.egress.allowed-hosts (spec C24).
      `https://${new URL(published.url).hostname}:9443${path}`,
    ];
    for (const url of blocked) {
      expectError(await fetchVersion(request, admin, url), 422, 'DESTINATION_BLOCKED');
    }
    expect(published.space.requests()).toEqual([]);

    const allowed = await fetchVersion(request, admin, published.url);
    versions.add(admin, allowed);
    storedOf(allowed);
  });

  for (const invalid of INVALID_MANIFESTS) {
    test(`an invalid manifest is 422 INVALID_MANIFEST at its path: ${invalid.fixture}`, async ({ request, moduleFixture }) => {
      const id = moduleId();
      const baseUrl = `${moduleFixture.origin}/${id}/api`;
      const published = publishModule(moduleFixture, { id, manifest: (m) => invalid.change(m, baseUrl) });

      const result = await fetchVersion(request, admin, published.url);
      versions.add(admin, result);
      expect(result.status, show(result)).toBe(422);
      const errors = (Array.isArray(result.body.errors) ? result.body.errors : []) as { code?: string; meta?: Record<string, unknown> }[];
      const match = errors.find((e) => e.code === 'INVALID_MANIFEST' && metaOf(e).pointer === invalid.path);
      expect(match, `INVALID_MANIFEST at "${invalid.path}" in ${show(result)}`).toBeDefined();
      expect(metaOf(match ?? {}).constraint).toBe(invalid.constraint);
      expect(published.space.requests().map((r) => r.path), 'nothing past the manifest is fetched').toEqual([
        `${published.space.prefix}${MANIFEST_PATH}`,
      ]);
      expect(await versionsOf(request, admin, id)).toEqual([]);
    });
  }

  test('protocolVersion 1 is 422 UNSUPPORTED_PROTOCOL_VERSION', async ({ request, moduleFixture }) => {
    const published = publishModule(moduleFixture, { manifest: (m) => ({ ...m, protocolVersion: 1 }) });
    const result = await fetchVersion(request, admin, published.url);
    versions.add(admin, result);
    expect(metaOf(expectError(result, 422, 'UNSUPPORTED_PROTOCOL_VERSION')).pointer).toBe('/protocolVersion');
  });

  test('a tenant fetch of a platform or system tier is 422 TIER_NOT_ALLOWED', async ({ request, moduleFixture }) => {
    for (const tier of ['platform', 'system'] as const) {
      const published = publishModule(moduleFixture, { tier });
      const result = await fetchVersion(request, admin, published.url);
      versions.add(admin, result);
      expect(metaOf(expectError(result, 422, 'TIER_NOT_ALLOWED')).pointer, tier).toBe('/tier');
      expect(await versionsOf(request, admin, published.id)).toEqual([]);
    }
  });

  test('a native runtime is 422 RUNTIME_NOT_ALLOWED', async ({ request, moduleFixture }) => {
    const published = publishModule(moduleFixture, { manifest: (m) => ({ ...m, actions: [{ key: 'go', runtime: 'native' }] }) });
    const result = await fetchVersion(request, admin, published.url);
    versions.add(admin, result);
    expect(metaOf(expectError(result, 422, 'RUNTIME_NOT_ALLOWED')).pointer).toBe('/actions/0/runtime');
  });

  test('a kn- id is 422 MODULE_ID_RESERVED', async ({ request, moduleFixture }) => {
    const published = publishModule(moduleFixture, { id: moduleId('kn') });
    const result = await fetchVersion(request, admin, published.url);
    versions.add(admin, result);
    expect(metaOf(expectError(result, 422, 'MODULE_ID_RESERVED')).pointer).toBe('/id');
    expect(await versionsOf(request, admin, published.id)).toEqual([]);
  });

  test('a package whose package.json names another id is 422 INVALID_PACKAGE', async ({ request, moduleFixture }) => {
    const published = publishModule(moduleFixture, { packageId: moduleId() });
    const result = await fetchVersion(request, admin, published.url);
    versions.add(admin, result);
    expect(metaOf(expectError(result, 422, 'INVALID_PACKAGE')).file).toBe(PACKAGE_PATH);
    expect(await versionsOf(request, admin, published.id)).toEqual([]);
  });

  test('a tenant package with platform content is 422 INVALID_PACKAGE PLATFORM_CONTENT_NOT_ALLOWED', async ({
    request,
    moduleFixture,
  }) => {
    const published = publishModule(moduleFixture, {
      packageFiles: [{ path: 'platform/setting-definitions.json', content: '[]\n' }],
    });
    const result = await fetchVersion(request, admin, published.url);
    versions.add(admin, result);
    expect(metaOf(expectError(result, 422, 'INVALID_PACKAGE'))).toMatchObject({
      file: PACKAGE_PATH,
      problem: 'PLATFORM_CONTENT_NOT_ALLOWED',
    });
  });

  test('a UI bundle named for another module is 422 INVALID_UI_BUNDLE', async ({ request, moduleFixture }) => {
    const published = publishModule(moduleFixture, { uiName: moduleId() });
    const result = await fetchVersion(request, admin, published.url);
    versions.add(admin, result);
    expectError(result, 422, 'INVALID_UI_BUNDLE');
    expect(await versionsOf(request, admin, published.id)).toEqual([]);
  });

  test("tenant B neither reads nor lists tenant A's version, and fetches the same URL into its own store", async ({
    request,
    moduleFixture,
  }) => {
    const b = need(tenantB, 'TENANT_B_BASE_URL and TENANT_B_TOKEN are not set');
    const published = publishModule(moduleFixture);
    const ofA = await fetchVersion(request, admin, published.url);
    versions.add(admin, ofA);
    const a = storedOf(ofA);

    const read = await call(request, b, 'GET', `${VERSIONS}/${a.id}`);
    expect(read.status, show(read)).toBe(404);
    expect(await versionsOf(request, b, published.id)).toEqual([]);

    const ofB = await fetchVersion(request, b, published.url);
    versions.add(b, ofB);
    const own = storedOf(ofB);
    expect(own.id).not.toBe(a.id);
    expectStored(own, published, 'tenant');
    expect((await versionsOf(request, admin, published.id)).map((v) => v.id)).toEqual([a.id]);
  });

  test('a member is refused and an anonymous caller is 401', async ({ request, moduleFixture }) => {
    const published = publishModule(moduleFixture);
    const m = need(member, 'MEMBER_TOKEN is not set');
    const list = await call(request, m, 'GET', VERSIONS);
    expect(list.status, show(list)).toBe(403);
    const fetched = await fetchVersion(request, m, published.url);
    versions.add(m, fetched);
    expect(fetched.status, show(fetched)).toBe(403);
    for (const result of [await call(request, anonymous, 'GET', VERSIONS), await fetchVersion(request, anonymous, published.url)]) {
      expect(result.status, show(result)).toBe(401);
    }
    expect(published.space.requests()).toEqual([]);
  });

  test('a tenant admin deletes its own version; a registry version is 409 MODULE_VERSION_READ_ONLY', async ({
    request,
    moduleFixture,
  }) => {
    const published = publishModule(moduleFixture);
    const result = await fetchVersion(request, admin, published.url);
    versions.add(admin, result);
    const stored = storedOf(result);

    const deleted = await call(request, admin, 'DELETE', `${VERSIONS}/${stored.id}`);
    expect(deleted.status, show(deleted)).toBe(204);
    const gone = await call(request, admin, 'GET', `${VERSIONS}/${stored.id}`);
    expect(gone.status, show(gone)).toBe(404);

    const [seeded] = await versionsOf(request, admin, 'kn-shell');
    expect(seeded, 'the distribution seeds kn-shell').toBeDefined();
    expectError(await call(request, admin, 'DELETE', `${VERSIONS}/${seeded.id}`), 409, 'MODULE_VERSION_READ_ONLY');
  });

  test("the distribution's modules are seeded platform versions", async ({ request }) => {
    const platform = await listVersions(request, admin, 'filter[source]=platform');
    for (const [id, tier] of Object.entries(DISTRIBUTION)) {
      const seeded = platform.filter((v) => v.attributes.moduleId === id && v.attributes.origin === 'distribution');
      expect(seeded.length, `${id} is seeded once`).toBe(1);
      const attributes = seeded[0].attributes;
      expect(attributes).toMatchObject({ source: 'platform', tier, url: null, withdrawn: false });
      expect(String(attributes.manifestSha256)).toMatch(/^[0-9a-f]{64}$/);
      expect(String(attributes.packageSha256)).toMatch(/^[0-9a-f]{64}$/);
      const kinds = (Array.isArray(attributes.files) ? attributes.files : []).map((f) => (f as Json).kind);
      expect(kinds, id).toEqual(expect.arrayContaining(['manifest', 'package']));
    }
  });

  test('fetches past modules.fetch.max-per-minute are 429 MODULE_FETCH_TOO_SOON with Retry-After', async ({
    request,
    moduleFixture,
  }) => {
    const platform = need(platformAdmin, 'PLATFORM_BASE_URL and PLATFORM_TOKEN are not set');
    const key = 'modules.fetch.max-per-minute';
    const tenants = await call(request, admin, 'GET', '/api/tenants');
    expect(tenants.status, show(tenants)).toBe(200);
    const tenantId = resourcesOf(tenants)[0]?.id;
    const values = `/api/admin/tenants/${encodeURIComponent(String(tenantId))}/setting-values`;
    const found = await call(request, platform, 'GET', `${values}?filter[key]=${key}`);
    expect(found.status, show(found)).toBe(200);
    const before = resourcesOf(found).find((row) => row.attributes.key === key);

    const set = before === undefined
      ? await call(request, platform, 'POST', values, { data: { type: 'setting-values', attributes: { key, scope: 'tenant', value: 1 } } })
      : await call(request, platform, 'PATCH', `${values}/${before.id}`, { data: { type: 'setting-values', id: before.id, attributes: { value: 1 } } });
    expect([200, 201], show(set)).toContain(set.status);
    const valueId = resourceOf(set).id;
    try {
      const published = publishModule(moduleFixture);
      let refused: Awaited<ReturnType<typeof fetchVersion>> | undefined;
      // The new value reaches every replica through ConfigChanged; one fetch a minute is allowed.
      for (let attempt = 0; attempt < 10 && refused === undefined; attempt += 1) {
        const result = await fetchVersion(request, admin, published.url);
        versions.add(admin, result);
        if (result.status === 429) refused = result;
        else expect([200, 201], show(result)).toContain(result.status);
        if (refused === undefined) await sleep(500);
      }
      expect(refused, 'a fetch past the limit is refused').toBeDefined();
      if (refused === undefined) return;
      expectError(refused, 429, 'MODULE_FETCH_TOO_SOON');
      expect(Number(refused.headers['retry-after'])).toBeGreaterThan(0);
    } finally {
      const restore = before === undefined
        ? await call(request, platform, 'DELETE', `${values}/${valueId}`)
        : await call(request, platform, 'PATCH', `${values}/${before.id}`, {
            data: { type: 'setting-values', id: before.id, attributes: { value: before.attributes.value } },
          });
      expect([200, 204], show(restore)).toContain(restore.status);
    }
  });
});
