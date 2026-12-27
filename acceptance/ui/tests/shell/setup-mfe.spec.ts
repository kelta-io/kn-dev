import { newCapturedContext } from '../../support/ui';
/**
 * P2.09a — the setup UI as a micro-frontend (spec: kn-dev/specs/p2/09a-setup-mfe.md §6). A user
 * who may open no setup route never loads a setup file and stays under the end-user JavaScript
 * budget; an admin loads the `setup` bundle only on a setup route; a broken bundle shows a notice
 * while the app keeps working; the import map is the one inline script, allowed by its hash.
 *
 * Kelta Next only (UI routes, markup and test ids are not external contract). Status
 * (2026-11-02): written with the spec; not yet run. Every case skips until slice p2/09a is built:
 * each describe takes `forSlice('p2/09a')` (../../support/slices.ts), which also tags it `@p2-09a`.
 * Environment: see ../../support/ui.ts.
 */
import type { Browser, Page, Response } from '@playwright/test';

import { cspHash, directive, firstModuleScript, inlineScripts, shellScriptSrc, watchCsp } from '../../support/csp';
import {
  END_USER_JS_BUDGET,
  MEMBER_DENIED_PATHS,
  NOT_FOUND_DESCRIPTION,
  RequestLog,
  SETUP_PREFIX,
  ScriptBytes,
  bundleNotice,
  waitForAny,
} from '../../support/setup-mfe';
import { forSlice } from '../../support/slices';
import {
  MEMBER,
  SLUG,
  STORAGE,
  UI_BASE_URL,
  WAITS,
  type Collection,
  type DataFactory,
  api,
  expect,
  isRecord,
  requireSlices,
  tenantPath,
  test,
} from '../../support/ui';

const MANIFEST = `${SETUP_PREFIX}ui-manifest.json`;
const MANIFEST_GLOB = `**${MANIFEST}`;
const ASSETS_GLOB = `**${SETUP_PREFIX}assets/**`;

/**
 * The end-user walk (spec D9): the home page, a record list and a new-record form of one
 * collection. A member may not be allowed the records themselves; the walk waits for the page or
 * its error, since it counts the code the pages need, not their data.
 */
async function endUserWalk(page: Page, collection: Collection, bytes = new ScriptBytes(page)): Promise<void> {
  await page.goto(tenantPath('/app/home'));
  await waitForAny(page.getByTestId('user-menu-button'));
  await bytes.settle();
  await page.goto(tenantPath(`/app/o/${collection.name}`));
  // A member without read access to the records gets the shell's access-denied page in place.
  await waitForAny(page.getByTestId('data-table'), page.getByTestId('empty-state'), page.getByTestId('error-message'), page.getByTestId('unauthorized-page'));
  await bytes.settle();
  await page.goto(tenantPath(`/app/o/${collection.name}/new`));
  await waitForAny(page.getByTestId('form-fields'), page.getByTestId('error-message'), page.getByTestId('unauthorized-page'));
  await bytes.settle();
}

/** A page in a context signed in as the member user. */
async function memberPage(browser: Browser): Promise<Page> {
  const context = await newCapturedContext(browser, { baseURL: UI_BASE_URL, storageState: STORAGE.member });
  return context.newPage();
}

/** Opens `/setup` and waits for the notice; the loader reloads the page once on the way (D8). */
async function expectNoticeOnSetup(page: Page): Promise<void> {
  await page.goto(tenantPath('/setup'));
  await expect(bundleNotice(page)).toBeVisible({ timeout: 30_000 });
  await expect(bundleNotice(page)).toHaveAttribute('role', 'alert');
  await expect(page.getByTestId('setup-home-page')).toHaveCount(0);
}

/** The end-user app still works while the bundle is broken (R6). */
async function expectAppStillWorks(page: Page): Promise<void> {
  await page.goto(tenantPath('/app/home'));
  await expect(page.getByTestId('user-menu-button')).toBeVisible();
  await expect(page.getByRole('heading', { level: 1 })).toBeVisible();
  await expect(bundleNotice(page)).toHaveCount(0);
}

async function collectionFor(data: DataFactory): Promise<Collection> {
  return data.titledCollection({canRead: true, canCreate: true});
}

test.describe('Setup MFE (member)', forSlice('p2/09a'), () => {
  requireSlices();
  test.skip(MEMBER === null, WAITS.member);
  test.use({ storageState: STORAGE.member });

  test("a member's walk loads no setup code and stays under the budget", async ({ page, data }) => {
    const collection = await collectionFor(data);
    const requests = new RequestLog(page);
    const bytes = new ScriptBytes(page);

    await endUserWalk(page, collection, bytes);

    expect(requests.setup(), 'requests under /ui/setup/').toEqual([]);
    const total = await bytes.total();
    expect(total, `decoded JavaScript of ${bytes.urls().length} files`).toBeGreaterThan(0);
    expect(total, `decoded JavaScript of the end-user walk (budget ${END_USER_JS_BUDGET})`).toBeLessThanOrEqual(
      END_USER_JS_BUDGET,
    );
  });

  test("a member's UI manifest holds no setup route, category or chrome", async ({ page }) => {
    const answer = page.waitForResponse((response) => new URL(response.url()).pathname.endsWith('/api/ui/manifest'));
    await page.goto(tenantPath('/app/home'));
    const response = await answer;
    expect(response.status()).toBe(200);
    // Spec p2/09a: `private, no-cache` with an ETag, revalidated (304 on a match).
    expect(response.headers()['cache-control'] ?? '').toBe('private, no-cache');
    expect(response.headers().etag ?? '').not.toBe('');

    // A JSON:API document (spec p2/40): the `ui-manifests` singleton, its two relationships always
    // included, `included` in each relationship's order.
    expect(response.headers()['content-type'] ?? '').toContain('application/vnd.api+json');
    const body = (await response.json()) as unknown;
    expect(isRecord(body)).toBe(true);
    const document = body as Record<string, unknown>;
    const data = isRecord(document.data) ? document.data : {};
    expect(data.type).toBe('ui-manifests');
    const relationships = isRecord(data.relationships) ? data.relationships : {};
    const linkage = (name: string): Record<string, unknown>[] => {
      const relationship = relationships[name];
      return isRecord(relationship) && Array.isArray(relationship.data) ? relationship.data.filter(isRecord) : [];
    };
    const included = Array.isArray(document.included) ? document.included.filter(isRecord) : [];
    const ofType = (type: string) => included.filter((resource) => resource.type === type);
    const routes = ofType('ui-routes').map((resource) => (isRecord(resource.attributes) ? resource.attributes : {}));
    expect(ofType('ui-routes').map((resource) => resource.id)).toEqual(linkage('routes').map((id) => id.id));
    expect(routes.map((route) => route.name)).toContain('core.app.home');
    for (const route of routes) {
      expect(route.area, String(route.name)).not.toBe('setup');
      expect(route.chrome, String(route.name)).not.toBe('setup');
      expect(route.setupCategory ?? null, String(route.name)).toBeNull();
    }
    expect(routes.map((route) => route.name)).not.toContain('core.setup');
    expect(linkage('setupCategories')).toEqual([]);
    expect(ofType('ui-setup-categories')).toEqual([]);
    await expect(page.getByTestId('user-menu-button')).toBeVisible();
  });

  test('setup paths show not-found and load nothing', async ({ page }) => {
    const requests = new RequestLog(page);
    for (const path of MEMBER_DENIED_PATHS) {
      await page.goto(tenantPath(path));
      // C3: the route is not in the member's table, so the page is not-found, in place.
      await expect(page).toHaveURL(new RegExp(`/${SLUG}${path}$`));
      const notFound = page.getByTestId('not-found-page');
      await expect(notFound, path).toBeVisible();
      await expect(notFound, path).toContainText(NOT_FOUND_DESCRIPTION);
    }
    // R4: no Setup item in the user menu.
    await page.goto(tenantPath('/app/home'));
    await page.getByTestId('user-menu-button').click();
    await expect(page.getByTestId('user-menu-sign-out')).toBeVisible();
    await expect(page.getByTestId('user-menu-setup')).toHaveCount(0);
    await page.keyboard.press('Escape');
    await page.waitForLoadState('networkidle');

    expect(requests.setup(), 'requests under /ui/setup/').toEqual([]);
  });
});

test.describe('Setup MFE (admin)', forSlice('p2/09a'), () => {
  requireSlices();

  test('end-user pages load no setup code, and setup loads the bundle', async ({ page }) => {
    const requests = new RequestLog(page);
    const setupResponses: Response[] = [];
    page.on('response', (response) => {
      if (new URL(response.url()).pathname.startsWith(SETUP_PREFIX)) {
        setupResponses.push(response);
      }
    });

    await page.goto(tenantPath('/app/home'));
    await expect(page.getByTestId('user-menu-button')).toBeVisible();
    await page.waitForLoadState('networkidle');
    // No prefetch: not even an admin loads the bundle on an end-user page (spec Router integration).
    expect(requests.setup(), 'requests under /ui/setup/ on the home page').toEqual([]);

    await page.getByTestId('user-menu-button').click();
    await page.getByTestId('user-menu-setup').click();
    await expect(page).toHaveURL(new RegExp(`/${SLUG}/setup$`));
    await expect(page.getByTestId('setup-home-page')).toBeVisible();

    const manifest = setupResponses.find((response) => new URL(response.url()).pathname === MANIFEST);
    expect(manifest, 'the bundle manifest was requested').toBeDefined();
    expect(manifest?.status()).toBe(200);
    expect(manifest?.headers()['cache-control'] ?? '').toContain('no-cache');

    const assets = setupResponses.filter((response) => new URL(response.url()).pathname.startsWith(`${SETUP_PREFIX}assets/`));
    expect(assets.length, 'bundle files loaded').toBeGreaterThan(0);
    for (const asset of assets) {
      const path = new URL(asset.url()).pathname;
      expect(path).toMatch(/\.js$/);
      expect(asset.status(), path).toBe(200);
      expect(asset.headers()['cache-control'] ?? '', path).toContain('immutable');
      expect(asset.headers()['content-type'] ?? '', path).toContain('javascript');
    }
  });

  test('a failing bundle reloads once, then shows the notice; the app still works', async ({ page }) => {
    test.setTimeout(120_000);
    const requests = new RequestLog(page);
    await page.route(MANIFEST_GLOB, (route) => route.fulfill({ status: 503, body: '' }));

    await expectNoticeOnSetup(page);
    // D8: the first failure reloads the page once; the second shows the notice. No loop.
    await page.waitForLoadState('networkidle');
    expect(requests.count(MANIFEST), 'manifest requests').toBe(2);
    expect(requests.setup().filter((path) => path !== MANIFEST), 'bundle files requested').toEqual([]);

    await expectAppStillWorks(page);
  });

  test('Retry loads setup once the bundle is back', async ({ page }) => {
    test.setTimeout(120_000);
    await page.route(MANIFEST_GLOB, (route) => route.fulfill({ status: 503, body: '' }));
    await expectNoticeOnSetup(page);

    await page.unroute(MANIFEST_GLOB);
    await page.getByTestId('bundle-retry').click();

    await expect(page.getByTestId('setup-home-page')).toBeVisible();
    await expect(bundleNotice(page)).toHaveCount(0);
    await expect(page).toHaveURL(new RegExp(`/${SLUG}/setup$`));
  });

  test('a tampered bundle file never runs', async ({ page }) => {
    test.setTimeout(120_000);
    let served = 0;
    // The marker survives the loader's one reload: sessionStorage belongs to the tab.
    await page.route(ASSETS_GLOB, (route) => {
      served += 1;
      return route.fulfill({
        status: 200,
        contentType: 'text/javascript',
        body: "sessionStorage.setItem('acc-p209a-tampered', 'ran'); export {};\n",
      });
    });

    await expectNoticeOnSetup(page);

    expect(served, 'tampered files served').toBeGreaterThan(0);
    // D7: every file is preloaded with its hash from the manifest, so the code never runs.
    expect(await page.evaluate(() => sessionStorage.getItem('acc-p209a-tampered'))).toBeNull();
    await expectAppStillWorks(page);
  });

  test("a manifest that does not match the shell's pin is refused", async ({ page }) => {
    test.setTimeout(120_000);
    const requests = new RequestLog(page);
    await page.route(MANIFEST_GLOB, async (route) => {
      const real = await route.fetch();
      const body = (await real.json()) as Record<string, unknown>;
      await route.fulfill({ response: real, json: { ...body, version: '0.0.0-acc-p209a' } });
    });

    await expectNoticeOnSetup(page);

    // D5, D7: the shell pins the manifest's hash, so a changed manifest loads no file of it.
    expect(requests.count(MANIFEST), 'manifest requests').toBeGreaterThan(0);
    expect(requests.setup().filter((path) => path !== MANIFEST), 'bundle files requested').toEqual([]);
    await expectAppStillWorks(page);
  });
});

test.describe('Setup MFE (CSP)', forSlice('p2/09a'), () => {
  requireSlices();

  test('script-src allows exactly the inline import map', async ({ request }) => {
    for (const path of ['/', `/${SLUG}/app/home`, `/${SLUG}/login`]) {
      const reply = await request.get(`${UI_BASE_URL}${path}`);
      expect(reply.status(), path).toBe(200);
      const html = await reply.text();
      const scripts = inlineScripts(html);
      expect(scripts.map((script) => script.type), path).toEqual(['importmap']);
      const headers = reply.headers();
      const csp = headers['content-security-policy'] ?? '';
      // C4: 'self' plus the hash the edge filled in from the shell's Kn-Script-Hashes (D3).
      expect(directive(csp, 'script-src'), path).toEqual(shellScriptSrc([cspHash(scripts[0]?.text ?? '')]));
      expect(csp, path).not.toContain('{scriptHashes}');
      expect(directive(csp, 'script-src'), path).not.toContain("'unsafe-inline'");
      // C5: the edge removes every Kn-* header of an upstream response.
      expect(Object.keys(headers).filter((name) => name.toLowerCase().startsWith('kn-')), path).toEqual([]);
    }
  });

  test('one import map before the module script, mapping only shell assets', async ({ request }) => {
    const reply = await request.get(`${UI_BASE_URL}/${SLUG}/app/home`);
    expect(reply.status()).toBe(200);
    const html = await reply.text();
    // No setup URL or key reaches any user's HTML (C1).
    expect(html).not.toContain(SETUP_PREFIX);

    const scripts = inlineScripts(html);
    expect(scripts).toHaveLength(1);
    const importMap = scripts[0];
    expect(importMap?.type).toBe('importmap');
    const entry = firstModuleScript(html);
    expect(entry, 'a module entry script').toBeGreaterThan(-1);
    expect(importMap?.index ?? Number.POSITIVE_INFINITY, 'the import map comes first').toBeLessThan(entry);

    const map = JSON.parse(importMap?.text ?? '{}') as unknown;
    expect(isRecord(map) && isRecord(map.imports)).toBe(true);
    const imports = (map as { imports: Record<string, unknown> }).imports;
    // D4: the shared singletons the bundles take from the shell; react at least.
    expect(Object.keys(imports)).toContain('react');
    for (const [specifier, target] of Object.entries(imports)) {
      expect(typeof target, specifier).toBe('string');
      expect(String(target), specifier).toMatch(/^\/ui\/shell\/assets\/[^/]+\.js$/);
      const facade = await request.get(`${UI_BASE_URL}${String(target)}`);
      expect(facade.status(), specifier).toBe(200);
      expect(facade.headers()['cache-control'] ?? '', specifier).toContain('immutable');
      expect(facade.headers()['content-type'] ?? '', specifier).toContain('javascript');
    }
  });

  test('members and admins run setup and app pages with no CSP violation', async ({ page, browser, data }) => {
    test.setTimeout(180_000);
    const collection = await collectionFor(data);

    const adminViolations = await watchCsp(page);
    for (const path of ['/setup', '/collections', '/collections/new', '/resources', '/users']) {
      await page.goto(tenantPath(path));
      await expect(page.getByRole('heading', { level: 1 }), path).toBeVisible();
      await expect(bundleNotice(page), path).toHaveCount(0);
    }
    await endUserWalk(page, collection);
    expect(await adminViolations()).toEqual([]);

    if (MEMBER !== null) {
      const member = await memberPage(browser);
      try {
        const memberViolations = await watchCsp(member);
        await endUserWalk(member, collection);
        expect(await memberViolations()).toEqual([]);
      } finally {
        await member.context().close();
      }
    }
  });
});

test.describe('Setup MFE (serving)', forSlice('p2/09a'), () => {
  requireSlices();

  test('a missing setup asset is 404, never index.html', async ({ request }) => {
    for (const path of [`${SETUP_PREFIX}assets/acc-p209a-missing-00000000.js`, `${SETUP_PREFIX}acc-p209a-missing`]) {
      const reply = await request.get(`${UI_BASE_URL}${path}`);
      expect(reply.status(), path).toBe(404);
      // Never the shell's index.html (R9, spec p1/11 C16): a module import of HTML fails obscurely.
      expect(await reply.text(), path).not.toMatch(/<script[^>]*src="\/ui\/shell\/assets\//i);
    }
  });
});

test.describe('Setup in the shared frame', forSlice('p8/36'), () => {
  requireSlices();

  test('setup draws its menu in the sidebar', async ({ page }) => {
    await page.goto(tenantPath('/setup'));
    const sidebar = page.getByTestId('nav-sidebar');
    await expect(sidebar.getByRole('navigation', { name: 'Setup' })).toBeVisible();
    await expect(sidebar.getByRole('link', { name: 'Back to app' })).toBeVisible();
    await expect(sidebar.getByTestId('user-menu-button')).toBeVisible();
    // Every group is closed on the setup home; a page opens its own.
    const open = sidebar.locator('[data-testid^="nav-group-"][aria-expanded="true"]');
    await expect(open).toHaveCount(0);
    await page.goto(tenantPath('/collections'));
    await expect(open).toHaveCount(1);
    await expect(sidebar.getByRole('link', { name: 'Collections', exact: true })).toHaveAttribute('aria-current', 'page');
  });

  test('at 800 px every setup page opens its menu, the flow designer included', async ({ page }) => {
    await page.setViewportSize({ width: 800, height: 900 });
    const flows = await api(page.request, 'GET', '/api/flows?page[size]=1');
    const flow = Array.isArray(flows.body.data) ? flows.body.data.find(isRecord) : undefined;
    const paths = ['/setup', '/collections', '/flows', ...(flow === undefined ? [] : [`/flows/${String(flow.id)}`])];
    for (const path of paths) {
      await page.goto(tenantPath(path));
      // The page itself, not the fallback frame that stands in while the setup chrome loads.
      await expect(page.getByRole('heading', { level: 1 }), path).toBeVisible();
      await page.getByRole('button', { name: 'Menu', exact: true }).click();
      const panel = page.getByTestId('nav-panel');
      await expect(panel.getByRole('navigation', { name: 'Setup' }), path).toBeVisible();
      await page.keyboard.press('Escape');
      await expect(panel, path).toHaveCount(0);
      await expect(page.getByRole('button', { name: 'Menu', exact: true }), path).toBeFocused();
    }
  });
});
