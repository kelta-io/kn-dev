/**
 * P4.08 module UI (kn-dev specs/p4/08-module-ui.md §6).
 *
 * Kelta Next only. Each case writes a module bundle by hand (support/ui.ts: one ES module that
 * registers its components through `@kn/shell-api`, its `ui-manifest.json`, and the package's
 * `components` rows) and serves it from the module fixture. Same-origin UI is for registered
 * versions only (spec C1), so most cases register the version in the platform registry as the
 * platform admin (`PLATFORM_*`) and install it in tenant A. Each case removes what it made: the
 * rows it wrote (views, routes, messages), the install, then the registry and tenant versions.
 *
 * The browser cases (`(browser)` in the title) also need the `UI_*` variables of
 * support/browser.ts and skip without them. One worker runs the file in order
 * (playwright.config.ts).
 */
import type { APIRequestContext, Page } from '@playwright/test';

import { admin, call, expectError, isRecord, member, need, platformAdmin, resourceOf, resourcesOf, show, tenantB, uniqueName, until, type ApiResult, type Client, type Resource } from '../support/api';
import {
  awaitInstall,
  blockersOf,
  dropVersionQuietly,
  installVersion,
  patchEnabled,
  planAndApply,
  planOf,
  section,
  uninstallQuietly,
  type Finding,
} from '../support/installs';
import type { ModuleFixture } from '../support/module-fixture.mjs';
import { REGISTRY, fetchVersion, metaOf, moduleId, publishModule, storedOf, type Json, type Published, type TreeFile } from '../support/modules';
import { browserConfigured, memberConfigured, recordCspViolations, recordRequests, signIn, test, uiPath, viewPath } from '../support/browser';
import { forSlice } from '../support/slices';
import { expect } from '../support/test';
import {
  DISCLOSURE,
  UI_MODULES,
  appOrigin,
  descriptorOf,
  fetchFile,
  hexOf,
  moduleBundleOf,
  publishUi,
  records,
  stampOf,
  uiDirectory,
  uiManifest,
  type ModuleUi,
  type UiOptions,
} from '../support/ui';

// ---------------------------------------------------------------------------------------------
// Cleanup
// ---------------------------------------------------------------------------------------------

/** What one case made, removed after it in reverse order; any outcome is accepted. */
class Made {
  private readonly installs: string[] = [];
  private readonly rows: { readonly path: string; readonly client: Client }[] = [];
  private readonly versions: string[] = [];
  private readonly registered: string[] = [];

  install(id: string): string {
    this.installs.push(id);
    return id;
  }

  /** A row the case wrote through the API at `path` (`/api/<type>/<id>`), as `client`. */
  row(path: string, client: Client = admin): void {
    this.rows.push({ path, client });
  }

  view(id: string, client: Client = admin): string {
    this.row(`/api/ui-views/${id}`, client);
    return id;
  }

  version(id: string): string {
    this.versions.push(id);
    return id;
  }

  registryVersion(id: string): string {
    this.registered.push(id);
    return id;
  }

  async drop(request: APIRequestContext): Promise<void> {
    // Rows first: an install whose component a view places cannot be uninstalled (spec C18).
    for (const { path, client } of this.rows.splice(0).reverse()) await call(request, client, 'DELETE', path);
    for (const id of this.installs.splice(0).reverse()) await uninstallQuietly(request, admin, id);
    for (const id of this.versions.splice(0).reverse()) await dropVersionQuietly(request, admin, id);
    if (platformAdmin !== null) {
      for (const id of this.registered.splice(0).reverse()) await call(request, platformAdmin, 'DELETE', `${REGISTRY}/${id}`);
    }
  }
}

let made = new Made();

test.beforeEach(() => {
  made = new Made();
});

test.afterEach(async ({ request }) => {
  await made.drop(request);
});

// ---------------------------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------------------------

/** The platform admin, or a skip: same-origin UI is for registry versions only (spec C1). */
function operator(): Client {
  return need(platformAdmin, 'needs PLATFORM_BASE_URL and PLATFORM_TOKEN: only a registered version runs same-origin');
}

/** Skips a browser case unless its variables are set. */
function needBrowser(): void {
  test.skip(!browserConfigured(), 'needs UI_BASE_URL, UI_TENANT_SLUG, UI_USERNAME and UI_PASSWORD (support/browser.ts)');
}

interface Registered {
  readonly published: Published;
  readonly ui: ModuleUi;
  readonly versionId: string;
  /** The registration's document `meta` (spec C2: `disclosure`). */
  readonly meta: Record<string, unknown>;
}

type PublishOptions = UiOptions & { readonly packageFiles?: readonly TreeFile[]; readonly name?: string };

/** Serves a version of module `id` with a hand-written UI and registers it (spec p4/01 C18). */
async function register(
  request: APIRequestContext,
  fixture: ModuleFixture,
  platform: Client,
  id: string,
  version = '1.0.0',
  options: PublishOptions = {},
): Promise<Registered> {
  const { published, ui } = publishUi(fixture, id, version, { label: 'p408-registered', ...options });
  const result = await fetchVersion(request, platform, published.url, undefined, REGISTRY);
  const versionId = made.registryVersion(storedOf(result).id);
  return { published, ui, versionId, meta: isRecord(result.body.meta) ? result.body.meta : {} };
}

/** Installs `versionId` in tenant A and waits until it is active; returns the install's id. */
async function install(request: APIRequestContext, versionId: string): Promise<string> {
  const installId = made.install(await installVersion(request, admin, versionId));
  await awaitInstall(request, admin, installId, (attributes) => attributes.status === 'active');
  return installId;
}

/** Registers and installs a version of a fresh module with one block `widget`. */
async function installedWidget(
  request: APIRequestContext,
  fixture: ModuleFixture,
  options: PublishOptions = {},
): Promise<Registered & { readonly installId: string; readonly key: string }> {
  const id = moduleId();
  const registered = await register(request, fixture, operator(), id, '1.0.0', options);
  const installId = await install(request, registered.versionId);
  return { ...registered, installId, key: `${id}.widget` };
}

/** A view definition (spec p2/29): a heading node, then `nodes`. */
function definition(nodes: readonly Json[]): Json {
  const heading: Json = {
    kind: 'component',
    id: 'heading',
    type: 'kn.page-header',
    componentVersion: '1.0.0',
    props: { title: 'Module UI' },
    slots: {},
    events: {},
  };
  return { schemaVersion: 1, state: {}, sources: {}, actions: {}, nodes: [heading, ...nodes] };
}

/** A node `mod` that places component `key` with `props`. */
function moduleNode(key: string, props: Json = { label: 'from the view' }): Json {
  return { kind: 'component', id: 'mod', type: key, componentVersion: '1.0.0', props, slots: {}, events: {} };
}

/** A natural key in the `ui-views.name` grammar no other case or run uses. */
function viewName(prefix = 'acc'): string {
  return `${prefix}.${uniqueName('p408').replaceAll('_', '-')}`;
}

/** `POST /api/ui-views` as `client`; asserts nothing, and hands a view it created to cleanup. */
async function postView(request: APIRequestContext, client: Client, name: string, nodes: readonly Json[]): Promise<ApiResult> {
  const result = await call(request, client, 'POST', '/api/ui-views', {
    data: {
      type: 'ui-views',
      attributes: { name, displayName: 'Acceptance module UI', active: true, published: true, requiredPermission: null, definition: definition(nodes) },
    },
  });
  if (result.status === 201) made.view(resourceOf(result).id, client);
  return result;
}

/** Creates a published view of tenant A holding `nodes`; returns its id and name. */
async function createView(request: APIRequestContext, nodes: readonly Json[]): Promise<{ id: string; name: string }> {
  const name = viewName();
  const result = await postView(request, admin, name, nodes);
  expect(result.status, show(result)).toBe(201);
  return { id: resourceOf(result).id, name };
}

/** A `ui-views` package row: a published view holding only the heading. */
function packageView(name: string): Json {
  // An item form: no `requiredPermission` member rather than null (its type schema says string).
  return { name, displayName: 'Acceptance module view', active: true, published: true, definition: definition([]) };
}

/** A `ui-routes` row (spec p2/33) that opens view `view` at `path`. */
function packageRoute(name: string, path: string, view: string): Json {
  return { name, path, area: 'app', chrome: 'app', title: 'Acceptance module page', enabled: true, sortOrder: 0, target: { kind: 'view', ref: view } };
}

/** A `ui-messages` row (spec p2/41) of app copy. */
function packageMessage(key: string): Json {
  return { key, locale: 'en', area: 'app', text: 'Acceptance copy' };
}

/** Asserts a `422 VIEW_INVALID` with `meta.diagnostic` (spec p2/29). */
function expectViewDiagnostic(result: ApiResult, diagnostic: string): void {
  expect(result.status, show(result)).toBe(422);
  const errors = Array.isArray(result.body.errors) ? result.body.errors.filter(isRecord) : [];
  const found = errors.find((error) => error.code === 'VIEW_INVALID' && isRecord(error.meta) && error.meta.diagnostic === diagnostic);
  expect(found, `${diagnostic} in ${show(result)}`).toBeDefined();
}

function expectFinding(found: readonly Finding[], code: string, meta: Json = {}, pointer?: string): Finding {
  const match = found.find(
    (finding) =>
      finding.code === code &&
      (pointer === undefined || finding.pointer === pointer) &&
      Object.entries(meta).every(([key, value]) => JSON.stringify(finding.meta?.[key]) === JSON.stringify(value)),
  );
  expect(match, `${code} ${JSON.stringify(meta)} in ${JSON.stringify(found)}`).toBeDefined();
  return match as Finding;
}

/** A blocker `MODULE_UI_INVALID` at `/ui` with `meta.problem` (spec C15, Annex D). */
function expectUiProblem(found: readonly Finding[], problem: string, meta: Json = {}): Finding {
  return expectFinding(found, 'MODULE_UI_INVALID', { problem, ...meta }, '/ui');
}

/** The tenant's `components` row of `key`, or null (spec C16). */
async function componentRow(request: APIRequestContext, client: Client, key: string): Promise<Resource | null> {
  const listed = await call(request, client, 'GET', `/api/components?filter[key][eq]=${encodeURIComponent(key)}`);
  expect(listed.status, show(listed)).toBe(200);
  return resourcesOf(listed)[0] ?? null;
}

/** The SRI form of a lowercase hex SHA-256. */
function sriOfHex(hex: string): string {
  return `sha256-${Buffer.from(hex, 'hex').toString('base64')}`;
}

/** Counts the documents the page loads from now on (a reload is one more; a route change is none). */
function countDocuments(page: Page): { readonly count: () => number } {
  let documents = 0;
  page.on('load', () => {
    documents += 1;
  });
  return { count: () => documents };
}

/** The module bundle of `id` in `client`'s manifest, polled until `present` holds (default 30 s). */
async function awaitBundle(request: APIRequestContext, client: Client, id: string, present: boolean): Promise<Resource | undefined> {
  const read = await until(
    () => uiManifest(request, client),
    (result) => (moduleBundleOf(result, id) !== undefined) === present,
    30_000,
  );
  const found = moduleBundleOf(read, id);
  expect(found !== undefined, `${id} in ${client.label}'s manifest: ${show(read)}`).toBe(present);
  return found;
}

test.describe('P4.08 module UI', forSlice('p4/08'), () => {
  // ---------------------------------------------------------------------------------------------
  // Serving (spec C3–C5, Annex B)
  // ---------------------------------------------------------------------------------------------

  test("a registered version's UI is served from the app origin, immutable, without a session", async ({ request, moduleFixture }) => {
    // spec C3, C4, C5, R1
    const platform = operator();
    const id = moduleId();
    const { published, ui } = await register(request, moduleFixture, platform, id);
    const base = `${appOrigin(admin)}${uiDirectory(published)}`;

    const manifest = await fetchFile(request, `${base}ui-manifest.json`);
    expect(manifest.status).toBe(200);
    expect(manifest.body).toBe(ui.bundle.manifest);
    expect(manifest.headers['content-type']).toBe('application/json');
    expect(manifest.headers['cache-control']).toBe('public, max-age=31536000, immutable');
    expect(manifest.headers.etag).toBe(`"${published.uiSha256}"`);
    expect(manifest.headers['x-content-type-options']).toBe('nosniff');
    expect(manifest.headers['content-security-policy']).toContain("default-src 'none'");
    expect(manifest.headers['content-encoding']).toBeUndefined();

    const asset = ui.bundle.assets[0];
    const assetUrl = `${base}${asset.path}`;
    const served = await fetchFile(request, assetUrl);
    expect(served.status).toBe(200);
    expect(served.body).toBe(asset.body);
    expect(served.headers['content-type']).toBe('text/javascript; charset=utf-8');
    expect(served.headers['cache-control']).toBe('public, max-age=31536000, immutable');
    expect(served.headers.etag).toBe(`"${hexOf(asset.body)}"`);
    expect(served.headers['content-length']).toBe(String(Buffer.byteLength(asset.body, 'utf8')));

    const revalidated = await fetchFile(request, assetUrl, 'GET', { 'If-None-Match': `"${hexOf(asset.body)}"` });
    expect(revalidated.status).toBe(304);
    expect(revalidated.body).toBe('');

    const head = await fetchFile(request, assetUrl, 'HEAD');
    expect(head.status).toBe(200);
    expect(head.headers['content-type']).toBe('text/javascript; charset=utf-8');
    expect(head.headers.etag).toBe(`"${hexOf(asset.body)}"`);
  });

  test('only pinned files are served: another digest, an unlisted path and index.html are 404', async ({ request, moduleFixture }) => {
    // spec C3, Annex B
    const platform = operator();
    const id = moduleId();
    const { published } = await register(request, moduleFixture, platform, id);
    const origin = appOrigin(admin);
    const directory = uiDirectory(published);
    const misses = [
      `${UI_MODULES}${id}/${'0'.repeat(64)}/ui-manifest.json`,
      `${UI_MODULES}${moduleId()}/${published.uiSha256}/ui-manifest.json`,
      `${UI_MODULES}${id}/${String(published.uiSha256).toUpperCase()}/ui-manifest.json`,
      `${directory}assets/nothing-00000000.js`,
      `${directory}assets/..%2Fui-manifest.json`,
      `${directory}index.html`,
      `${directory}kn-module.json`,
      directory,
    ];
    for (const path of misses) {
      const answer = await fetchFile(request, `${origin}${path}`);
      expect(answer.status, path).toBe(404);
      expect(answer.headers['cache-control'], path).toBe('no-store');
      expect(answer.body, path).toBe('');
    }
    const posted = await fetchFile(request, `${origin}${directory}ui-manifest.json`, 'POST');
    expect(posted.status).toBe(405);
  });

  test("a tenant version's UI has no URL on the app origin", async ({ request, moduleFixture }) => {
    // spec C1 (a), C3. The registered version is the control: the route serves it, so the 404s
    // below are the tenant digest refused, not a route that serves nothing.
    const origin = appOrigin(admin);
    const registered = await register(request, moduleFixture, operator(), moduleId());
    const control = await fetchFile(request, `${origin}${uiDirectory(registered.published)}ui-manifest.json`);
    expect(control.status, 'the registered version is served').toBe(200);

    const id = moduleId();
    const { published, ui } = publishUi(moduleFixture, id, '1.0.0', { label: 'p408-tenant' });
    const stored = storedOf(await fetchVersion(request, admin, published.url));
    made.version(stored.id);
    expect(stored.attributes.source).toBe('tenant');
    expect(stored.attributes.uiSha256).toBe(published.uiSha256);
    expect(published.uiSha256).not.toBe(registered.published.uiSha256);
    // Under its own id, and under the registered module's id.
    for (const directory of [`${UI_MODULES}${id}/${published.uiSha256}/`, `${UI_MODULES}${registered.published.id}/${published.uiSha256}/`]) {
      for (const path of ['ui-manifest.json', ui.bundle.assets[0].path]) {
        const answer = await fetchFile(request, `${origin}${directory}${path}`);
        expect(answer.status, `${directory}${path}`).toBe(404);
        expect(answer.body, `${directory}${path}`).toBe('');
      }
    }
  });

  test('module ids kn, core, shell, tenant and label are reserved', async ({ request, moduleFixture }) => {
    // spec C24
    for (const id of ['kn', 'core', 'shell', 'tenant', 'label']) {
      const published = publishModule(moduleFixture, { id, ui: false, label: `p408-${id}` });
      const fetched = await fetchVersion(request, admin, published.url);
      if (fetched.status === 201) made.version(resourceOf(fetched).id);
      expect(metaOf(expectError(fetched, 422, 'MODULE_ID_RESERVED')).pointer, id).toBe('/id');
      if (platformAdmin !== null) {
        const registered = await fetchVersion(request, platformAdmin, published.url, undefined, REGISTRY);
        if (registered.status === 201) made.registryVersion(resourceOf(registered).id);
        expect(metaOf(expectError(registered, 422, 'MODULE_ID_RESERVED')).pointer, id).toBe('/id');
      }
    }
  });

  // ---------------------------------------------------------------------------------------------
  // The plan's UI checks (spec C1, C2, C13–C15, Annex D)
  // ---------------------------------------------------------------------------------------------

  test("a registered version's UI runs same-origin, and a tenant version's stays a blocker", async ({ request, moduleFixture }) => {
    // spec C1, C2, C15
    const platform = operator();
    const id = moduleId();
    const registered = await register(request, moduleFixture, platform, id);
    // Registration is the trust decision for every tenant (C2): the operator is told its reach.
    expect(registered.meta.disclosure).toBe(DISCLOSURE);
    const plan = await planOf(request, admin, { operation: 'install', versionId: registered.versionId });
    expect(blockersOf(plan), show(plan)).toEqual([]);
    expect(section(plan, 'consent').ui).toMatchObject({
      sha256: registered.published.uiSha256,
      runs: 'same-origin',
      components: [{ key: `${id}.widget`, displayName: `Acceptance ${id}.widget`, placements: ['view'] }],
      disclosure: DISCLOSURE,
    });

    const tenantId = moduleId();
    const { published } = publishUi(moduleFixture, tenantId, '1.0.0', { label: 'p408-tenant-plan' });
    const stored = made.version(storedOf(await fetchVersion(request, admin, published.url)).id);
    const refused = blockersOf(await planOf(request, admin, { operation: 'install', versionId: stored }));
    // A tenant version's UI runs isolated (spec p4/14 C17, which replaced this slice's blocker):
    // a same-origin bundle, which shares the shell's modules, is refused by I4.
    expectFinding(refused, 'MODULE_UI_INVALID', { problem: 'ISOLATED_SHARED' }, '/ui');
    expect(refused.filter((finding) => finding.code === 'MODULE_CAPABILITY_UNSUPPORTED')).toEqual([]);
  });

  test('a bundle that does not fit the shell is a blocker for each problem', async ({ request, moduleFixture }) => {
    // spec C14, C15, Annex D U1–U9
    const platform = operator();

    const bundleId = moduleId();
    const stray = `${moduleId()}.stray`;
    const bundle = await register(request, moduleFixture, platform, bundleId, '1.0.0', {
      components: [{ name: 'widget' }, { name: 'paged', exposeKind: 'page' }, { name: 'stray', key: stray, described: false }],
      shared: (shared) => ({
        ...shared,
        react: { range: '^1.0', imports: ['lazy', 'useState'] },
        'react/jsx-runtime': { range: '^9.0', imports: ['jsx'] },
        'react-dom': { range: '^1.0', imports: ['createPortal'] },
      }),
    });
    const bundleBlockers = blockersOf(await planOf(request, admin, { operation: 'install', versionId: bundle.versionId }));
    expectUiProblem(bundleBlockers, 'EXPOSE_KIND', { key: `${bundleId}.paged` });
    expectUiProblem(bundleBlockers, 'EXPOSE_KEY', { key: stray });
    expectUiProblem(bundleBlockers, 'SHARED_SPECIFIER', { specifier: 'react-dom' });
    expectUiProblem(bundleBlockers, 'SHARED_NAME', { specifier: 'react', names: ['lazy'] });
    const range = expectUiProblem(bundleBlockers, 'SHARED_RANGE', { specifier: 'react/jsx-runtime', range: '^9.0' });
    expect(typeof range.meta?.surfaceVersion).toBe('string');

    const descriptorId = moduleId();
    const descriptors = await register(request, moduleFixture, platform, descriptorId, '1.0.0', {
      components: [
        { name: 'widget' },
        { name: 'nodesc', described: false },
        { name: 'nocode', exposed: false },
        { name: 'routed', descriptor: (row) => ({ ...row, placements: ['view', 'route'] }) },
        { name: 'mixed', descriptor: (row) => ({ ...row, placements: ['view', 'record-action'] }) },
        { name: 'nowhere', descriptor: (row) => ({ ...row, placements: [] }) },
        { name: 'act', kind: 'action', descriptor: (row) => ({ ...row, placements: ['view'] }) },
        { name: 'coded', descriptor: (row) => ({ ...row, bundle: 'setup' }) },
      ],
    });
    const descriptorBlockers = blockersOf(await planOf(request, admin, { operation: 'install', versionId: descriptors.versionId }));
    expectUiProblem(descriptorBlockers, 'DESCRIPTOR_MISSING', { key: `${descriptorId}.nodesc` });
    expectUiProblem(descriptorBlockers, 'EXPOSE_MISSING', { key: `${descriptorId}.nocode`, file: 'records/components.json' });
    for (const name of ['routed', 'mixed', 'nowhere', 'act']) {
      expectUiProblem(descriptorBlockers, 'PLACEMENT', { key: `${descriptorId}.${name}` });
    }
    expectUiProblem(descriptorBlockers, 'DESCRIPTOR_CODE', { key: `${descriptorId}.coded` });
    const fine = descriptorBlockers.filter((finding) => finding.meta?.key === `${descriptorId}.widget`);
    expect(fine, 'the valid widget has no blocker').toEqual([]);

    // Components with no UI at all, from a tenant's own version (U7 applies to either source).
    const bare = moduleId();
    const published = publishModule(moduleFixture, {
      id: bare,
      ui: false,
      label: 'p408-bare',
      packageFiles: [records('components', [descriptorOf(`${bare}.widget`)])],
    });
    const stored = made.version(storedOf(await fetchVersion(request, admin, published.url)).id);
    expectUiProblem(blockersOf(await planOf(request, admin, { operation: 'install', versionId: stored })), 'EXPOSE_MISSING', {
      key: `${bare}.widget`,
    });
  });

  test("package names outside the module's namespace are blockers", async ({ request, moduleFixture }) => {
    // spec C13
    const id = moduleId();
    const own = `${id}.home`;
    const foreign = viewName('acc');
    const foreignRoute = `tenant.${id}`;
    const elsewhere = `${id}.elsewhere`;
    const published = publishModule(moduleFixture, {
      id,
      ui: false,
      label: 'p408-names',
      packageFiles: [
        records('ui-views', [packageView(own), packageView(foreign)]),
        records('ui-routes', [packageRoute(own, `/m/${id}`, own), packageRoute(foreignRoute, `/m/${id}/x`, own), packageRoute(elsewhere, `/acc-${id}`, own)]),
        records('ui-messages', [packageMessage(`module.${id}.title`), packageMessage('tenant.acc-title')]),
        records('components', [descriptorOf('kn.acc-stolen')]),
      ],
    });
    const stored = made.version(storedOf(await fetchVersion(request, admin, published.url)).id);
    const blockers = blockersOf(await planOf(request, admin, { operation: 'install', versionId: stored }));
    expectFinding(blockers, 'MODULE_NAME_NOT_ALLOWED', { type: 'ui-views', key: foreign, file: 'records/ui-views.json' });
    expectFinding(blockers, 'MODULE_NAME_NOT_ALLOWED', { type: 'ui-routes', key: foreignRoute, file: 'records/ui-routes.json' });
    expectFinding(blockers, 'MODULE_NAME_NOT_ALLOWED', { type: 'ui-routes', key: elsewhere, file: 'records/ui-routes.json' });
    // A ui-messages item's key is its natural key, (key, locale), joined: `<key>:<locale>`.
    expectFinding(blockers, 'MODULE_NAME_NOT_ALLOWED', { type: 'ui-messages', key: 'tenant.acc-title:en', file: 'records/ui-messages.json' });
    expectFinding(blockers, 'MODULE_NAME_NOT_ALLOWED', { type: 'components', key: 'kn.acc-stolen', file: 'records/components.json' });
    for (const key of [own, `module.${id}.title:en`]) {
      expect(blockers.filter((finding) => finding.meta?.key === key), `${key} is in the namespace`).toEqual([]);
    }
    expect(blockers.filter((finding) => finding.code === 'PACKAGE_TYPE_NOT_ALLOWED'), 'ui types are package-writable').toEqual([]);
  });

  test("a module's apply writes its namespace, and the tenant's own writes there are refused", async ({ request, moduleFixture }) => {
    // spec C13, R12: the module's page is its view at its route, and its copy is its messages.
    const id = moduleId();
    const home = `${id}.home`;
    const title = `module.${id}.title`;
    const published = publishModule(moduleFixture, {
      id,
      ui: false,
      label: 'p408-namespace',
      packageFiles: [
        records('ui-views', [packageView(home)]),
        records('ui-routes', [packageRoute(home, `/m/${id}`, home)]),
        records('ui-messages', [packageMessage(title)]),
      ],
    });
    const stored = made.version(storedOf(await fetchVersion(request, admin, published.url)).id);
    await install(request, stored);

    const messages = await call(request, admin, 'GET', `/api/ui-messages?filter[key][eq]=${encodeURIComponent(title)}`);
    expect(messages.status, show(messages)).toBe(200);
    expect(resourcesOf(messages).map((row) => row.attributes.text)).toEqual(['Acceptance copy']);
    const routes = await call(request, admin, 'GET', `/api/ui-routes?filter[name][eq]=${encodeURIComponent(home)}`);
    expect(routes.status, show(routes)).toBe(200);
    expect(resourcesOf(routes).map((row) => row.attributes.path)).toEqual([`/m/${id}`]);

    const message = await call(request, admin, 'POST', '/api/ui-messages', {
      data: { type: 'ui-messages', attributes: { key: `module.${id}.mine`, locale: 'en', text: 'Mine' } },
    });
    if (message.status === 201) made.row(`/api/ui-messages/${resourceOf(message).id}`);
    expectError(message, 400, 'messageKeyReserved', '/data/attributes/key');
    const route = await call(request, admin, 'POST', '/api/ui-routes', {
      data: { type: 'ui-routes', attributes: packageRoute(`${id}.mine`, `/m/${id}/mine`, home) },
    });
    if (route.status === 201) made.row(`/api/ui-routes/${resourceOf(route).id}`);
    expectError(route, 400, 'routeNameReserved', '/data/attributes/name');
  });

  // ---------------------------------------------------------------------------------------------
  // The catalog and the manifest (spec C7, C16)
  // ---------------------------------------------------------------------------------------------

  test("an install adds its components to the tenant's catalog only", async ({ request, moduleFixture }) => {
    // spec C16, R9
    const installed = await installedWidget(request, moduleFixture);
    const row = await componentRow(request, admin, installed.key);
    expect(row, `${installed.key} in the catalog`).not.toBeNull();
    expect(row?.attributes).toMatchObject({ key: installed.key, placements: ['view'], codeExport: null });
    const edited = await call(request, admin, 'PATCH', `/api/components/${row?.id}`, {
      data: { type: 'components', id: row?.id, attributes: { displayName: 'Edited by a tenant' } },
    });
    expect([403, 409, 422], `a host row is read-only: ${show(edited)}`).toContain(edited.status);
    if (tenantB !== null) expect(await componentRow(request, tenantB, installed.key)).toBeNull();
  });

  test("every signed-in user's UI manifest lists the bundle until it is disabled or uninstalled", async ({ request, moduleFixture }) => {
    // spec C7, R3, R10
    const installed = await installedWidget(request, moduleFixture);
    const id = installed.published.id;
    const bundle = await awaitBundle(request, admin, id, true);
    expect(bundle?.id).toBe(installed.installId);
    expect(bundle?.attributes).toEqual({
      moduleId: id,
      version: '1.0.0',
      manifest: `${uiDirectory(installed.published)}ui-manifest.json`,
      integrity: sriOfHex(String(installed.published.uiSha256)),
      exposes: {
        [installed.key]: {
          kind: 'block',
          contract: {
            version: '1.0.0',
            props: { type: 'object', properties: { label: { type: 'string', maxLength: 80 } }, additionalProperties: false },
            slots: [],
            events: [],
          },
        },
      },
    });
    if (member !== null) expect((await awaitBundle(request, member, id, true))?.attributes).toEqual(bundle?.attributes);
    if (tenantB !== null) expect(moduleBundleOf(await uiManifest(request, tenantB), id)).toBeUndefined();

    expect((await patchEnabled(request, admin, installed.installId, false)).status).toBe(200);
    await awaitBundle(request, admin, id, false);
    expect((await patchEnabled(request, admin, installed.installId, true)).status).toBe(200);
    await awaitBundle(request, admin, id, true);

    await planAndApply(request, admin, { operation: 'uninstall', installId: installed.installId }, true);
    await awaitBundle(request, admin, id, false);
  });

  test("the UI manifest's stamp moves with each install change", async ({ request, moduleFixture }) => {
    // spec C7 (the stamp, spec p2/33 R25)
    const id = moduleId();
    const registered = await register(request, moduleFixture, operator(), id);
    const before = stampOf(await uiManifest(request, admin));
    const installId = await install(request, registered.versionId);
    await awaitBundle(request, admin, id, true);
    const installed = stampOf(await uiManifest(request, admin));
    expect(installed).not.toBe(before);
    expect((await patchEnabled(request, admin, installId, false)).status).toBe(200);
    await awaitBundle(request, admin, id, false);
    expect(stampOf(await uiManifest(request, admin))).not.toBe(installed);
  });

  // ---------------------------------------------------------------------------------------------
  // Placing module components (spec C13, C14, C17, C18)
  // ---------------------------------------------------------------------------------------------

  test('a tenant view places a module component, and its props are validated', async ({ request, moduleFixture }) => {
    // spec C13, C14 (spec p2/29's validation applies to module components)
    const installed = await installedWidget(request, moduleFixture, {
      components: [{ name: 'widget' }, { name: 'resend', kind: 'action' }],
    });
    const view = await createView(request, [moduleNode(installed.key)]);
    const rendered = await call(request, admin, 'GET', `/api/ui-views/${encodeURIComponent(view.name)}/render`);
    expect(rendered.status, show(rendered)).toBe(200);

    expectViewDiagnostic(await postView(request, admin, viewName(), [moduleNode(installed.key, { label: 42 })]), 'VIEW_PROP_INVALID');
    expectViewDiagnostic(await postView(request, admin, viewName(), [moduleNode(installed.key, { tone: 'loud' })]), 'VIEW_PROP_UNKNOWN');
    expectViewDiagnostic(
      await postView(request, admin, viewName(), [moduleNode(`${installed.published.id}.resend`, {})]),
      'VIEW_COMPONENT_PLACEMENT',
    );
    if (tenantB !== null) {
      expectViewDiagnostic(await postView(request, tenantB, viewName(), [moduleNode(installed.key)]), 'VIEW_COMPONENT_UNKNOWN');
    }
  });

  test('an upgrade that breaks a kept component is blocked, and one that adds a key shows the new bundle', async ({ request, moduleFixture }) => {
    // spec C17, R2
    const platform = operator();
    const id = moduleId();
    const first = await register(request, moduleFixture, platform, id, '1.0.0');
    const installId = await install(request, first.versionId);
    const key = `${id}.widget`;

    const removedProp = await register(request, moduleFixture, platform, id, '2.0.0', {
      components: [
        {
          name: 'widget',
          descriptor: (row) => ({ ...row, version: '2.0.0', propsSchema: { type: 'object', properties: {}, additionalProperties: false } }),
        },
      ],
    });
    const removed = blockersOf(await planOf(request, admin, { operation: 'upgrade', installId, versionId: removedProp.versionId }));
    expectFinding(removed, 'MODULE_COMPONENT_BREAKING', { key });

    const unversioned = await register(request, moduleFixture, platform, id, '1.1.0', {
      components: [
        {
          name: 'widget',
          descriptor: (row) => ({
            ...row,
            propsSchema: {
              type: 'object',
              properties: { label: { type: 'string', maxLength: 80 }, tone: { type: 'string', maxLength: 20 } },
              additionalProperties: false,
            },
          }),
        },
      ],
    });
    const same = blockersOf(await planOf(request, admin, { operation: 'upgrade', installId, versionId: unversioned.versionId }));
    expectFinding(same, 'MODULE_COMPONENT_BREAKING', { key });

    const newKey = await register(request, moduleFixture, platform, id, '1.2.0', {
      components: [
        { name: 'widget' },
        { name: 'widget-v2', descriptor: (row) => ({ ...row, propsSchema: { type: 'object', properties: {}, additionalProperties: false } }) },
      ],
    });
    const plan = await planOf(request, admin, { operation: 'upgrade', installId, versionId: newKey.versionId });
    expect(blockersOf(plan), show(plan)).toEqual([]);
    // R2: the plan shows the bundle changed (spec p4/03 C25: a new UI bundle is a widening).
    expect(newKey.published.uiSha256).not.toBe(first.published.uiSha256);
    const consent = section(plan, 'consent');
    expect(isRecord(consent.ui) ? consent.ui.sha256 : null).toBe(newKey.published.uiSha256);
    const widened = Array.isArray(consent.widened) ? consent.widened.filter(isRecord) : [];
    expect(widened.some((entry) => entry.kind === 'ui'), JSON.stringify(consent.widened)).toBe(true);
  });

  test("an uninstall is blocked while a tenant view places the module's component", async ({ request, moduleFixture }) => {
    // spec C18
    const installed = await installedWidget(request, moduleFixture);
    const view = await createView(request, [moduleNode(installed.key)]);

    const uninstall = blockersOf(await planOf(request, admin, { operation: 'uninstall', installId: installed.installId, removeData: true }));
    const inUse = expectFinding(uninstall, 'MODULE_ROW_IN_USE', { type: 'components', key: installed.key });
    expect(inUse.meta?.dependants).toEqual(expect.arrayContaining([{ type: 'ui-views', key: view.name }]));

    const dropping = await register(request, moduleFixture, operator(), installed.published.id, '1.1.0', {
      components: [{ name: 'other' }],
    });
    const upgrade = blockersOf(await planOf(request, admin, { operation: 'upgrade', installId: installed.installId, versionId: dropping.versionId }));
    expectFinding(upgrade, 'MODULE_ROW_IN_USE', { type: 'components', key: installed.key });

    expect((await call(request, admin, 'DELETE', `/api/ui-views/${view.id}`)).status).toBe(204);
    const freed = blockersOf(await planOf(request, admin, { operation: 'uninstall', installId: installed.installId, removeData: true }));
    expect(freed.filter((finding) => finding.code === 'MODULE_ROW_IN_USE')).toEqual([]);
  });

  // ---------------------------------------------------------------------------------------------
  // The shell (spec C11)
  // ---------------------------------------------------------------------------------------------

  test('the import map scopes /ui/modules/ to module facades and a refusal stub', async ({ request }) => {
    // spec C11, Annex F B4
    const page = await fetchFile(request, `${admin.base}/`, 'GET', { Accept: 'text/html' });
    expect(page.status).toBe(200);
    const maps = [...page.body.matchAll(/<script type="importmap"[^>]*>([\s\S]*?)<\/script>/g)];
    expect(maps.length, 'one inline import map').toBe(1);
    const text = maps[0][1];
    expect(page.headers['content-security-policy']).toContain(`'sha256-${Buffer.from(hexOf(text), 'hex').toString('base64')}'`);

    const map = JSON.parse(text) as { imports: Record<string, string>; scopes?: Record<string, Record<string, string>> };
    expect(Object.keys(map.scopes ?? {})).toEqual([UI_MODULES]);
    const scope = (map.scopes ?? {})[UI_MODULES];
    expect(Object.keys(scope).sort()).toEqual(Object.keys(map.imports).sort());
    const refused = new Set(Object.values(scope).filter((url) => /\/shared-module-refused-[^/]+\.js$/.test(url)));
    expect(refused.size, 'one refusal stub').toBe(1);
    for (const specifier of ['react', 'react/jsx-runtime', '@kn/shell-api']) {
      expect(scope[specifier], specifier).toMatch(/^\/ui\/shell\/assets\/shared-module-(?!refused-)[^/]+\.js$/);
    }
    for (const specifier of ['react-dom', 'react-dom/client', 'react-router']) {
      if (specifier in map.imports) expect(refused.has(scope[specifier]), `${specifier} is refused`).toBe(true);
    }
    for (const url of new Set(Object.values(scope))) {
      const asset = await fetchFile(request, `${appOrigin(admin)}${url}`, 'HEAD');
      expect(asset.status, url).toBe(200);
      expect(asset.headers['content-type'], url).toContain('javascript');
    }
  });

  // ---------------------------------------------------------------------------------------------
  // In the browser (spec C8–C10, C16)
  // ---------------------------------------------------------------------------------------------

  test("(browser) a view renders a module block from its pinned files on the shell's React", async ({ page, request, moduleFixture }) => {
    // spec C9, C10, R6, R8
    needBrowser();
    const installed = await installedWidget(request, moduleFixture);
    const view = await createView(request, [moduleNode(installed.key)]);
    const violations = await recordCspViolations(page);
    await signIn(page);
    const urls = recordRequests(page);
    await page.goto(viewPath(view.name));

    const text = page.getByTestId('view-node-mod').getByTestId('acc-module-text');
    await expect(text).toHaveText(`${installed.key} from the view`);
    await expect(text).toHaveAttribute('data-mounted', 'yes');
    await expect(page.getByTestId('view-node-heading')).toBeVisible();

    const directory = uiDirectory(installed.published);
    const paths = urls.map((url) => new URL(url).pathname);
    expect(paths).toContain(`${directory}ui-manifest.json`);
    expect(paths).toContain(`${directory}${installed.ui.bundle.assets[0].path}`);
    expect(paths.filter((path) => path.startsWith(UI_MODULES) && !path.startsWith(directory))).toEqual([]);
    expect(paths.some((path) => /^\/ui\/shell\/assets\/shared-module-(?!refused-)[^/]+\.js$/.test(path))).toBe(true);
    expect(await violations()).toEqual([]);
  });

  test("(browser) a member's page that places no module component loads no module file", async ({ page, request, moduleFixture }) => {
    // spec C10
    needBrowser();
    test.skip(!memberConfigured(), 'needs UI_MEMBER_USERNAME and UI_MEMBER_PASSWORD');
    const installed = await installedWidget(request, moduleFixture);
    if (member !== null) await awaitBundle(request, member, installed.published.id, true);
    const view = await createView(request, []);
    await signIn(page, true);
    const urls = recordRequests(page);
    // The shell has the module's ref (the manifest names it), renders the page, and goes quiet.
    const manifestRead = page.waitForResponse((reply) => new URL(reply.url()).pathname.endsWith('/api/ui/manifest') && reply.status() === 200);
    await page.goto(viewPath(view.name));
    await manifestRead;
    await expect(page.getByTestId('view-node-heading')).toBeVisible();
    await page.waitForLoadState('networkidle');
    const paths = urls.map((url) => new URL(url).pathname);
    expect(paths.filter((path) => path.startsWith(UI_MODULES))).toEqual([]);
    expect(paths.filter((path) => path.includes('/shared-module-'))).toEqual([]);
  });

  test('(browser) a tampered module file never runs, and the rest of the view renders', async ({ page, request, moduleFixture }) => {
    // spec C9, C10, R4, R11
    needBrowser();
    const installed = await installedWidget(request, moduleFixture);
    const view = await createView(request, [moduleNode(installed.key)]);
    const asset = `${uiDirectory(installed.published)}${installed.ui.bundle.assets[0].path}`;
    await signIn(page);
    const tampered = (url: URL): boolean => url.pathname === asset;
    await page.route(
      tampered,
      (route) =>
        route.fulfill({
          status: 200,
          contentType: 'text/javascript; charset=utf-8',
          body: 'globalThis.__accTampered = true;\nexport const c0 = null;\n',
        }),
    );
    const documents = countDocuments(page);
    await page.goto(viewPath(view.name));

    await expect(page.getByTestId('view-node-mod-module-unavailable')).toBeVisible();
    await expect(page.getByTestId('view-node-mod-module-unavailable')).toHaveAttribute('role', 'status');
    await expect(page.getByTestId('view-node-heading')).toBeVisible();
    await expect(page.getByTestId('view-node-mod-module-retry')).toBeVisible();
    await page.waitForLoadState('networkidle');
    expect(documents.count(), 'no reload by itself').toBe(1);
    expect(await page.evaluate(() => (globalThis as unknown as { __accTampered?: boolean }).__accTampered)).toBeUndefined();

    // The ref is unchanged, so Retry reloads the document once (spec C10).
    await page.unroute(tampered);
    await page.getByTestId('view-node-mod-module-retry').click();
    await expect(page.getByTestId('view-node-mod').getByTestId('acc-module-text')).toHaveText(`${installed.key} from the view`);
    expect(documents.count(), 'Retry reloaded once').toBe(2);
  });

  test("(browser) the component catalog shows a module's component and where it comes from", async ({ page, request, moduleFixture }) => {
    // spec C16, R9
    needBrowser();
    const name = `Acceptance UI ${moduleId('ui')}`;
    const installed = await installedWidget(request, moduleFixture, { name });
    const row = await componentRow(request, admin, installed.key);
    expect(row).not.toBeNull();
    await signIn(page);
    await page.goto(uiPath(`/components/${row?.id}`));
    const source = page.getByTestId('component-summary').getByTestId('component-source');
    // The row's provenance names the module by its id (spec C16), not its display name.
    await expect(source).toHaveText(`Provided by ${installed.published.id} 1.0.0`);
  });

  test("(browser) a disabled module's node turns unavailable in place, and comes back on enable", async ({ page, request, moduleFixture }) => {
    // spec C8, C10, C16
    needBrowser();
    const installed = await installedWidget(request, moduleFixture);
    const view = await createView(request, [moduleNode(installed.key)]);
    await signIn(page);
    await page.goto(viewPath(view.name));
    const text = page.getByTestId('view-node-mod').getByTestId('acc-module-text');
    await expect(text).toHaveText(`${installed.key} from the view`);
    const documents = countDocuments(page);

    expect((await patchEnabled(request, admin, installed.installId, false)).status).toBe(200);
    await expect(page.getByTestId('view-node-mod-module-unavailable')).toBeVisible({ timeout: 30_000 });
    await expect(page.getByTestId('view-node-mod-module-retry')).toHaveCount(0);
    await expect(page.getByTestId('view-node-heading')).toBeVisible();

    expect((await patchEnabled(request, admin, installed.installId, true)).status).toBe(200);
    await expect(text).toHaveText(`${installed.key} from the view`, { timeout: 30_000 });
    expect(documents.count(), 'no reload').toBe(0);
  });
});
