/**
 * P4.14 isolated module UI (kn-dev specs/p4/14-isolated-module-ui.md §6).
 *
 * Kelta Next only. Each case writes an isolated bundle by hand (support/isolated.ts: one
 * self-contained ES module that speaks `ui-bridge.v1` itself), fetches its version by URL into
 * tenant A (a tenant version: its UI runs isolated, spec C1) and installs it. The isolated host is
 * reached at `API_BASE_URL`'s address with its own `Host` (spec C21). The frame's `mode` prop picks
 * what it does once the bridge is up. Each case removes what it made: views, the install, the
 * version, a changed platform setting.
 *
 * The browser cases (`(browser)` in the title) also need the `UI_*` variables of
 * support/browser.ts and skip without them. One worker runs the file in order
 * (playwright.config.ts).
 */
import type { APIRequestContext, FrameLocator, Page } from '@playwright/test';

import { admin, call, isRecord, need, platformAdmin, resourceOf, show, tenantB, uniqueName, until, type ApiResult, type Client, type Resource } from '../support/api';
import { browserConfigured, recordCspViolations, recordResponses, signIn, test, uiPath, viewPath } from '../support/browser';
import { blockersOf, dropVersionQuietly, patchEnabled, planAndApply, planOf, section, storeVersion, uninstallQuietly, type Finding } from '../support/installs';
import {
  ISOLATED_DISCLOSURE,
  ISOLATED_ORIGIN_SETTING,
  directivesOf,
  frameUrl,
  framesOf,
  hostFetch,
  installIsolated,
  isolatedModulesOf,
  isolatedOf,
  moduleBundlesOf,
  platformValue,
  publishIsolated,
  putPlatformValue,
  readManifest,
  restorePlatformValue,
  sriOf,
  type FrameMode,
  type IsolatedInstall,
  type IsolatedOptions,
} from '../support/isolated';
import { assertionOf, claimsOf } from '../support/module-call';
import type { FixtureSpace, ModuleFixture } from '../support/module-fixture.mjs';
import { fetchVersion, moduleId, storedOf, type Json, type TreeFile } from '../support/modules';
import { routeCallsOf, routesFile } from '../support/routes';
import { forSlice } from '../support/slices';
import { records } from '../support/ui';
import { expect } from '../support/test';

// ---------------------------------------------------------------------------------------------
// Cleanup
// ---------------------------------------------------------------------------------------------

/** What one case made, removed after it in reverse order; any outcome is accepted. */
class Made {
  private readonly installs: string[] = [];
  private readonly views: string[] = [];
  private readonly versions: string[] = [];
  private readonly settings: { readonly key: string; readonly before: Resource | null }[] = [];

  readonly install = (id: string): string => {
    this.installs.push(id);
    return id;
  };

  readonly version = (id: string): string => {
    this.versions.push(id);
    return id;
  };

  view(id: string): string {
    this.views.push(id);
    return id;
  }

  setting(key: string, before: Resource | null): void {
    this.settings.push({ key, before });
  }

  async drop(request: APIRequestContext): Promise<void> {
    // Views first: an install whose component a view places cannot be uninstalled (spec p4/08 C18).
    for (const id of this.views.splice(0).reverse()) await call(request, admin, 'DELETE', `/api/ui-views/${id}`);
    for (const id of this.installs.splice(0).reverse()) await uninstallQuietly(request, admin, id);
    for (const id of this.versions.splice(0).reverse()) await dropVersionQuietly(request, admin, id);
    if (platformAdmin !== null) {
      for (const { key, before } of this.settings.splice(0).reverse()) await restorePlatformValue(request, platformAdmin, key, before);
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

/** The platform admin, or a skip. */
function operator(): Client {
  return need(platformAdmin, 'needs PLATFORM_BASE_URL and PLATFORM_TOKEN: the isolated origin is a platform setting');
}

/** Skips a browser case unless its variables are set. */
function needBrowser(): void {
  test.skip(!browserConfigured(), 'needs UI_BASE_URL, UI_TENANT_SLUG, UI_USERNAME and UI_PASSWORD (support/browser.ts)');
}

/** The tenant slug of a client's base URL (`<edge>/<slug>`). */
function slugOf(client: Client): string {
  const segments = new URL(client.base).pathname.split('/').filter((segment) => segment !== '');
  return segments[segments.length - 1] ?? '';
}

/** Installs a fresh isolated module in tenant A, with its UI and `extra` package files. */
async function installed(
  request: APIRequestContext,
  fixture: ModuleFixture,
  options: IsolatedOptions & {
    readonly packageFiles?: readonly TreeFile[] | ((id: string) => readonly TreeFile[]);
    readonly space?: FixtureSpace;
    readonly name?: string;
  } = {},
): Promise<IsolatedInstall & { readonly id: string; readonly key: string; readonly space: FixtureSpace }> {
  const id = moduleId();
  const space = options.space ?? fixture.space('p414-module');
  const packageFiles = typeof options.packageFiles === 'function' ? options.packageFiles(id) : options.packageFiles;
  const install = await installIsolated(request, admin, fixture, { ...options, packageFiles, id, space }, made);
  return { ...install, id, key: `${id}.widget`, space };
}

/** The isolated ref of module `id` in tenant A's manifest, polled until present (30 s). */
async function awaitRef(request: APIRequestContext, id: string, present = true): Promise<Resource | undefined> {
  const read = await until(
    () => readManifest(request, admin),
    (result) => (isolatedOf(result, id) !== undefined) === present,
    30_000,
  );
  const ref = isolatedOf(read, id);
  expect(ref !== undefined, `${id} in the isolated modules: ${show(read)}`).toBe(present);
  return ref;
}

/** A view definition (spec p2/29): a heading node, then `nodes`. */
function definition(nodes: readonly Json[]): Json {
  const heading: Json = {
    kind: 'component',
    id: 'heading',
    type: 'kn.page-header',
    componentVersion: '1.0.0',
    props: { title: 'Isolated module UI' },
    slots: {},
    events: {},
  };
  return { schemaVersion: 1, state: {}, sources: {}, actions: {}, nodes: [heading, ...nodes] };
}

/** A node `mod` that places isolated component `key` in `mode`. */
function frameNode(key: string, mode: FrameMode, props: Json = {}): Json {
  return { kind: 'component', id: 'mod', type: key, componentVersion: '1.0.0', props: { label: 'from the view', mode, ...props }, slots: {}, events: {} };
}

/** A packaged `ui-views` row (spec p4/08 C13) named `name`, holding `nodes`, with `state` and `actions`. */
function packagedView(name: string, nodes: readonly Json[], extra: { readonly state?: Json; readonly actions?: Json } = {}): Json {
  return {
    name,
    displayName: 'Acceptance module page',
    active: true,
    published: true,
    // A package row is an item form: a member with no value is absent, never null (the type
    // schema's `requiredPermission` is a string), else the plan's tree is invalid.
    definition: { ...definition(nodes), state: extra.state ?? {}, actions: extra.actions ?? {} },
  };
}

/** The `sub` of every JWT the shell's session stores hold (`kelta_auth_tokens:<slug>`), and every string of 20+ characters there. */
async function sessionSecrets(page: Page): Promise<{ readonly subs: string[]; readonly secrets: string[] }> {
  const stored = await page.evaluate(() => Object.keys(localStorage).filter((key) => key.startsWith('kelta_auth_tokens:')).map((key) => localStorage.getItem(key) ?? ''));
  const subs: string[] = [];
  const secrets: string[] = [];
  for (const value of stored) {
    const parsed: unknown = JSON.parse(value);
    if (!isRecord(parsed)) continue;
    for (const field of Object.values(parsed)) {
      if (typeof field !== 'string' || field.length < 20) continue;
      secrets.push(field);
      const parts = field.split('.');
      // Only a JWT (its header starts `eyJ`, base64url of `{"`): a host name such as an issuer's
      // can have three dot-separated parts too.
      if (parts.length !== 3 || !field.startsWith('eyJ')) continue;
      const claims: unknown = JSON.parse(Buffer.from(parts[1], 'base64url').toString('utf8'));
      if (isRecord(claims) && typeof claims.sub === 'string') subs.push(claims.sub);
    }
  }
  return { subs, secrets };
}

/** Creates a published view of tenant A holding `nodes`; returns its name. */
async function createView(request: APIRequestContext, nodes: readonly Json[]): Promise<string> {
  const name = `acc.${uniqueName('p414').replaceAll('_', '-')}`;
  const result = await call(request, admin, 'POST', '/api/ui-views', {
    data: {
      type: 'ui-views',
      attributes: { name, displayName: 'Acceptance isolated UI', active: true, published: true, requiredPermission: null, definition: definition(nodes) },
    },
  });
  expect(result.status, show(result)).toBe(201);
  made.view(resourceOf(result).id);
  return name;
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

/** Plans an install of a fresh tenant version with an isolated UI made with `options`. */
async function planIsolated(request: APIRequestContext, fixture: ModuleFixture, options: IsolatedOptions = {}): Promise<{ plan: ApiResult; id: string; sha: string | null }> {
  const id = moduleId();
  const { published } = publishIsolated(fixture, { ...options, id, space: fixture.space('p414-plan') });
  const versionId = made.version(storedOf(await fetchVersion(request, admin, published.url)).id);
  return { plan: await planOf(request, admin, { operation: 'install', versionId }), id, sha: published.uiSha256 };
}

/** The frame of node `mod` on the page. */
function frameOf(page: Page): FrameLocator {
  return page.frameLocator('[data-testid="view-node-mod-module-frame"]');
}

/** The JSON a frame showed under `testId`. */
async function shown(frame: FrameLocator, testId: string): Promise<Record<string, unknown>> {
  const text = await frame.getByTestId(testId).textContent({ timeout: 30_000 });
  const parsed: unknown = JSON.parse(text ?? 'null');
  expect(isRecord(parsed), `${testId}: ${text}`).toBe(true);
  return parsed as Record<string, unknown>;
}

/** Signs in and opens a view whose node `mod` places `key` in `mode`; returns the view's name. */
async function openFrame(page: Page, request: APIRequestContext, key: string, mode: FrameMode, props: Json = {}): Promise<string> {
  const view = await createView(request, [frameNode(key, mode, props)]);
  await signIn(page);
  await page.goto(viewPath(view));
  return view;
}

test.describe('P4.14 isolated module UI', forSlice('p4/14'), () => {
  // ---------------------------------------------------------------------------------------------
  // The plan (spec C1, C2, C17, Annex D)
  // ---------------------------------------------------------------------------------------------

  test("a tenant version's UI plans as isolated, with its disclosure", async ({ request, moduleFixture }) => {
    // spec C1, C17, R1
    const { plan, id, sha } = await planIsolated(request, moduleFixture);
    const blockers = blockersOf(plan);
    expect(blockers, show(plan)).toEqual([]);
    expect(section(plan, 'consent').ui).toEqual({
      sha256: sha,
      runs: 'isolated',
      components: [{ key: `${id}.widget`, displayName: `Acceptance ${id}.widget`, placements: ['view', 'slot'] }],
      disclosure: ISOLATED_DISCLOSURE,
    });
  });

  test('an isolated bundle that does not fit the frame is a blocker for each problem', async ({ request, moduleFixture }) => {
    // spec C17, Annex D I1–I4
    const cases: { readonly problem: string; readonly options: (id: string) => IsolatedOptions; readonly meta: (id: string) => Json }[] = [
      { problem: 'ISOLATED_KIND', options: () => ({ components: [{ name: 'widget', exposeKind: 'action' }] }), meta: (id) => ({ key: `${id}.widget` }) },
      {
        problem: 'ISOLATED_PLACEMENT',
        options: () => ({ components: [{ name: 'widget', descriptor: (row) => ({ ...row, placements: ['view', 'record-action'] }) }] }),
        meta: (id) => ({ key: `${id}.widget` }),
      },
      {
        problem: 'ISOLATED_SLOTS',
        options: () => ({ components: [{ name: 'widget', descriptor: (row) => ({ ...row, slots: [{ name: 'body', multiple: false, description: 'A slot.' }] }) }] }),
        meta: (id) => ({ key: `${id}.widget` }),
      },
      { problem: 'ISOLATED_SHARED', options: () => ({ shared: { react: { range: '^1.0', imports: ['useState'] } } }), meta: () => ({ specifiers: ['react'] }) },
    ];
    for (const entry of cases) {
      const id = moduleId();
      const { published } = publishIsolated(moduleFixture, { ...entry.options(id), id, space: moduleFixture.space('p414-checks') });
      const versionId = made.version(storedOf(await fetchVersion(request, admin, published.url)).id);
      const plan = await planOf(request, admin, { operation: 'install', versionId });
      expectFinding(blockersOf(plan), 'MODULE_UI_INVALID', { problem: entry.problem, ...entry.meta(id) }, '/ui');
    }
  });

  test("a module's own view may not bind data into its isolated block or wire its events", async ({ request, moduleFixture }) => {
    // spec C17, Annex D I5, T6, T15: the module author is never its own view author.
    const variants: {
      readonly label: string;
      readonly row: (id: string) => Json;
      readonly pointer: string | null;
    }[] = [
      {
        label: 'a $state binding into its props',
        row: (id) =>
          packagedView(`${id}.page`, [frameNode(`${id}.widget`, 'render', { label: { $state: 'secret' } })], {
            state: { secret: { schema: { type: 'string' }, default: 'from the view state' } },
          }),
        pointer: '/definition/nodes/1/props/label',
      },
      {
        label: 'one of its events wired to an action',
        row: (id) => ({
          ...packagedView(`${id}.page`, [{ ...frameNode(`${id}.widget`, 'render'), events: { selected: ['notify'] } }], {
            actions: { notify: { kind: 'toast', message: 'Selected', severity: 'info' } },
          }),
        }),
        pointer: '/definition/nodes/1/events/selected',
      },
      { label: 'literal props only (the control)', row: (id) => packagedView(`${id}.page`, [frameNode(`${id}.widget`, 'render')]), pointer: null },
    ];
    for (const variant of variants) {
      const id = moduleId();
      const { published } = publishIsolated(moduleFixture, {
        id,
        space: moduleFixture.space('p414-binding'),
        packageFiles: [records('ui-views', [variant.row(id)])],
      });
      const versionId = made.version(storedOf(await fetchVersion(request, admin, published.url)).id);
      const plan = await planOf(request, admin, { operation: 'install', versionId });
      const blockers = blockersOf(plan);
      if (variant.pointer === null) {
        expect(blockers, `${variant.label}: ${show(plan)}`).toEqual([]);
        continue;
      }
      expectFinding(blockers, 'MODULE_UI_INVALID', { problem: 'ISOLATED_BINDING', key: `${id}.widget`, type: 'ui-views', name: `${id}.page`, pointer: variant.pointer }, '/ui');
    }
  });

  test('an upgrade that changes the isolated bundle shows it in the plan, and the frames follow the new digest', async ({ request, moduleFixture }) => {
    // spec C17, R3
    const module = await installed(request, moduleFixture);
    const before = (await awaitRef(request, module.id)) as Resource;
    const next = publishIsolated(moduleFixture, { id: module.id, version: '1.1.0', space: module.space });
    expect(next.published.uiSha256, 'a new version, a new bundle').not.toBe(module.published.uiSha256);
    const versionId = made.version(await storeVersion(request, admin, next.published));
    const { plan } = await planAndApply(request, admin, { operation: 'upgrade', installId: module.installId, versionId });
    const consent = section(plan, 'consent');
    expect(isRecord(consent.ui) ? consent.ui.runs : null).toBe('isolated');
    expect(isRecord(consent.ui) ? consent.ui.sha256 : null).toBe(next.published.uiSha256);
    const widened = Array.isArray(consent.widened) ? consent.widened.filter(isRecord) : [];
    expect(widened.some((entry) => entry.kind === 'ui'), JSON.stringify(consent.widened)).toBe(true);

    const after = await until(
      () => readManifest(request, admin),
      (result) => isolatedOf(result, module.id)?.attributes.version === '1.1.0',
      30_000,
    );
    const ref = isolatedOf(after, module.id) as Resource;
    expect(framesOf(ref).pathname).toBe(`/${slugOf(admin)}/module-ui/${module.id}/${next.published.uiSha256}/frames/`);
    expect(framesOf(ref).pathname).not.toBe(framesOf(before).pathname);
    expect((await hostFetch(admin, frameUrl(ref, module.key))).status).toBe(200);
  });

  test("without an isolated origin, a tenant version's UI is a blocker and no frame is admitted", async ({ request, moduleFixture }) => {
    // spec C2, C8, C9, C17
    const platform = operator();
    const module = await installed(request, moduleFixture);
    await awaitRef(request, module.id);
    const before = await platformValue(request, platform, ISOLATED_ORIGIN_SETTING);
    made.setting(ISOLATED_ORIGIN_SETTING, before);
    const written = await putPlatformValue(request, platform, ISOLATED_ORIGIN_SETTING, '');
    expect([200, 201], show(written)).toContain(written.status);

    // C9: the member empties for an install that stays active; C8: the shell frames nothing.
    const emptied = await until(() => readManifest(request, admin), (result) => isolatedModulesOf(result).length === 0, 30_000);
    expect(isolatedModulesOf(emptied)).toEqual([]);
    const shellUrl = `${new URL(admin.base).origin}/${slugOf(admin)}/`;
    const shell = await until(
      () => hostFetch(admin, shellUrl),
      (answer) => JSON.stringify(directivesOf(answer.headers['content-security-policy']).get('frame-src')) === JSON.stringify(["'none'"]),
      30_000,
    );
    expect(directivesOf(shell.headers['content-security-policy']).get('frame-src')).toEqual(["'none'"]);

    const id = moduleId();
    const { published } = publishIsolated(moduleFixture, { id, space: moduleFixture.space('p414-off') });
    const versionId = made.version(storedOf(await fetchVersion(request, admin, published.url)).id);
    const plan = await until(
      () => planOf(request, admin, { operation: 'install', versionId }),
      (result) => blockersOf(result).some((finding) => finding.code === 'MODULE_UI_ISOLATION_UNAVAILABLE'),
      30_000,
    );
    const blockers = blockersOf(plan);
    expectFinding(blockers, 'MODULE_UI_ISOLATION_UNAVAILABLE', {}, '/ui');
    expect(blockers.filter((finding) => finding.code === 'MODULE_CAPABILITY_UNSUPPORTED')).toEqual([]);
  });

  test("the isolated origin cannot be the app's or the issuer's", async ({ request }) => {
    // spec C2, T17
    const platform = operator();
    const before = await platformValue(request, platform, ISOLATED_ORIGIN_SETTING);
    made.setting(ISOLATED_ORIGIN_SETTING, before);
    // The app origin is the stored `platform.public-base-url` when there is one. A value core
    // wrongly accepted would still never capture the app host: the edge treats it as unset (C2),
    // so the restore below stays reachable.
    const publicBase = await platformValue(request, platform, 'platform.public-base-url');
    const app = typeof publicBase?.attributes.value === 'string' && publicBase.attributes.value !== '' ? publicBase.attributes.value : admin.base;
    const refused = [new URL(app).origin];
    const issuer = process.env.OIDC_ISSUER?.trim();
    if (issuer !== undefined && issuer !== '') refused.push(new URL(issuer).origin);
    for (const origin of refused) {
      const result = await putPlatformValue(request, platform, ISOLATED_ORIGIN_SETTING, origin);
      expect(result.status, show(result)).toBe(422);
      const errors = Array.isArray(result.body.errors) ? result.body.errors.filter(isRecord) : [];
      const found = errors.find((error) => error.code === 'SETTING_INVALID' && isRecord(error.meta) && error.meta.reason === 'ISOLATED_ORIGIN_SHARED');
      expect(found, `${origin}: ${show(result)}`).toBeDefined();
    }
  });

  // ---------------------------------------------------------------------------------------------
  // The manifest (spec C9, Annex C)
  // ---------------------------------------------------------------------------------------------

  test('the UI manifest lists an isolated module apart from moduleBundles, until it is disabled or uninstalled', async ({ request, moduleFixture }) => {
    // spec C1, C9, R4, R10
    const module = await installed(request, moduleFixture, { name: 'Acceptance isolated' });
    const ref = (await awaitRef(request, module.id)) as Resource;
    expect(ref.type).toBe('ui-isolated-modules');
    expect(ref.id).toBe(module.installId);
    expect(ref.attributes.moduleId).toBe(module.id);
    expect(ref.attributes.version).toBe('1.0.0');
    expect(ref.attributes.name).toBe('Acceptance isolated');
    const frames = framesOf(ref);
    expect(frames.origin, 'frames are on the isolated origin, never the app origin').not.toBe(new URL(admin.base).origin);
    expect(frames.pathname).toBe(`/${slugOf(admin)}/module-ui/${module.id}/${module.published.uiSha256}/frames/`);
    expect(frames.search).toBe('');
    expect(ref.attributes.exposes).toEqual({
      [module.key]: {
        kind: 'block',
        contract: { version: '1.0.0', props: expect.objectContaining({ type: 'object' }), slots: [], events: ['selected'] },
      },
    });
    const manifest = await readManifest(request, admin);
    expect(moduleBundlesOf(manifest).filter((bundle) => bundle.attributes.moduleId === module.id), 'never a same-origin ref').toEqual([]);

    expect((await patchEnabled(request, admin, module.installId, false)).status).toBe(200);
    await awaitRef(request, module.id, false);
    expect((await patchEnabled(request, admin, module.installId, true)).status).toBe(200);
    await awaitRef(request, module.id, true);
    await uninstallQuietly(request, admin, module.installId);
    await awaitRef(request, module.id, false);
  });

  // ---------------------------------------------------------------------------------------------
  // Serving (spec C3–C8, Annex A)
  // ---------------------------------------------------------------------------------------------

  test('the isolated host serves each frame document and pinned file with the sandbox CSP and no session', async ({ request, moduleFixture }) => {
    // spec C4, C5, C6, R2, R11
    const module = await installed(request, moduleFixture);
    const ref = (await awaitRef(request, module.id)) as Resource;
    const frames = framesOf(ref);
    const asset = module.ui.bundle.assets[0];
    const directory = frames.pathname.replace(/frames\/$/, '');

    const frame = await hostFetch(admin, frameUrl(ref, module.key));
    expect(frame.status, frame.body).toBe(200);
    expect(frame.headers['content-type']).toBe('text/html; charset=utf-8');
    expect(frame.headers['cache-control'], 'a frame document is revalidated: its template and profile may change').toBe('no-cache');
    expect(frame.headers.etag).toMatch(/^"[0-9a-f]{64}"$/);
    expect(frame.headers['access-control-allow-origin']).toBe('*');
    expect(frame.headers['x-content-type-options']).toBe('nosniff');
    expect(frame.headers['referrer-policy']).toBe('no-referrer');
    expect(frame.headers['x-frame-options']).toBeUndefined();
    expect(frame.headers['set-cookie']).toBeUndefined();
    const csp = directivesOf(frame.headers['content-security-policy']);
    expect(csp.get('sandbox'), 'the document is opaque wherever it opens').toEqual(['allow-scripts']);
    expect(csp.get('default-src')).toEqual(["'none'"]);
    expect(csp.get('connect-src')).toEqual(["'none'"]);
    expect(csp.get('form-action')).toEqual(["'none'"]);
    expect(csp.get('frame-src')).toEqual(["'none'"]);
    expect(csp.get('worker-src')).toEqual(["'none'"]);
    expect(csp.get('base-uri')).toEqual(["'none'"]);
    expect(csp.get('object-src')).toEqual(["'none'"]);

    // The template (Annex A): an import map pinning every file, the entry with its integrity.
    const importMap = /<script type="importmap">([^<]*)<\/script>/.exec(frame.body)?.[1];
    expect(importMap, frame.body).toBeDefined();
    const assetPath = `${directory}${asset.path}`;
    expect(JSON.parse(importMap as string)).toEqual({ integrity: { [assetPath]: sriOf(asset.body) } });
    expect(csp.get('script-src')).toEqual(["'self'", `'${sriOf(importMap as string)}'`]);
    expect(frame.body).toContain(`<script type="module" src="${assetPath}" integrity="${sriOf(asset.body)}"></script>`);
    expect(frame.body).toContain(`<meta name="kn-module-component" content="${module.key}">`);
    expect(frame.body).toContain('<body><div id="kn-module-root"></div></body>');
    expect(frame.body, 'no module-written text in the document').not.toContain('export const');

    const file = await hostFetch(admin, `${frames.origin}${assetPath}`);
    expect(file.status).toBe(200);
    expect(file.body).toBe(asset.body);
    expect(file.headers['content-type']).toBe('text/javascript; charset=utf-8');
    expect(file.headers['access-control-allow-origin']).toBe('*');
    expect(file.headers['cache-control']).toBe('public, max-age=31536000, immutable');
    const etag = file.headers.etag;
    expect(etag).toMatch(/^"[0-9a-f]{64}"$/);
    expect((await hostFetch(admin, `${frames.origin}${assetPath}`, 'GET', { 'If-None-Match': etag as string })).status).toBe(304);
    const head = await hostFetch(admin, `${frames.origin}${assetPath}`, 'HEAD');
    expect(head.status).toBe(200);
    expect(head.body).toBe('');
  });

  test("the app origin never serves an isolated version's files, and the isolated host serves nothing else", async ({ request, moduleFixture }) => {
    // spec C3, C4, T2
    const module = await installed(request, moduleFixture);
    const ref = (await awaitRef(request, module.id)) as Resource;
    const frames = framesOf(ref);
    const app = new URL(admin.base).origin;
    const directory = frames.pathname.replace(/frames\/$/, '');
    const asset = module.ui.bundle.assets[0].path;
    // Control: the isolated host serves the file.
    expect((await hostFetch(admin, `${frames.origin}${directory}${asset}`)).status).toBe(200);

    for (const path of [`${frames.pathname}${encodeURIComponent(module.key)}.html`, `${directory}${asset}`, `/ui/modules/${module.id}/${module.published.uiSha256}/ui-manifest.json`]) {
      const answer = await hostFetch(admin, `${app}${path}`);
      expect(answer.status, `app origin ${path}`).toBe(404);
      expect(answer.body.includes('kn-module-root'), `app origin ${path}`).toBe(false);
    }
    for (const path of [`/${slugOf(admin)}/api/ui/manifest`, '/ui/shell/config.json', `/${slugOf(admin)}/`, '/', `${directory}ui-manifest.json`, `${directory}index.html`]) {
      const answer = await hostFetch(admin, `${frames.origin}${path}`, 'GET', { Authorization: 'Bearer not-a-token' });
      expect(answer.status, `isolated host ${path}`).toBe(404);
    }
    expect((await hostFetch(admin, `${frames.origin}${directory}${asset}`, 'POST')).status).toBe(405);
  });

  test("only an active install's pinned files are served: another digest, another tenant, an unlisted path, a disabled install", async ({ request, moduleFixture }) => {
    // spec C4, C7, T11
    const module = await installed(request, moduleFixture);
    const ref = (await awaitRef(request, module.id)) as Resource;
    const frames = framesOf(ref);
    const slug = slugOf(admin);
    const sha = String(module.published.uiSha256);
    const asset = module.ui.bundle.assets[0].path;
    const url = (tenant: string, digest: string, file: string): string => `${frames.origin}/${tenant}/module-ui/${module.id}/${digest}/${file}`;
    expect((await hostFetch(admin, url(slug, sha, asset))).status).toBe(200);

    const otherDigest = sha.replace(/^./, sha.startsWith('0') ? '1' : '0');
    // Raw paths: `new URL` would collapse `..` before it is sent (spec Annex A compares bytes).
    const raw = (file: string): { origin: string; path: string } => ({ origin: frames.origin, path: `/${slug}/module-ui/${module.id}/${sha}/${file}` });
    // Core's misses: `%2f` stays inside one segment (spec p1/10 Matching 6), so the edge forwards it.
    const misses = [
      url(slug, otherDigest, asset),
      url(slug, sha, 'assets/other.js'),
      url(slug, sha, 'frames/acc-other.widget.html'),
      raw('assets%2f..%2fui-manifest.json'),
    ];
    for (const target of misses) {
      const label = typeof target === 'string' ? target : target.path;
      const answer = await hostFetch(admin, target);
      expect(answer.status, label).toBe(404);
      expect(answer.headers['cache-control'], label).toBe('no-store');
    }
    // Dot segments, raw or percent-encoded, never reach core: the edge's path hygiene answers
    // `400 INVALID_PATH` (spec p1/10 Matching 6).
    const unclean = [raw('assets/../ui-manifest.json'), raw('assets/%2e%2e/ui-manifest.json'), raw(asset.replace('assets/', 'assets/%2e/'))];
    for (const target of unclean) {
      const answer = await hostFetch(admin, target);
      expect(answer.status, target.path).toBe(400);
      expect(answer.body, target.path).toContain('INVALID_PATH');
    }
    if (tenantB !== null) {
      expect((await hostFetch(admin, url(slugOf(tenantB), sha, asset))).status, "tenant B's path to tenant A's files").toBe(404);
    }

    // Stored but not installed: a second version of another module, never installed.
    const id = moduleId();
    const stored = publishIsolated(moduleFixture, { id, space: moduleFixture.space('p414-stored') });
    made.version(storedOf(await fetchVersion(request, admin, stored.published.url)).id);
    const storedAsset = stored.ui.bundle.assets[0].path;
    expect((await hostFetch(admin, `${frames.origin}/${slug}/module-ui/${id}/${stored.published.uiSha256}/${storedAsset}`)).status, 'a stored version that is not installed').toBe(404);

    // Disable is the kill switch for the files too (spec C4).
    expect((await patchEnabled(request, admin, module.installId, false)).status).toBe(200);
    const off = await until(() => hostFetch(admin, url(slug, sha, asset)), (answer) => answer.status === 404, 30_000);
    expect(off.status).toBe(404);
  });

  test("the shell's CSP admits frames from the isolated origin only", async ({ request, moduleFixture }) => {
    // spec C8
    const module = await installed(request, moduleFixture);
    const frames = framesOf((await awaitRef(request, module.id)) as Resource);
    const shell = await hostFetch(admin, `${new URL(admin.base).origin}/${slugOf(admin)}/`);
    expect(shell.status).toBe(200);
    const csp = directivesOf(shell.headers['content-security-policy']);
    expect(csp.get('frame-src')).toEqual([frames.origin]);
    expect(csp.get('script-src') ?? [], 'the shell never runs isolated code').not.toContain(frames.origin);
    expect(csp.get('connect-src') ?? [], 'the shell never fetches isolated code').not.toContain(frames.origin);
  });

  // ---------------------------------------------------------------------------------------------
  // In the browser (spec C10–C16, C18)
  // ---------------------------------------------------------------------------------------------

  test('(browser) an isolated block renders in a sandboxed frame with an opaque origin, its props and its attribution', async ({ page, request, moduleFixture }) => {
    // spec C10, C12, C14, C18, R6, T1, T4
    needBrowser();
    const module = await installed(request, moduleFixture, { name: 'Acceptance isolated' });
    const ref = (await awaitRef(request, module.id)) as Resource;
    const violations = await recordCspViolations(page);
    const requests: { readonly url: string; readonly main: boolean }[] = [];
    page.on('request', (sent) => {
      let main = false;
      try {
        main = sent.frame() === page.mainFrame();
      } catch {
        main = false; // a service worker's request has no frame
      }
      requests.push({ url: sent.url(), main });
    });
    await openFrame(page, request, module.key, 'render', { height: 4000 });

    const element = page.getByTestId('view-node-mod-module-frame');
    await expect(element).toHaveAttribute('sandbox', 'allow-scripts');
    await expect(element).toHaveAttribute('src', frameUrl(ref, module.key));
    await expect(element).toHaveAttribute('referrerpolicy', 'no-referrer');
    for (const attribute of ['allow', 'srcdoc', 'name', 'csp']) expect(await element.getAttribute(attribute), attribute).toBeNull();
    const frame = frameOf(page);
    await expect(frame.getByTestId('acc-isolated-text')).toHaveText(`${module.key} from the view`);
    await expect(frame.getByTestId('acc-isolated-origin')).toHaveText('null');
    await expect(page.getByTestId('view-node-heading')).toBeVisible();

    // The attribution (spec C18): fixed shell words, the name and the id, above the frame, and in
    // view however tall the frame grows.
    const source = page.getByTestId('view-node-mod-module-source');
    await expect(source).toContainText('Third-party module');
    await expect(source).toContainText('Acceptance isolated');
    await expect(source).toContainText(module.id);
    await expect(element).toHaveCSS('height', '4000px');
    const line = await source.boundingBox();
    const box = await element.boundingBox();
    expect(line !== null && box !== null && line.y + line.height <= box.y + 1, 'the line is above the frame').toBe(true);
    await element.evaluate((node) => node.scrollIntoView({ block: 'end' }));
    await expect(source, 'the line stays in view at the frame\'s end').toBeInViewport();

    // The shell itself never fetched an isolated file (spec C11): only the frame's document did.
    const isolatedOrigin = framesOf(ref).origin;
    const fromIsolated = (entry: { readonly url: string }): boolean => entry.url.startsWith(`${isolatedOrigin}/`);
    expect(requests.filter((entry) => entry.main && fromIsolated(entry)), 'a main-frame request to the isolated origin').toEqual([]);
    expect(requests.some((entry) => !entry.main && entry.url === frameUrl(ref, module.key)), 'the frame loaded its document').toBe(true);
    expect(await violations()).toEqual([]);
  });

  test('(browser) nothing the frame receives holds a token, and it cannot reach the shell\'s window', async ({ page, request, moduleFixture }) => {
    // spec C13, C16, T1
    needBrowser();
    const module = await installed(request, moduleFixture);
    await awaitRef(request, module.id);
    await openFrame(page, request, module.key, 'probe');
    const frame = frameOf(page);
    const probe = await shown(frame, 'acc-isolated-result');
    expect(probe.parentDocument).toBe('SecurityError');
    expect(probe.parentStorage).toBe('SecurityError');
    expect(probe.ownStorage, 'an opaque origin has no storage').toBe('SecurityError');
    expect(probe.cookie, 'an opaque origin has no cookie').toBe('SecurityError');

    const received = (await frame.getByTestId('acc-isolated-received').textContent()) ?? '[]';
    const { secrets } = await sessionSecrets(page);
    expect(secrets.length, 'the shell holds a session').toBeGreaterThan(0);
    // Every message the frame got so far, `init` and any `props` or `context` after it.
    for (const secret of secrets) expect(received.includes(secret), 'a token reached the frame').toBe(false);
    const messages = JSON.parse(received) as Record<string, unknown>[];
    expect(messages[0]?.type, 'init comes first').toBe('init');
    for (const message of messages) expect(['init', 'props', 'context', 'reply'], JSON.stringify(message.type)).toContain(message.type);
    expect(Object.keys(messages[0]).sort()).toEqual(['direction', 'key', 'locale', 'messages', 'props', 'testId', 'theme', 'type']);
  });

  test('(browser) the frame\'s network is closed, and it cannot navigate away from the isolated origin', async ({ page, request, moduleFixture }) => {
    // spec C6, C8, T6
    needBrowser();
    const module = await installed(request, moduleFixture);
    const ref = (await awaitRef(request, module.id)) as Resource;
    const frames = framesOf(ref);
    const app = new URL(admin.base).origin;
    // The target is the module's own pinned file on its own origin: it answers 200 with
    // `Access-Control-Allow-Origin: *`, so only the frame's CSP can stop the fetch (spec C6).
    const target = `${frames.origin}${frames.pathname.replace(/frames\/$/, '')}${module.ui.bundle.assets[0].path}?probe`;
    const control = await hostFetch(admin, target);
    expect(control.status, 'the control fetch outside the frame').toBe(200);
    expect(control.headers['access-control-allow-origin']).toBe('*');

    // Requests that got a response: a load the frame's CSP blocks emits a `request` event and
    // fails without one (spec C6, T6: the CSP closes the network).
    const urls = recordResponses(page);
    await openFrame(page, request, module.key, 'network', { target });
    const result = await shown(frameOf(page), 'acc-isolated-result');
    expect(result.fetch).toBe('TypeError');
    expect(result.image).toBe('blocked');
    expect(result.dataImage, 'a data: image still draws: the CSP, not a broken page, blocked the others').toBe('ok');
    const seen = result.violations as string[];
    expect(seen.some((entry) => entry.startsWith('connect-src ') && entry.includes(frames.origin)), JSON.stringify(seen)).toBe(true);
    expect(seen.some((entry) => entry.startsWith('img-src ') && entry.includes(frames.origin)), JSON.stringify(seen)).toBe(true);
    expect(urls.filter((url) => url === target), 'the frame reached the network').toEqual([]);

    // A navigation of the frame to any other origin is refused by the shell's frame-src (spec C8):
    // the shell sees the frame leave and turns the block unavailable.
    const login = `${app}/${slugOf(admin)}/login`;
    const escape = await createView(request, [frameNode(module.key, 'escape', { target: login })]);
    await page.goto(viewPath(escape));
    await expect(page.getByTestId('view-node-mod-module-unavailable')).toBeVisible({ timeout: 30_000 });
    expect(page.frames().some((frame) => frame.url().startsWith(login)), 'the frame left the isolated origin').toBe(false);
  });

  test("(browser) the bridge calls only the module's own routes, as the person", async ({ page, request, moduleFixture }) => {
    // spec C15, C16, R7, T7
    needBrowser();
    const space = moduleFixture.space('p414-routes');
    space.serve('routes/hello', { status: 200, contentType: 'application/json', body: '{"hello":"module"}' });
    const module = await installed(request, moduleFixture, {
      space,
      packageFiles: [routesFile([{ key: 'hello', path: '/hello', methods: ['GET'], auth: 'required', permission: 'API_ACCESS' }])],
    });
    await awaitRef(request, module.id);
    const badPaths = ['/../../api/ui/manifest', '//evil.example/x', 'https://evil.example/x', '/hello%2F..%2F..', '/a/./b', '/hello?x=1'];
    await openFrame(page, request, module.key, 'call', { path: '/hello', badPaths });
    const result = await shown(frameOf(page), 'acc-isolated-result');
    const calls = result.calls as { path: string; reply: Record<string, unknown> }[];
    const first = calls[0].reply;
    expect(first.ok, JSON.stringify(first)).toBe(true);
    const answer = first.result as Record<string, unknown>;
    expect(answer.status).toBe(200);
    expect((answer.body as Record<string, unknown>).arrayBuffer).toBe('{"hello":"module"}');
    expect(Object.keys(answer.headers as Record<string, unknown>).every((name) => ['content-type', 'content-disposition', 'content-language', 'retry-after'].includes(name))).toBe(true);
    for (const bad of calls.slice(1)) {
      expect(bad.reply.ok, bad.path).toBe(false);
      expect((bad.reply.error as Record<string, unknown>).code, bad.path).toBe('BRIDGE_NOT_ALLOWED');
    }
    // The module got exactly one call: the good one, as a route call with the person as its caller.
    const received = routeCallsOf(space);
    expect(received.map((entry) => entry.path)).toEqual([`${space.prefix}routes/hello`]);
    expect(received[0].query).toBe('?q=1');
    const assertion = assertionOf(received[0]);
    expect(assertion, 'the route call carries a signed assertion').not.toBeNull();
    const { claims } = claimsOf(assertion as string);
    const caller = isRecord(claims.caller) ? claims.caller.sub : null;
    const { subs } = await sessionSecrets(page);
    expect(subs, 'the caller is the signed-in person').toContain(caller);
  });

  test('(browser) resize and navigate reach the shell within their bounds', async ({ page, request, moduleFixture }) => {
    // spec C14
    needBrowser();
    const module = await installed(request, moduleFixture, {
      packageFiles: (id) => [
        records('ui-views', [packagedView(`${id}.page`, [])]),
        records('ui-routes', [
          {
            name: `${id}.page`,
            path: `/m/${id}/page`,
            area: 'app',
            chrome: 'app',
            title: 'Acceptance module page',
            enabled: true,
            sortOrder: 0,
            target: { kind: 'view', ref: `${id}.page` },
          },
        ]),
      ],
    });
    await awaitRef(request, module.id);
    await openFrame(page, request, module.key, 'resize', { route: `${module.id}.missing`, foreignRoute: 'tenant.home', goRoute: `${module.id}.page` });
    const frame = frameOf(page);
    const result = await shown(frame, 'acc-isolated-result');
    await expect(page.getByTestId('view-node-mod-module-frame')).toHaveCSS('height', '321px');
    expect((result.navigate as Record<string, unknown>).ok).toBe(false);
    expect(((result.navigate as Record<string, unknown>).error as Record<string, unknown>).code).toBe('ROUTE_UNKNOWN');
    expect(((result.foreign as Record<string, unknown>).error as Record<string, unknown>).code).toBe('BRIDGE_NOT_ALLOWED');

    // A click in the frame (user activation) navigates to the module's own route.
    await frame.getByTestId('acc-isolated-go').click();
    await expect.poll(() => new URL(page.url()).pathname).toBe(new URL(uiPath(`/m/${module.id}/page`)).pathname);
  });

  test('(browser) a frame that loads a second document is torn down, and Retry makes a new one', async ({ page, request, moduleFixture }) => {
    // spec C12, T9
    needBrowser();
    const module = await installed(request, moduleFixture);
    await awaitRef(request, module.id);
    let documents = 0;
    page.on('load', () => {
      documents += 1;
    });
    await openFrame(page, request, module.key, 'reload');
    await expect(page.getByTestId('view-node-mod-module-unavailable')).toBeVisible({ timeout: 30_000 });
    await expect(page.getByTestId('view-node-mod-module-frame')).toHaveCount(0);
    await expect(page.getByTestId('view-node-heading')).toBeVisible();
    const before = documents;
    // Count every frame the shell inserts from here: Retry makes exactly one, and that one
    // reloads again and is torn down again (the mode reloads on every start). The shell inserts
    // the frame inside a wrapper with its source label, so an added node counts every frame in
    // its subtree, itself included.
    await page.evaluate(() => {
      const scope = globalThis as unknown as { __accFrames: number };
      const frame = '[data-testid="view-node-mod-module-frame"]';
      scope.__accFrames = 0;
      new MutationObserver((changes) => {
        for (const change of changes) {
          for (const node of Array.from(change.addedNodes)) {
            if (!(node instanceof Element)) continue;
            scope.__accFrames += (node.matches(frame) ? 1 : 0) + node.querySelectorAll(frame).length;
          }
        }
      }).observe(document.body, { childList: true, subtree: true });
    });
    await page.getByTestId('view-node-mod-module-retry').click();
    await expect.poll(() => page.evaluate(() => (globalThis as unknown as { __accFrames: number }).__accFrames)).toBe(1);
    await expect(page.getByTestId('view-node-mod-module-unavailable')).toBeVisible({ timeout: 30_000 });
    expect(documents, 'Retry never reloads the page').toBe(before);
  });

  test("(browser) a disabled module's frame turns unavailable in place, and comes back on enable", async ({ page, request, moduleFixture }) => {
    // spec C9, C10, R10
    needBrowser();
    const module = await installed(request, moduleFixture);
    await awaitRef(request, module.id);
    await openFrame(page, request, module.key, 'render');
    const frame = frameOf(page);
    await expect(frame.getByTestId('acc-isolated-text')).toHaveText(`${module.key} from the view`);

    expect((await patchEnabled(request, admin, module.installId, false)).status).toBe(200);
    await expect(page.getByTestId('view-node-mod-module-unavailable')).toBeVisible({ timeout: 30_000 });
    await expect(page.getByTestId('view-node-mod-module-retry')).toHaveCount(0);
    await expect(page.getByTestId('view-node-mod-module-frame')).toHaveCount(0);

    expect((await patchEnabled(request, admin, module.installId, true)).status).toBe(200);
    await expect(frame.getByTestId('acc-isolated-text')).toHaveText(`${module.key} from the view`, { timeout: 30_000 });
  });
});
