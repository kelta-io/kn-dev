/**
 * P4.16 — retire module code UI (spec: kn-dev/specs/p4/16-retire-module-ui.md §6). A module's UI is
 * catalog views in its package: no door takes a manifest `ui` member or a package `components`
 * file, nothing serves module code, and kn-files', kn-observability's and kn-support's pages do
 * their jobs with the generic parts (G1, G2, G6–G9).
 *
 * The browser cases need kn-files and kn-observability, which every tenant of the gate stacks
 * holds (platform modules). The retired-version case needs `RETIRED_MODULE_VERSION_ID`: a stored
 * version of tenant A whose manifest has a `ui` member, from before the slice (the gate fixtures
 * seed it); it skips without one. `uninstalling a module removes its views and routes` (R3) is
 * spec p4/03's case in install-consent.spec.ts, kept as it is.
 */
import { wire } from '../../support/wire';
import { createHash, randomBytes } from 'node:crypto';
import { readFile } from 'node:fs/promises';

import { grantOwnedRecordAccess } from '../../support/owned-record-access';
import { admin, call, expectError, isRecord, member, need, platformAdmin, show, until } from '../support/api';
import { browserConfigured, memberConfigured, signIn, test, uiPath, viewPath } from '../support/browser';
import {
  blockersOf,
  installFixtureModule,
  planOf,
  setInstallEnabled,
  storeVersion,
  uninstallModule,
  type FixtureInstall,
  type Finding,
} from '../support/installs';
import { REGISTRY, metaOf, moduleId, publishModule, versionsOf, type Json } from '../support/modules';
import { Made, attachmentsTab, definition, fixtureCall, node, nodeId, parentRecord, settle, tenantView } from '../support/no-ui';
import { routesFile } from '../support/routes';
import { forSlice, sliceBuilt } from '../support/slices';
import { expect } from '../support/test';

/** The manifest member every door refuses (spec C1). */
const UI = { manifest: { path: 'ui/ui-manifest.json', sha256: '0'.repeat(64) } };
/** C1's constraint and pointer. */
const RETIRED = { pointer: '/ui', constraint: 'uiCodeRetired' };
/** A PNG's signature and a minimal IHDR: kn-files sniffs it as `image/png` (spec p6/04 C10). */
const PNG = Buffer.concat([
  Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
  Buffer.from('0000000d49484452000000010000000108060000001f15c489', 'hex'),
  randomBytes(64),
]);
/** kn-observability's routes as the shell calls them. */
const OBSERVABILITY = '/modules/kn-observability';

function needBrowser(): void {
  test.skip(!browserConfigured(), 'needs UI_BASE_URL, UI_TENANT_SLUG, UI_USERNAME and UI_PASSWORD (support/browser.ts)');
}

function sha256(bytes: Buffer): string {
  return createHash('sha256').update(bytes).digest('hex');
}

function expectFinding(found: readonly Finding[], code: string, where: Partial<Finding> = {}): void {
  expect(found, `${code} in ${JSON.stringify(found)}`).toContainEqual(expect.objectContaining({ code, ...where }));
}

/** The same request as `client` with another `Host`; status and first error code. */
async function asHost(request: Parameters<typeof call>[0], host: string): Promise<{ status: number; code: unknown }> {
  const base = new URL(admin.base);
  const response = await request.fetch(`${base.origin}/api/me`, {
    method: 'GET',
    headers: { host, accept: 'application/vnd.api+json' },
    failOnStatusCode: false,
    maxRedirects: 0,
  });
  let code: unknown = null;
  try {
    const body = (await response.json()) as { errors?: { code?: unknown }[] };
    code = body.errors?.[0]?.code ?? null;
  } catch {
    code = null;
  }
  return { status: response.status(), code };
}

test.describe('P4.16 no module UI code', forSlice('p4/16'), () => {
  // ---------------------------------------------------------------------------------------------
  // The doors (C1, C2, C5, C6)
  // ---------------------------------------------------------------------------------------------

  test('a tenant fetch of a manifest with ui is 422 INVALID_MANIFEST at /ui (uiCodeRetired)', async ({ request, moduleFixture }) => {
    const published = publishModule(moduleFixture, { manifest: (manifest) => ({ ...manifest, ui: UI }) });
    const result = await call(request, admin, 'POST', '/api/module-versions', { data: { type: 'module-versions', attributes: { url: published.url } } });
    const error = expectError(result, 422, 'INVALID_MANIFEST');
    expect(metaOf(error)).toMatchObject(RETIRED);
    expect(String(error.detail)).toContain('catalog views');
    expect(await versionsOf(request, admin, published.id)).toEqual([]);
  });

  test('an operator registration of a manifest with ui is 422 INVALID_MANIFEST at /ui', async ({ request, moduleFixture }) => {
    const operator = need(platformAdmin, 'needs PLATFORM_BASE_URL and PLATFORM_TOKEN');
    const published = publishModule(moduleFixture, { tier: 'platform', manifest: (manifest) => ({ ...manifest, ui: UI }) });
    const result = await call(request, operator, 'POST', REGISTRY, { data: { type: 'module-versions', attributes: { url: published.url } } });
    expect(metaOf(expectError(result, 422, 'INVALID_MANIFEST'))).toMatchObject(RETIRED);
    expect(await versionsOf(request, operator, published.id, REGISTRY)).toEqual([]);
  });

  test('a package with records/components.json plans PACKAGE_TYPE_NOT_ALLOWED', async ({ request, moduleFixture }) => {
    test.skip(!sliceBuilt('p4/03'), 'needs slice p4/03 (install plans)');
    const id = moduleId('p416');
    const components = {
      collection: 'components',
      records: [{ key: `${id}.widget`, name: 'Widget', kind: 'block', version: '1.0.0', placements: ['view'] }],
    };
    const published = publishModule(moduleFixture, {
      id,
      packageFiles: [{ path: 'records/components.json', content: `${JSON.stringify(components, null, 2)}\n` }],
    });
    const versionId = await storeVersion(request, admin, published);
    try {
      const plan = await planOf(request, admin, { operation: 'install', versionId });
      expectFinding(blockersOf(plan), 'PACKAGE_TYPE_NOT_ALLOWED', { meta: expect.objectContaining({ file: 'records/components.json' }) });
    } finally {
      await call(request, admin, 'DELETE', `/api/module-versions/${versionId}`);
    }
  });

  test('a stored retired version plans MODULE_UI_RETIRED at /ui', async ({ request }) => {
    const versionId = process.env.RETIRED_MODULE_VERSION_ID?.trim() ?? '';
    test.skip(versionId === '', 'needs RETIRED_MODULE_VERSION_ID: a stored version with a ui member, from before the slice');
    // The retired fixture is inserted in SQL and exports its stored UUID.
    const plan = await planOf(request, admin, { operation: 'install', versionId: wire('mvr', versionId) });
    expectFinding(blockersOf(plan), 'MODULE_UI_RETIRED', { pointer: '/ui' });
  });

  // ---------------------------------------------------------------------------------------------
  // Nothing serves module code (C12, C13, C17)
  // ---------------------------------------------------------------------------------------------

  test('GET /ui/modules/{any}/{any}/ui-manifest.json is 404', async ({ request }) => {
    // The retired bundle route was tenantless, at the origin's root; a path under the tenant's base
    // is a shell page and answers the SPA.
    const origin = { ...admin, base: new URL(admin.base).origin };
    const result = await call(request, origin, 'GET', `/ui/modules/${moduleId('p416')}/${'a'.repeat(64)}/ui-manifest.json`);
    expect(result.status, show(result)).toBe(404);
  });

  test('GET /api/ui/manifest has no moduleBundles or isolatedModules member', async ({ request }) => {
    const result = await call(request, admin, 'GET', '/api/ui/manifest');
    expect(result.status, show(result)).toBe(200);
    const data = isRecord(result.body.data) ? result.body.data : {};
    for (const part of [data.attributes, data.relationships]) {
      const members = isRecord(part) ? part : {};
      expect(members).not.toHaveProperty('moduleBundles');
      expect(members).not.toHaveProperty('isolatedModules');
    }
    const included = Array.isArray(result.body.included) ? result.body.included.filter(isRecord) : [];
    expect(included.map((resource) => resource.type)).not.toContain('ui-module-bundles');
    expect(included.map((resource) => resource.type)).not.toContain('ui-isolated-modules');
  });

  test('a request with the old isolated Host is answered as any other host', async ({ request }) => {
    const port = new URL(admin.base).port;
    const at = (name: string) => (port === '' ? name : `${name}:${port}`);
    const isolated = await asHost(request, at(process.env.ISOLATED_UI_HOST?.trim() || 'module-ui.localhost'));
    const other = await asHost(request, at(`acc-${randomBytes(4).toString('hex')}.localhost`));
    expect(isolated).toEqual(other);
  });

  test("the shell document's CSP has frame-src 'none'", async ({ request }) => {
    needBrowser();
    const response = await request.fetch(uiPath('/'), { failOnStatusCode: false });
    expect(response.status()).toBe(200);
    const csp = response.headers()['content-security-policy'] ?? '';
    expect(csp).toContain("frame-src 'none'");
    expect(csp).not.toContain('module-ui');
  });

  // ---------------------------------------------------------------------------------------------
  // The modules' pages from catalog parts (R1, R4–R7, C9–C11)
  // ---------------------------------------------------------------------------------------------

  // The upload stores bytes in kn-files' store (spec p6/04), which only the Phase 6 stacks run.
  test.describe('attachments with a store', forSlice('p6/04'), () => {
    test("(browser) kn-files attachments view lists, uploads, downloads and deletes a record's attachment", async ({ page, request }) => {
      needBrowser();
      const made = new Made();
      try {
        const parent = await parentRecord(request, made);
        await attachmentsTab(request, made, parent.collection, 'Files');
        await signIn(page);
        await page.goto(uiPath(`/app/o/${parent.collection}/${parent.record}`));
        await page.getByRole('tab', { name: 'Files' }).click();
        await expect(page.getByTestId(nodeId('list', '-table-empty'))).toBeVisible({ timeout: 60_000 });

        const name = `acc-${randomBytes(3).toString('hex')}.png`;
        await page.getByTestId(nodeId('upload', '-upload-input')).setInputFiles({ name, mimeType: 'image/png', buffer: PNG });
        const row = page.getByTestId(nodeId('list', '-table-row')).filter({ hasText: name });
        await expect(row).toBeVisible({ timeout: 60_000 });

        const [download] = await Promise.all([page.waitForEvent('download'), row.getByRole('button', { name: 'Download' }).click()]);
        expect(download.suggestedFilename()).toBe(name);
        const saved = await readFile(await download.path());
        expect(saved.length).toBe(PNG.length);
        expect(sha256(saved)).toBe(sha256(PNG));

        await row.getByRole('button', { name: 'Delete' }).click();
        await page.getByRole('alertdialog').getByRole('button', { name: 'Delete' }).click();
        await expect(row).toHaveCount(0, { timeout: 30_000 });
        const listed = await call(request, admin, 'GET', `/modules/kn-files/attachments?filter[collection]=${parent.collection}&filter[record]=${parent.record}`);
        expect(listed.status, show(listed)).toBe(200);
        expect(listed.body.data).toEqual([]);
      } finally {
        await made.drop(request);
      }
    });

    // The reader sees kn-files' view, which only the Phase 6 stacks install (spec p6/04).
    test('(browser) the attachments view hides upload and delete for a reader without edit', async ({ page, request }) => {
      needBrowser();
      test.skip(!memberConfigured() || member === null, 'needs UI_MEMBER_USERNAME, UI_MEMBER_PASSWORD and MEMBER_TOKEN (the same user)');
      const reader = need(member, 'needs MEMBER_TOKEN');
      const made = new Made();
      try {
        const parent = await parentRecord(request, made);
        made.grant(
          await grantOwnedRecordAccess(fixtureCall(request, admin), settle, sliceBuilt('p2/14'), { id: parent.collectionId, name: parent.collection }, { canRead: true }, fixtureCall(request, reader)),
        );
        await until(() => call(request, reader, 'GET', `/api/${parent.collection}/${parent.record}`), (r) => r.status === 200, 30_000);
        await attachmentsTab(request, made, parent.collection, 'Files');
        await signIn(page, true);
        await page.goto(uiPath(`/app/o/${parent.collection}/${parent.record}`));
        await page.getByRole('tab', { name: 'Files' }).click();
        await expect(page.getByTestId(nodeId('list-read-only', '-table'))).toBeVisible({ timeout: 60_000 });
        await expect(page.getByTestId(nodeId('upload'))).toHaveCount(0);
        await expect(page.getByTestId(nodeId('list'))).toHaveCount(0);
        await expect(page.getByRole('button', { name: 'Delete' })).toHaveCount(0);
      } finally {
        await made.drop(request);
      }
    });
  });

  test("(browser) kn-observability request list opens a request's spans and attributes", async ({ page, request }) => {
    needBrowser();
    const traced = await call(request, admin, 'GET', '/api/collections');
    const requestId = traced.headers['x-request-id'] ?? '';
    expect(requestId, 'X-Request-Id').not.toBe('');
    const listed = await until(
      () => call(request, admin, 'GET', `${OBSERVABILITY}/requests?filter[requestId]=${encodeURIComponent(requestId)}`),
      (r) => r.status === 200 && Array.isArray(r.body.data) && r.body.data.length > 0,
      120_000,
    );
    expect(listed.status, show(listed)).toBe(200);
    await signIn(page);
    await page.goto(uiPath('/m/kn-observability/requests'));
    await page.getByTestId(nodeId('filter-requestId', '-field-control')).fill(requestId);
    const row = page.getByTestId(nodeId('requests', '-table-row')).first();
    await expect(row).toBeVisible({ timeout: 60_000 });
    await row.getByTestId(nodeId('requests', '-table-action')).first().click();
    await expect.poll(() => new URL(page.url()).pathname).toMatch(/\/m\/kn-observability\/requests\/[0-9a-f]{32}$/);
    const span = page.getByTestId(nodeId('spans', '-tree-row')).first();
    await expect(span).toBeVisible({ timeout: 60_000 });
    await span.click();
    await expect(page.getByTestId(nodeId('attributes', '-list-item')).first()).toBeVisible({ timeout: 60_000 });
  });

  test('(browser) the range input reloads tiles, chart and endpoint table', async ({ page }) => {
    needBrowser();
    await signIn(page);
    await page.goto(uiPath('/m/kn-observability/overview'));
    await expect(page.getByTestId(nodeId('tile-requests')).getByTestId('kn-stat-value')).toBeVisible({ timeout: 60_000 });
    const reads: URL[] = [];
    page.on('request', (sent) => {
      const url = new URL(sent.url());
      if (url.pathname.includes(`${OBSERVABILITY}/metrics/`)) reads.push(url);
    });
    await page.getByTestId(nodeId('range')).getByTestId('kn-date-range-preset-7d').click();
    for (const route of ['summary', 'series', 'endpoints']) {
      await expect
        .poll(() => reads.filter((url) => url.pathname.endsWith(`/metrics/${route}`)).length, { message: `metrics/${route} read again`, timeout: 30_000 })
        .toBeGreaterThan(0);
    }
    const from = new Set(reads.map((url) => url.searchParams.get('filter[from]')));
    expect(from.size, 'every read takes the one new range').toBe(1);
    await expect(page.getByTestId(nodeId('chart-requests')).getByTestId('kn-chart')).toBeVisible({ timeout: 60_000 });
    await expect(page.getByTestId(nodeId('slowest-table', '-table'))).toBeVisible();
  });

  test('(browser) a module-route source whose module is disabled shows its node error; siblings render', async ({ page, request, moduleFixture }) => {
    needBrowser();
    test.skip(!sliceBuilt('p4/03') || !sliceBuilt('p4/06'), 'needs slices p4/03 and p4/06 (installs, module routes)');
    const made = new Made();
    let install: FixtureInstall | null = null;
    try {
      const space = moduleFixture.space('p416-disabled');
      space.serve('routes/items', {
        status: 200,
        contentType: 'application/vnd.api+json',
        body: JSON.stringify({ data: [{ type: 'items', id: '1', attributes: { name: 'first item' } }] }),
      });
      install = await installFixtureModule(request, admin, moduleFixture, {
        space,
        grants: [],
        packageFiles: [routesFile([{ key: 'items', path: '/items', methods: ['GET'], auth: 'required', permission: 'API_ACCESS' }])],
      });
      const view = await tenantView(
        request,
        made,
        definition(
          [
            { kind: 'text', id: 'note', value: 'Still rendered' },
            node('list', 'kn.data-table', '1.1.0', { source: 'items', columns: [{ label: 'Name', path: ['attributes', 'name'], format: 'text' }] }),
          ],
          { items: { kind: 'module-route', module: install.moduleId, route: 'items', activation: 'control' } } as Json,
        ),
      );
      await signIn(page);
      await page.goto(viewPath(view));
      await expect(page.getByText('first item')).toBeVisible({ timeout: 60_000 });

      await setInstallEnabled(request, admin, install, false);
      await page.reload();
      await expect(page.getByTestId(nodeId('list', '-table-error'))).toBeVisible({ timeout: 60_000 });
      await expect(page.getByText('Still rendered')).toBeVisible();
    } finally {
      await made.drop(request);
      await uninstallModule(request, admin, install);
    }
  });

  test('(browser) kn.html-document renders mail HTML with no script and parks remote images until Load images', async ({ page, request }) => {
    needBrowser();
    const made = new Made();
    try {
      const html =
        '<p>Hello reader</p><img alt="pixel" data-kn-remote-src="https://images.example.com/pixel.png"><script>parent.__knP416 = 1</script>';
      const view = await tenantView(
        request,
        made,
        definition([node('mail', 'kn.html-document', '1.0.0', { content: html, blockedImages: 1, height: 240, title: 'Mail' })]),
      );
      await signIn(page);
      await page.goto(viewPath(view));
      const frame = page.getByTestId(nodeId('mail', '-document-frame'));
      await expect(frame).toBeVisible({ timeout: 60_000 });
      expect(await frame.getAttribute('sandbox'), 'an empty sandbox: no script, no same origin').toBe('');
      expect(await frame.getAttribute('referrerpolicy')).toBe('no-referrer');
      const body = page.frameLocator(`[data-testid="${nodeId('mail', '-document-frame')}"]`);
      await expect(body.getByText('Hello reader')).toBeVisible();
      await expect(body.locator('img[src^="https:"]')).toHaveCount(0);
      expect(await page.evaluate(() => (globalThis as unknown as { __knP416?: number }).__knP416)).toBeUndefined();
      await expect(page.getByTestId(nodeId('mail', '-document-remote-images'))).toBeVisible();
      await page.getByTestId(nodeId('mail', '-document-load-images')).click();
      await expect(body.locator('img[src="https://images.example.com/pixel.png"]')).toBeAttached();
      expect(await frame.getAttribute('sandbox'), 'loading images adds no sandbox token').toBe('');
      expect(await page.evaluate(() => (globalThis as unknown as { __knP416?: number }).__knP416)).toBeUndefined();
    } finally {
      await made.drop(request);
    }
  });
});
