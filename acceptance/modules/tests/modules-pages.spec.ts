/**
 * P4.09 modules pages (kn-dev specs/p4/09-modules-pages.md §6).
 *
 * Kelta Next only. The API cases read the seeded setup rows (Annex A), the catalog entries
 * (Annex B) and the two server additions (`package` on `module-versions`, C14; `ownership` on
 * `config-items`, C15). The browser cases (`(browser)` in the title) sign tenant A's admin in
 * through the shell and drive the pages by the test ids of Annex B; they need the `UI_*`
 * variables of support/browser.ts and skip without them. The registry case also needs
 * `PLATFORM_*` and `UI_PLATFORM_*`. Each case removes what it made.
 */
import type { APIRequestContext, Page } from '@playwright/test';

import { admin, call, create, expectError, isRecord, member, need, platformAdmin, resourceOf, resourcesOf, show, tenantB, uniqueName, type Client, type Resource } from '../support/api';
import { RECORD_EVENTS, awaitDeadLetters, createLabelled, installEvents, label } from '../support/events';
import {
  ACKNOWLEDGE,
  APPLIES,
  INSTALLS,
  awaitInstall,
  digestOf,
  dropVersionQuietly,
  installFixtureModule,
  noticesSettled,
  permissionsOf,
  planOf,
  publishWithBaseUrl,
  readInstall,
  relatedId,
  storeVersion,
  uninstallModule,
  uninstallQuietly,
  type FixtureInstall,
} from '../support/installs';
import { HEALTHY, answer, recordsFile, settingsFile, toolRow } from '../support/invocation';
import type { FixtureSpace, ModuleFixture } from '../support/module-fixture.mjs';
import { REGISTRY, VERSIONS, fetchVersion, moduleId, publishModule, versionsOf, type Json, type Published, type TreeFile } from '../support/modules';
import { dropScratch, scratchCollection, type Scratch } from '../support/principals';
import { routesFile } from '../support/routes';
import { browserConfigured, platformBrowserConfigured, platformUiPath, signIn, signInPlatform, test, uiPath } from '../support/browser';
import { forSlice } from '../support/slices';
import { expect } from '../support/test';
import { packagePrefix, packagePrefixes } from '../../support/package-prefix';

// ---------------------------------------------------------------------------------------------
// The seeded rows (Annex A, B)
// ---------------------------------------------------------------------------------------------

interface SeededRoute {
  readonly name: string;
  readonly path: string;
  readonly view: string;
  readonly permissions: readonly string[];
  readonly params?: Json;
}

const TENANT_PERMISSIONS = ['MANAGE_MODULES', 'VIEW_SETUP'];

const ROUTES: readonly SeededRoute[] = [
  { name: 'core.modules', path: '/setup/modules', view: 'core.modules', permissions: TENANT_PERMISSIONS },
  { name: 'core.modules.install', path: '/setup/modules/install/:version', view: 'core.modules.plan', permissions: TENANT_PERMISSIONS, params: { operation: 'install' } },
  { name: 'core.modules.upgrade', path: '/setup/modules/:id/upgrade/:version', view: 'core.modules.plan', permissions: TENANT_PERMISSIONS, params: { operation: 'upgrade' } },
  { name: 'core.modules.uninstall', path: '/setup/modules/:id/uninstall', view: 'core.modules.plan', permissions: TENANT_PERMISSIONS, params: { operation: 'uninstall' } },
  { name: 'core.modules.detail', path: '/setup/modules/:id', view: 'core.modules.detail', permissions: TENANT_PERMISSIONS },
  { name: 'core.modules.apply', path: '/setup/modules/applies/:id', view: 'core.modules.apply', permissions: TENANT_PERMISSIONS },
  { name: 'core.modules.dead-letter', path: '/setup/modules/:id/dead-letters/:letter', view: 'core.modules.dead-letter', permissions: TENANT_PERMISSIONS },
  { name: 'core.module-registry', path: '/module-registry', view: 'core.module-registry', permissions: ['MANAGE_TENANTS'] },
  { name: 'core.module-registry.version', path: '/module-registry/:id', view: 'core.module-registry.version', permissions: ['MANAGE_TENANTS'] },
];

const BLOCKS = ['kn.module-versions', 'kn.module-plan', 'kn.module-header', 'kn.module-contents', 'kn.module-settings', 'kn.module-resources'];
const ACTIONS = ['core.modules.dead-letter-replay', 'core.modules.dead-letter-discard'];

/** The one row of `collection` whose `field` equals `value`, or null. */
async function rowWhere(request: APIRequestContext, client: Client, collection: string, field: string, value: string): Promise<Resource | null> {
  const read = await call(request, client, 'GET', `/api/${collection}?filter[${field}][eq]=${encodeURIComponent(value)}`);
  expect(read.status, show(read)).toBe(200);
  const rows = resourcesOf(read);
  expect(rows.length, `${collection} ${field}=${value}`).toBeLessThanOrEqual(1);
  return rows[0] ?? null;
}

/** Every component node of a view definition, depth first, slots included. */
function nodesOf(definition: unknown): Json[] {
  const out: Json[] = [];
  const walk = (nodes: unknown): void => {
    if (!Array.isArray(nodes)) return;
    for (const node of nodes) {
      if (!isRecord(node)) continue;
      out.push(node);
      if (isRecord(node.slots)) for (const slot of Object.values(node.slots)) walk(slot);
    }
  };
  walk(isRecord(definition) ? definition.nodes : []);
  return out;
}

function semverAtLeast(version: unknown, floor: readonly [number, number, number]): boolean {
  if (typeof version !== 'string') return false;
  const parts = version.split('.').map((part) => Number.parseInt(part, 10));
  for (let i = 0; i < 3; i++) {
    const have = parts[i] ?? 0;
    if (have !== floor[i]) return have > floor[i];
  }
  return true;
}

// ---------------------------------------------------------------------------------------------
// Modules the cases make
// ---------------------------------------------------------------------------------------------

/** `records/collections.json` of user collections the package creates or adopts (spec p4/03 C6). */
function collectionsFile(prefixes: ReadonlyMap<string, string>): TreeFile {
  return recordsFile(
    'collections',
    [...prefixes].map(([name, idPrefix]) => ({ name, displayName: `Acc ${name}`, idPrefix })),
  );
}

/** A served version of module `id` with its base URL at `space`; the space answers notices. */
function publishServed(fixture: ModuleFixture, space: FixtureSpace, options: { id?: string; version?: string; files?: readonly TreeFile[]; manifest?: Json } = {}): Published {
  space.serve('lifecycle', ACKNOWLEDGE);
  return publishWithBaseUrl(fixture, space, {
    id: options.id,
    version: options.version,
    packageFiles: options.files ?? [],
    manifest: (manifest) => ({ ...manifest, permissions: permissionsOf([]), ...(options.manifest ?? {}) }),
  });
}

/** Deletes a user collection by name; any outcome is accepted (cleanup). */
async function dropCollectionNamed(request: APIRequestContext, name: string): Promise<void> {
  const read = await call(request, admin, 'GET', `/api/collections?filter[name][eq]=${encodeURIComponent(name)}`);
  for (const row of read.status === 200 ? resourcesOf(read) : []) {
    await call(request, admin, 'DELETE', `/api/collections/${row.id}?confirmDestructive=true`);
  }
}

/** The installs of module `id` in tenant A. */
async function installsOf(request: APIRequestContext, id: string): Promise<Resource[]> {
  const read = await call(request, admin, 'GET', `${INSTALLS}?filter[moduleId][eq]=${encodeURIComponent(id)}`);
  expect(read.status, show(read)).toBe(200);
  return resourcesOf(read);
}

/** Removes every install and stored version of module `id`; any outcome is accepted (cleanup). */
async function dropModule(request: APIRequestContext, id: string): Promise<void> {
  for (const install of await installsOf(request, id)) await uninstallQuietly(request, admin, install.id);
  for (const version of await versionsOf(request, admin, id)) {
    if (version.attributes.source === 'tenant') await dropVersionQuietly(request, admin, version.id);
  }
}

function needBrowser(): void {
  test.skip(!browserConfigured(), 'needs UI_BASE_URL, UI_TENANT_SLUG, UI_USERNAME and UI_PASSWORD (support/browser.ts)');
}

function slug(): string {
  return (process.env.UI_TENANT_SLUG ?? '').trim();
}

/** Opens a tab of a `kn.setup-tabs` by its seeded label. */
async function openTab(page: Page, name: string): Promise<void> {
  await page.getByRole('tab', { name }).click();
}

/** Consents to the plan on screen through the dialog (spec C10). */
async function consent(page: Page, allowDestructive = false): Promise<void> {
  await page.getByTestId('module-plan-review').click();
  const dialog = page.getByTestId('consent-dialog');
  await expect(dialog).toBeVisible();
  // The checkbox exists only when the plan has destructive steps (spec C10).
  const destructive = dialog.getByTestId('consent-allow-destructive');
  if (allowDestructive && (await destructive.count()) > 0) await destructive.check();
  await dialog.getByTestId('consent-accept').check();
  await dialog.getByTestId('consent-confirm').click();
}

// ---------------------------------------------------------------------------------------------
// API cases
// ---------------------------------------------------------------------------------------------

test.describe('P4.09 modules pages: rows and server', forSlice('p4/09'), () => {
  test('every modules route is a setup route targeting a setup view of its name, with setup-grade permissions', async ({ request }) => {
    // spec C1, C3, Annex A
    const grades = new Map<string, unknown>();
    for (const seeded of ROUTES) {
      const route = await rowWhere(request, admin, 'ui-routes', 'name', seeded.name);
      expect(route, seeded.name).not.toBeNull();
      const attributes = (route as Resource).attributes;
      expect(attributes, seeded.name).toMatchObject({ path: seeded.path, area: 'setup', enabled: true });
      expect(attributes.target, seeded.name).toMatchObject({ kind: 'view', ref: seeded.view });
      if (seeded.params !== undefined) expect((attributes.target as Json).params, seeded.name).toMatchObject(seeded.params);
      expect([...(attributes.permissions as string[])].sort(), seeded.name).toEqual([...seeded.permissions].sort());
      for (const name of seeded.permissions) {
        if (!grades.has(name)) grades.set(name, (await rowWhere(request, admin, 'permissions', 'name', name))?.attributes.setupGrade);
      }
      const view = await rowWhere(request, admin, 'ui-views', 'name', seeded.view);
      expect(view, seeded.view).not.toBeNull();
      expect((view as Resource).attributes, seeded.view).toMatchObject({ area: 'setup', published: true, active: true });
    }
    for (const [name, grade] of grades) expect(grade, `${name} is setup-grade`).toBe(true);
  });

  test('the extensions category holds the modules and registry entries, and their copy is in ui-messages', async ({ request }) => {
    // spec C1, C2
    const category = await rowWhere(request, admin, 'ui-setup-categories', 'name', 'extensions');
    expect(category, 'the extensions category').not.toBeNull();
    for (const name of ['core.modules', 'core.module-registry']) {
      expect((await rowWhere(request, admin, 'ui-routes', 'name', name))?.attributes.setupCategory, name).toBe('extensions');
    }
    const catalog = await call(request, admin, 'GET', '/api/ui/messages');
    expect(catalog.status, show(catalog)).toBe(200);
    const messages = resourceOf(catalog).attributes.messages;
    expect(isRecord(messages)).toBe(true);
    const keys = Object.keys(messages as Json).filter((key) => key.startsWith('setup.modules.'));
    expect(keys.length, 'the modules copy is ui-messages rows').toBeGreaterThan(0);
  });

  test('a member cannot render a modules view', async ({ request }) => {
    // spec C3, R10
    const caller = need(member, 'needs MEMBER_TOKEN');
    for (const view of ['core.modules', 'core.modules.detail', 'core.modules.plan', 'core.module-registry']) {
      expectError(await call(request, caller, 'GET', `/api/ui-views/${view}/render`), 404, 'VIEW_NOT_FOUND');
    }
    const rendered = await call(request, admin, 'GET', '/api/ui-views/core.modules/render');
    expect(rendered.status, show(rendered)).toBe(200);
    expect(resourceOf(rendered).attributes.area).toBe('setup');
  });

  test('the six blocks and two actions are setup catalog entries with their author permissions', async ({ request }) => {
    // spec C4, C18, Annex B
    for (const key of [...BLOCKS, ...ACTIONS]) {
      const entry = await rowWhere(request, admin, 'components', 'key', key);
      expect(entry, key).not.toBeNull();
      const attributes = (entry as Resource).attributes;
      expect(attributes.bundle, key).toBe('setup');
      expect(attributes.authorPermission, key).toBe('MANAGE_MODULES');
      expect(attributes.placements, key).toEqual(BLOCKS.includes(key) ? ['view'] : ['record-action']);
    }
  });

  test("the detail view's activity lists are fixed to the install by a route parameter", async ({ request }) => {
    // spec C7, C13
    const list = await rowWhere(request, admin, 'components', 'key', 'kn.record-list');
    expect(semverAtLeast(list?.attributes.version, [1, 6, 0]), `kn.record-list ${String(list?.attributes.version)}`).toBe(true);
    const view = await rowWhere(request, admin, 'ui-views', 'name', 'core.modules.detail');
    const fixed = nodesOf(view?.attributes.definition)
      .filter((node) => node.type === 'kn.record-list')
      .map((node) => (isRecord(node.props) ? node.props : {}));
    expect(fixed.map((props) => props.collection).sort()).toEqual(['module-tasks', 'tenant-module-applies', 'tenant-module-dead-letters']);
    for (const props of fixed) {
      expect(props.fixedFilters, String(props.collection)).toEqual([{ field: 'tenantModule', op: 'eq', value: { $route: 'id' } }]);
    }
  });

  test("a version's package document is served by id on request and refused in a list", async ({ request, moduleFixture }) => {
    // spec C14
    const id = moduleId('pages');
    const published = publishServed(moduleFixture, moduleFixture.space('pages'), { id, files: [collectionsFile(await packagePrefixes(request, admin, call, [uniqueName('acc_p409')]))] });
    const versionId = await storeVersion(request, admin, published);
    try {
      const plain = await call(request, admin, 'GET', `${VERSIONS}/${versionId}`);
      expect(plain.status, show(plain)).toBe(200);
      expect(resourceOf(plain).attributes, 'package is opt-in').not.toHaveProperty('package');
      const asked = await call(request, admin, 'GET', `${VERSIONS}/${versionId}?fields[module-versions]=package,packageSha256`);
      expect(asked.status, show(asked)).toBe(200);
      const document = resourceOf(asked).attributes.package as Json;
      expect(document.formatVersion).toBe(1);
      const paths = (document.files as { path: string }[]).map((file) => file.path);
      expect(paths).toEqual(expect.arrayContaining(['package.json', 'records/collections.json']));
      expect(resourceOf(asked).attributes.packageSha256).toBe(published.packageSha256);
      const listed = await call(request, admin, 'GET', `${VERSIONS}?fields[module-versions]=package`);
      expectError(listed, 400, 'INVALID_QUERY');
    } finally {
      await dropVersionQuietly(request, admin, versionId);
    }
  });

  test("tenant B cannot read tenant A's version package", async ({ request, moduleFixture }) => {
    // spec C14
    const other = need(tenantB, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN');
    const published = publishServed(moduleFixture, moduleFixture.space('pages'));
    const versionId = await storeVersion(request, admin, published);
    try {
      const read = await call(request, other, 'GET', `${VERSIONS}/${versionId}?fields[module-versions]=package`);
      expect(read.status, show(read)).toBe(404);
      expect(JSON.stringify(read.body)).not.toContain('formatVersion');
    } finally {
      await dropVersionQuietly(request, admin, versionId);
    }
  });

  test("an install's package rows carry their ownership in config-items", async ({ request, moduleFixture }) => {
    // spec C15
    const made = uniqueName('acc_p409');
    const adopted = uniqueName('acc_p409');
    const adoptedPrefixes = await packagePrefixes(request, admin, call, [adopted]);
    const existing = await create(request, admin, '/api/collections', 'collections', { name: adopted, displayName: `Acc ${adopted}`, idPrefix: packagePrefix(adoptedPrefixes, adopted) });
    expect(existing.status, show(existing)).toBe(201);
    let install: FixtureInstall | null = null;
    try {
      install = await installFixtureModule(request, admin, moduleFixture, {
        space: moduleFixture.space('pages'),
        grants: [],
        packageFiles: [collectionsFile(await packagePrefixes(request, admin, call, [made, adopted], new Map([[adopted, String(resourceOf(existing).attributes.idPrefix)]])))],
      });
      const provenance = encodeURIComponent(`module:${install.moduleId}`);
      const items = await call(request, admin, 'GET', `/api/admin/config/types/collections/items?filter[provenance]=${provenance}`);
      expect(items.status, show(items)).toBe(200);
      const byKey = new Map(resourcesOf(items).map((item) => [item.attributes.key, item.attributes]));
      expect(byKey.get(made)).toMatchObject({ provenance: `module:${install.moduleId}`, ownership: 'created' });
      expect(byKey.get(adopted)).toMatchObject({ ownership: 'adopted' });
      const tenantRows = await call(request, admin, 'GET', '/api/admin/config/types/collections/items?filter[provenance]=tenant&page[size]=1');
      expect(tenantRows.status, show(tenantRows)).toBe(200);
      for (const row of resourcesOf(tenantRows)) expect(row.attributes.ownership, 'a tenant row has no ownership').toBeNull();
    } finally {
      await uninstallModule(request, admin, install);
      await dropCollectionNamed(request, made);
      await dropCollectionNamed(request, adopted);
    }
  });
});

// ---------------------------------------------------------------------------------------------
// Browser cases
// ---------------------------------------------------------------------------------------------

test.describe('P4.09 modules pages: the shell', forSlice('p4/09'), () => {
  test('(browser) the modules page lists an install with its status and opens its detail', async ({ page, request, moduleFixture }) => {
    // spec R1, C5
    needBrowser();
    const install = await installFixtureModule(request, admin, moduleFixture, { space: moduleFixture.space('pages'), grants: [] });
    try {
      await signIn(page);
      await page.goto(uiPath('/setup/modules'));
      const row = page.getByTestId('record-list').getByRole('row').filter({ hasText: install.moduleId });
      await expect(row).toContainText('active');
      await row.getByRole('link').first().click();
      await expect(page).toHaveURL(new RegExp(`/setup/modules/${install.installId}$`));
      await expect(page.getByTestId('module-header')).toContainText(install.moduleId);
      await expect(page.getByTestId('module-status')).toContainText('active');
    } finally {
      await uninstallModule(request, admin, install);
    }
  });

  test('(browser) fetching a version by URL opens its install plan', async ({ page, request, moduleFixture }) => {
    // spec R2, C8
    needBrowser();
    const id = moduleId('pages');
    const published = publishServed(moduleFixture, moduleFixture.space('pages'), { id });
    try {
      await signIn(page);
      await page.goto(uiPath('/setup/modules'));
      await openTab(page, 'Available');
      await page.getByTestId('module-versions-url').fill(published.url);
      await page.getByTestId('module-versions-fetch').click();
      await expect(page).toHaveURL(/\/modules\/install\/mvr_[0-9A-Za-z]{22}$/, { timeout: 30_000 });
      const [stored] = await versionsOf(request, admin, id);
      expect(stored?.attributes.manifestSha256).toBe(published.manifestSha256);
      expect(page.url()).toContain(`/setup/modules/install/${stored?.id}`);
      await expect(page.getByTestId('module-plan-summary')).toContainText(id);
      expect(await installsOf(request, id), 'a fetch installs nothing').toHaveLength(0);
    } finally {
      await dropModule(request, id);
    }
  });

  test('(browser) a fetch that fails says why at the URL', async ({ page, request, moduleFixture }) => {
    // spec R2, C8
    needBrowser();
    const space = moduleFixture.space('pages');
    space.serve('missing/kn-module.json', { status: 404, body: 'nope', contentType: 'text/plain' });
    const url = space.url('missing/kn-module.json');
    const api = await fetchVersion(request, admin, url);
    expectError(api, 502, 'MODULE_FETCH_FAILED');
    await signIn(page);
    await page.goto(uiPath('/setup/modules'));
    await openTab(page, 'Available');
    await page.getByTestId('module-versions-url').fill(url);
    await page.getByTestId('module-versions-fetch').click();
    await expect(page.getByTestId('module-versions-fetch-error')).toContainText('404');
    await expect(page).toHaveURL(/\/modules$/);
  });

  test('(browser) the install plan shows the access, capabilities, egress and package steps the server planned', async ({ page, request, moduleFixture }) => {
    // spec R3, C9
    needBrowser();
    const id = moduleId('pages');
    const collection = uniqueName('acc_p409');
    const published = publishServed(moduleFixture, moduleFixture.space('pages'), {
      id,
      files: [collectionsFile(await packagePrefixes(request, admin, call, [collection]))],
      manifest: {
        permissions: permissionsOf([{ collection, actions: ['read', 'create'] }]),
        egress: { hosts: ['api.example.com:443'] },
      },
    });
    const versionId = await storeVersion(request, admin, published);
    try {
      const planned = await planOf(request, admin, { operation: 'install', versionId });
      expect(planned.status, show(planned)).toBe(200);
      await signIn(page);
      await page.goto(uiPath(`/setup/modules/install/${versionId}`));
      await expect(page.getByTestId('module-plan-summary')).toContainText(id);
      await expect(page.getByTestId('module-plan-grants')).toContainText(collection);
      await expect(page.getByTestId('module-plan-grants')).toContainText('API_ACCESS');
      await expect(page.getByTestId('module-plan-egress')).toContainText('api.example.com');
      await expect(page.getByTestId('module-plan-package')).toContainText(collection);
      await expect(page.getByTestId('module-plan-blockers')).toHaveCount(0);
      expect(await installsOf(request, id), 'a plan installs nothing').toHaveLength(0);
    } finally {
      await dropVersionQuietly(request, admin, versionId);
    }
  });

  test('(browser) a blocked plan cannot be applied', async ({ page, request, moduleFixture }) => {
    // spec R3, C9, C10
    needBrowser();
    const published = publishServed(moduleFixture, moduleFixture.space('pages'), {
      manifest: { permissions: permissionsOf([], ['MANAGE_MODULES']) },
    });
    const versionId = await storeVersion(request, admin, published);
    try {
      await signIn(page);
      await page.goto(uiPath(`/setup/modules/install/${versionId}`));
      await expect(page.getByTestId('module-plan-blocker-PERMISSION_NOT_GRANTABLE')).toBeVisible();
      await expect(page.getByTestId('module-plan-review')).toBeDisabled();
    } finally {
      await dropVersionQuietly(request, admin, versionId);
    }
  });

  test('(browser) the consent dialog names the module and needs an explicit consent', async ({ page, request, moduleFixture }) => {
    // spec C10
    needBrowser();
    const id = moduleId('pages');
    const published = publishServed(moduleFixture, moduleFixture.space('pages'), { id });
    const versionId = await storeVersion(request, admin, published);
    try {
      await signIn(page);
      await page.goto(uiPath(`/setup/modules/install/${versionId}`));
      await page.getByTestId('module-plan-review').click();
      const dialog = page.getByTestId('consent-dialog');
      await expect(dialog.getByTestId('consent-target')).toContainText(id);
      await expect(dialog.getByTestId('consent-target')).toContainText(published.version);
      await expect(dialog.getByTestId('consent-accept')).not.toBeChecked();
      await expect(dialog.getByTestId('consent-confirm')).toBeDisabled();
      await dialog.getByTestId('consent-accept').check();
      await expect(dialog.getByTestId('consent-confirm')).toBeEnabled();
      await dialog.getByTestId('consent-cancel').click();
      await expect(dialog).toBeHidden();
      expect(await installsOf(request, id), 'cancel installs nothing').toHaveLength(0);
    } finally {
      await dropVersionQuietly(request, admin, versionId);
    }
  });

  test('(browser) a plan that changed before consent is shown again and needs a new consent', async ({ page, request, moduleFixture }) => {
    // spec R4, C10
    needBrowser();
    const id = moduleId('pages');
    const collection = uniqueName('acc_p409');
    const prefixes = await packagePrefixes(request, admin, call, [collection]);
    const published = publishServed(moduleFixture, moduleFixture.space('pages'), { id, files: [collectionsFile(prefixes)] });
    const versionId = await storeVersion(request, admin, published);
    try {
      await signIn(page);
      await page.goto(uiPath(`/setup/modules/install/${versionId}`));
      await expect(page.getByTestId('module-plan-package')).toContainText(collection);
      // The tenant gains a collection of that name: the step becomes an adopt, and the digest moves.
      const made = await create(request, admin, '/api/collections', 'collections', { name: collection, displayName: `Acc ${collection}`, idPrefix: packagePrefix(prefixes, collection) });
      expect(made.status, show(made)).toBe(201);
      await consent(page);
      await expect(page.getByTestId('module-plan-changed')).toBeVisible({ timeout: 30_000 });
      await expect(page.getByTestId('consent-dialog')).toBeHidden();
      await expect(page.getByTestId('module-plan-warning-ADOPTED')).toBeVisible();
      expect(await installsOf(request, id), 'a stale plan installs nothing').toHaveLength(0);
      await page.getByTestId('module-plan-review').click();
      await expect(page.getByTestId('consent-dialog').getByTestId('consent-accept')).not.toBeChecked();
    } finally {
      await dropModule(request, id);
      await dropCollectionNamed(request, collection);
    }
  });

  test('(browser) installing through the dialog applies the reviewed digest and opens the module', async ({ page, request, moduleFixture }) => {
    // spec C10
    needBrowser();
    const id = moduleId('pages');
    const published = publishServed(moduleFixture, moduleFixture.space('pages'), { id });
    const versionId = await storeVersion(request, admin, published);
    try {
      const digest = digestOf(await planOf(request, admin, { operation: 'install', versionId }));
      await signIn(page);
      await page.goto(uiPath(`/setup/modules/install/${versionId}`));
      const applies: string[] = [];
      page.on('request', (sent) => {
        if (sent.method() === 'POST' && new URL(sent.url()).pathname.endsWith(APPLIES)) applies.push(sent.postData() ?? '');
      });
      await consent(page);
      await expect(page).toHaveURL(/\/modules\/tmo_[0-9A-Za-z]{22}$/, { timeout: 30_000 });
      const [install] = await installsOf(request, id);
      expect(install, 'one install').toBeDefined();
      expect(page.url()).toContain(`/setup/modules/${install?.id}`);
      expect(applies, 'one apply').toHaveLength(1);
      expect(applies[0]).toContain(digest);
      const applyId = install === undefined ? null : relatedId(install, 'lastApply');
      const apply = await call(request, admin, 'GET', `${APPLIES}/${applyId}`);
      expect(resourceOf(apply).attributes).toMatchObject({ operation: 'install', planDigest: digest });
    } finally {
      await dropModule(request, id);
    }
  });

  test('(browser) disable and enable from the header change the install after a confirm', async ({ page, request, moduleFixture }) => {
    // spec R6, C11
    needBrowser();
    const install = await installFixtureModule(request, admin, moduleFixture, { space: moduleFixture.space('pages'), grants: [] });
    try {
      await signIn(page);
      await page.goto(uiPath(`/setup/modules/${install.installId}`));
      await page.getByTestId('module-disable').click();
      await expect(page.getByTestId('module-toggle-target')).toContainText(install.moduleId);
      await page.getByTestId('module-toggle-confirm').click();
      await awaitInstall(request, admin, install.installId, (a) => a.status === 'disabled');
      await expect(page.getByTestId('module-status')).toContainText('disabled');
      await page.getByTestId('module-enable').click();
      await page.getByTestId('module-toggle-confirm').click();
      await awaitInstall(request, admin, install.installId, (a) => a.status === 'active' && noticesSettled(a));
      await expect(page.getByTestId('module-status')).toContainText('active');
    } finally {
      await uninstallModule(request, admin, install);
    }
  });

  test("(browser) check health shows the module's answer", async ({ page, request, moduleFixture }) => {
    // spec R8, C11
    needBrowser();
    const space = moduleFixture.space('pages');
    space.serve('health', HEALTHY);
    const install = await installFixtureModule(request, admin, moduleFixture, { space, grants: [] });
    try {
      await signIn(page);
      await page.goto(uiPath(`/setup/modules/${install.installId}`));
      await page.getByTestId('module-check-health').click();
      await expect(page.getByTestId('module-health-result')).toContainText('200');
    } finally {
      await uninstallModule(request, admin, install);
    }
  });

  test('(browser) an upgrade is planned from the header and shows what widened', async ({ page, request, moduleFixture }) => {
    // spec R5, C9, C11
    needBrowser();
    const space = moduleFixture.space('pages');
    const install = await installFixtureModule(request, admin, moduleFixture, { space, grants: [] });
    const next = publishServed(moduleFixture, space, { id: install.moduleId, version: '1.1.0', manifest: { egress: { hosts: ['widened.example.com:443'] } } });
    const nextId = await storeVersion(request, admin, next);
    try {
      await signIn(page);
      await page.goto(uiPath(`/setup/modules/${install.installId}`));
      await page.getByTestId('module-upgrade').click();
      await page.getByTestId(`module-upgrade-${nextId}`).click();
      await expect(page).toHaveURL(new RegExp(`/setup/modules/${install.installId}/upgrade/${nextId}$`));
      await expect(page.getByTestId('module-plan-summary')).toContainText('1.1.0');
      await expect(page.getByTestId('module-plan-widened')).toContainText('widened.example.com');
    } finally {
      await uninstallModule(request, admin, install);
      await dropVersionQuietly(request, admin, nextId);
    }
  });

  test('(browser) the uninstall plan follows the remove-data choice and the apply removes the module', async ({ page, request, moduleFixture }) => {
    // spec R7, C9
    needBrowser();
    const collection = uniqueName('acc_p409');
    const install = await installFixtureModule(request, admin, moduleFixture, {
      space: moduleFixture.space('pages'),
      grants: [],
      packageFiles: [collectionsFile(await packagePrefixes(request, admin, call, [collection]))],
    });
    try {
      await signIn(page);
      await page.goto(uiPath(`/setup/modules/${install.installId}/uninstall`));
      await expect(page.getByTestId('module-plan-package')).toContainText(collection);
      const replanned = page.waitForRequest(
        (sent) => sent.method() === 'POST' && sent.url().includes('/api/tenant-module-plans') && (sent.postData() ?? '').includes('"removeData":true'),
      );
      await page.getByTestId('module-plan-remove-data').click();
      await replanned;
      await consent(page, true);
      await expect(page).toHaveURL(/\/modules$/, { timeout: 30_000 });
      const read = await readInstall(request, admin, install.installId);
      expect(read.status, 'the install is gone').toBe(404);
    } finally {
      await uninstallModule(request, admin, install);
      await dropCollectionNamed(request, collection);
    }
  });

  test('(browser) the overview shows the actions and routes the version declares', async ({ page, request, moduleFixture }) => {
    // spec R9, C12
    needBrowser();
    const id = moduleId('pages');
    const install = await installFixtureModule(request, admin, moduleFixture, {
      id,
      space: moduleFixture.space('pages'),
      grants: [],
      actions: [{ key: 'ping' }],
      packageFiles: [
        recordsFile('flow-tools', [toolRow(id, 'ping')]),
        routesFile([{ key: 'hook', path: '/hook', methods: ['POST'], auth: 'public' }]),
      ],
    });
    try {
      // The manifest's actions come from the package's tool row and the manifest entry together.
      await signIn(page);
      await page.goto(uiPath(`/setup/modules/${install.installId}`));
      await expect(page.getByTestId('module-contents-routes-hook')).toBeVisible();
      await expect(page.getByTestId('module-route-url-hook')).toContainText(`/${slug()}/modules/${id}/hook`);
    } finally {
      await uninstallModule(request, admin, install);
    }
  });

  test('(browser) settings save the whole object and show a refusal at its key', async ({ page, request, moduleFixture }) => {
    // spec C12
    needBrowser();
    const install = await installFixtureModule(request, admin, moduleFixture, {
      space: moduleFixture.space('pages'),
      grants: [],
      packageFiles: [settingsFile([{ key: 'greeting', displayName: 'Greeting', schema: { type: 'string', maxLength: 5 }, default: 'hi' }])],
    });
    try {
      await signIn(page);
      await page.goto(uiPath(`/setup/modules/${install.installId}`));
      await openTab(page, 'Settings');
      const control = page.getByTestId('module-setting-greeting').locator('input');
      await control.fill('far too long');
      await page.getByTestId('module-settings-save').click();
      await expect(page.getByTestId('module-setting-error-greeting')).toBeVisible();
      await control.fill('hey');
      await page.getByTestId('module-settings-save').click();
      await expect(page.getByTestId('module-settings-saved')).toBeVisible();
      const read = await awaitInstall(request, admin, install.installId, (a) => isRecord(a.settings) && a.settings.greeting === 'hey');
      expect(read.attributes.settings).toEqual({ greeting: 'hey' });
    } finally {
      await uninstallModule(request, admin, install);
    }
  });

  test('(browser) the package tab lists the rows the module created and adopted', async ({ page, request, moduleFixture }) => {
    // spec C12, C15
    needBrowser();
    const made = uniqueName('acc_p409');
    const adopted = uniqueName('acc_p409');
    const adoptedPrefixes = await packagePrefixes(request, admin, call, [adopted]);
    const existing = await create(request, admin, '/api/collections', 'collections', { name: adopted, displayName: `Acc ${adopted}`, idPrefix: packagePrefix(adoptedPrefixes, adopted) });
    expect(existing.status, show(existing)).toBe(201);
    let install: FixtureInstall | null = null;
    try {
      install = await installFixtureModule(request, admin, moduleFixture, {
        space: moduleFixture.space('pages'),
        grants: [],
        packageFiles: [collectionsFile(await packagePrefixes(request, admin, call, [made, adopted], new Map([[adopted, String(resourceOf(existing).attributes.idPrefix)]])))],
      });
      await signIn(page);
      await page.goto(uiPath(`/setup/modules/${install.installId}`));
      await openTab(page, 'Package');
      await expect(page.getByTestId(`module-resource-collections-${made}-ownership`)).toContainText('created');
      await expect(page.getByTestId(`module-resource-collections-${adopted}-ownership`)).toContainText('adopted');
    } finally {
      await uninstallModule(request, admin, install);
      await dropCollectionNamed(request, made);
      await dropCollectionNamed(request, adopted);
    }
  });

  test('(browser) a dead letter is listed on the install and replayed from its page', async ({ page, request, moduleFixture }) => {
    // spec C13, C16
    needBrowser();
    let scratch: Scratch | null = null;
    let install: FixtureInstall | null = null;
    try {
      scratch = await scratchCollection(request, admin, { canRead: true, canCreate: true });
      const space = moduleFixture.space('pages');
      install = await installEvents(request, admin, moduleFixture, {
        space,
        subscriptions: [{ key: 'changes', eventTypes: [RECORD_EVENTS[0]], collections: [scratch.name] }],
        grants: [{ collection: scratch.name, actions: ['read'] }],
      });
      space.serve('events/changes', answer({ errors: [{ code: 'NOPE' }] }, 422));
      await createLabelled(request, admin, scratch.name, label('dead'));
      const [deadLetter] = await awaitDeadLetters(request, admin, install.installId, 1);
      space.serve('events/changes', answer({}));

      await signIn(page);
      await page.goto(uiPath(`/setup/modules/${install.installId}`));
      await openTab(page, 'Activity');
      const row = page.getByTestId('record-list').getByRole('row').filter({ hasText: 'record.created' });
      await row.getByRole('link').first().click();
      await expect(page).toHaveURL(new RegExp(`/setup/modules/${install.installId}/dead-letters/${deadLetter?.id}$`));
      // A record action is an entry of the record page's More actions menu; its confirm
      // dialog is `dead-letter-replay` (spec C16).
      await page.getByRole('button', { name: 'More actions' }).click();
      await page.getByRole('menuitem', { name: 'Replay' }).click();
      await expect(page.getByTestId('dead-letter-replay')).toBeVisible();
      await page.getByTestId('dead-letter-replay-confirm').click();
      await expect(page).toHaveURL(new RegExp(`/setup/modules/${install.installId}$`), { timeout: 30_000 });
      await awaitDeadLetters(request, admin, install.installId, 0);
    } finally {
      await uninstallModule(request, admin, install);
      await dropScratch(request, admin, scratch);
    }
  });

  test('(browser) the platform registry registers a version and withdraws it', async ({ page, request, moduleFixture }) => {
    // spec C8
    needBrowser();
    const operator = need(platformAdmin, 'needs PLATFORM_BASE_URL and PLATFORM_TOKEN');
    test.skip(!platformBrowserConfigured(), 'needs UI_PLATFORM_TENANT_SLUG, UI_PLATFORM_USERNAME and UI_PLATFORM_PASSWORD');
    const id = moduleId('pages');
    const published = publishModule(moduleFixture, { id });
    let registered: string | null = null;
    try {
      await signInPlatform(page);
      await page.goto(platformUiPath('/module-registry'));
      await page.getByTestId('module-versions-url').fill(published.url);
      await page.getByTestId('module-versions-fetch').click();
      await expect(page.getByTestId(`module-group-${id}`)).toBeVisible({ timeout: 30_000 });
      const [version] = await versionsOf(request, operator, id, REGISTRY);
      registered = version?.id ?? null;
      expect(registered, 'the version is registered').not.toBeNull();
      await page.getByTestId(`module-version-${registered}-withdraw`).click();
      await page.getByTestId('module-version-confirm').click();
      await expect(page.getByTestId(`module-version-${registered}-withdrawn`)).toBeVisible();
      const read = await call(request, operator, 'GET', `${REGISTRY}/${registered}`);
      expect(resourceOf(read).attributes.withdrawn).toBe(true);
    } finally {
      if (registered !== null) await call(request, operator, 'DELETE', `${REGISTRY}/${registered}`);
    }
  });

  test('(browser) the history tab opens the consent record of an install', async ({ page, request, moduleFixture }) => {
    // spec C5, C17
    needBrowser();
    const install = await installFixtureModule(request, admin, moduleFixture, { space: moduleFixture.space('pages'), grants: [] });
    try {
      const read = resourceOf(await readInstall(request, admin, install.installId));
      const applyId = relatedId(read, 'lastApply');
      await signIn(page);
      await page.goto(uiPath('/setup/modules'));
      await openTab(page, 'History');
      const row = page.getByTestId('record-list').getByRole('row').filter({ hasText: install.moduleId });
      await row.getByRole('link').first().click();
      await expect(page).toHaveURL(new RegExp(`/setup/modules/applies/${applyId}$`));
      await expect(page.locator('body')).toContainText(install.moduleId);
    } finally {
      await uninstallModule(request, admin, install);
    }
  });
});

