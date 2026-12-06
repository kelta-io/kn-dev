/** Draft P2/33: routes are rows, and an open shell follows them. No mocked replies. */
import AxeBuilder from '@axe-core/playwright';
import { forSlice } from '../support/slices';
import { api, attributes, definition, expect, heading, required, resource, signIn, test } from '../support/runtime';
import { patch, reset, row } from '../support/admin';
import { Owned, errorOf, expectFieldError, expectNoReload, key, makeRoute, makeView, manifest, markDocument, routeNames, routeRow, rowsOf, segment, shellPath, update, write } from '../support/routing';

const viewTarget = (ref: string) => ({ kind: 'view', ref });
const external = (url: string) => ({ kind: 'external', url });
const notFound = 'not-found-page';
const seeded = async (request: Parameters<typeof api>[0], name: string) => {
  const reply = await api(request, 'GET', `/api/ui-routes?filter[name][eq]=${encodeURIComponent(name)}`);
  expect(reply.status).toBe(200);
  const rows = reply.body.data as { id: string; attributes: { target: unknown } }[];
  expect(rows).toHaveLength(1);
  return rows[0];
};

test.describe('P2.33 routes and navigation', forSlice('p2/33'), () => {
  let owned: Owned;
  test.beforeEach(({ request }) => { owned = new Owned(request); });
  test.afterEach(async () => { await owned.drop(); });

  test('a route the caller may not open is absent and not found', async ({ page, request }) => {
    const view = await makeView(request, owned);
    const route = await makeRoute(request, owned, routeRow(`/${segment()}`, viewTarget(view.name), { permissions: ['CUSTOMIZE_APPLICATION'] }));
    expect(routeNames(await manifest(request))).toContain(route.name);
    expect(routeNames(await manifest(request, required('MEMBER_TOKEN')))).not.toContain(route.name);
    await signIn(page, true);
    await page.goto(shellPath(route.path));
    await expect(page.getByTestId(notFound)).toBeVisible();
    expect(await page.content()).not.toContain(route.name);
  });

  test('the app home is a redirect row', async ({ page, request }) => {
    const view = await makeView(request, owned);
    const home = await makeRoute(request, owned, routeRow(`/${segment()}`, viewTarget(view.name)));
    const app = await seeded(request, 'core.app');
    const before = app.attributes.target;
    expect((await update(request, 'ui-routes', app.id, { target: { kind: 'redirect', ref: home.name } })).status).toBe(200);
    try {
      await signIn(page);
      await page.goto(shellPath('/app'));
      await expect(page).toHaveURL(new RegExp(`${home.path}$`));
    } finally {
      expect((await update(request, 'ui-routes', app.id, { target: before })).status).toBe(200);
    }
  });

  test('a disabled target and a cycle are refused', async ({ request }) => {
    const view = await makeView(request, owned);
    const target = await makeRoute(request, owned, routeRow(`/${segment()}`, viewTarget(view.name)));
    const redirect = await makeRoute(request, owned, routeRow(`/${segment()}`, { kind: 'redirect', ref: target.name }));
    const disable = await update(request, 'ui-routes', target.id, { enabled: false });
    expect(disable.status).toBe(409);
    expect(errorOf(disable, 'IN_USE')).toBeDefined();
    const cycle = await update(request, 'ui-routes', target.id, { target: { kind: 'redirect', ref: redirect.name } });
    expect([400, 409]).toContain(cycle.status);
  });

  test('a tenant path opens a published view', async ({ page, request }) => {
    const view = await makeView(request, owned, definition([heading('Tenant path')]));
    const route = await makeRoute(request, owned, routeRow(`/${segment()}`, viewTarget(view.name)));
    await signIn(page, true);
    await page.goto(shellPath(route.path));
    await expect(page.getByRole('heading', { name: 'Tenant path' })).toBeVisible();
  });

  test('a view a route targets cannot be deleted', async ({ request }) => {
    const view = await makeView(request, owned);
    await makeRoute(request, owned, routeRow(`/${segment()}`, viewTarget(view.name)));
    const reply = await api(request, 'DELETE', `/api/ui-views/${view.id}`);
    expect(reply.status).toBe(409);
    expect(errorOf(reply, 'IN_USE')).toBeDefined();
  });

  test('external targets accept only safe absolute urls', async ({ request }) => {
    for (const url of ['javascript:alert(1)', 'data:text/html,x', '//example.com/x', 'https://user:secret@example.com/', '/relative', `https://example.com/${'a'.repeat(2048)}`]) {
      expectFieldError(await write(request, 'ui-routes', routeRow(`/${segment()}`, external(url))), 'routeExternalInvalid', 'target');
    }
    expectFieldError(await write(request, 'ui-routes', routeRow(`/${segment()}/:id`, external('https://example.com/'))), 'routeExternalInvalid', 'target');
    for (const url of ['https://example.com/', 'mailto:team@example.com', 'tel:+15550100']) {
      await makeRoute(request, owned, routeRow(`/${segment()}`, external(url)));
    }
  });

  test('an external route leaves the app', async ({ page, request }) => {
    const route = await makeRoute(request, owned, routeRow(`/${segment()}`, { ...external('https://example.com/'), newTab: false }));
    await page.route('https://example.com/**', reply => reply.fulfill({ status: 200, contentType: 'text/html', body: 'outside' }));
    await signIn(page);
    await page.goto(shellPath(route.path));
    await expect(page).toHaveURL('https://example.com/');
  });

  // Kn-dev spec ops/ui-portability R23: the web host's `openExternal` opens a new tab with noopener.
  test('an external route opens a new tab with noopener', async ({ context, page, request }) => {
    const out = await makeRoute(request, owned, routeRow(`/${segment()}`, { ...external('https://example.com/'), newTab: true }));
    const go = { kind: 'component', id: 'go', type: 'kn.action-button', componentVersion: '1.0.0', props: { label: 'Go out', route: out.name }, slots: {}, events: {} };
    const view = await makeView(request, owned, definition([heading('Leaves in a tab'), go]));
    const route = await makeRoute(request, owned, routeRow(`/${segment()}`, viewTarget(view.name)));
    await context.route('https://example.com/**', reply => reply.fulfill({ status: 200, contentType: 'text/html', body: 'outside' }));
    await signIn(page);
    await page.goto(shellPath(route.path));
    await expect(page.getByRole('heading', { name: 'Leaves in a tab' })).toBeVisible();
    const [tab] = await Promise.all([context.waitForEvent('page'), page.getByRole('link', { name: 'Go out' }).click()]);
    await tab.waitForLoadState();
    await expect(tab).toHaveURL('https://example.com/');
    expect(await tab.evaluate(() => window.opener), 'noopener: the new tab has no opener').toBeNull();
    await expect(page.getByRole('heading', { name: 'Leaves in a tab' }), 'the app stays where it was').toBeVisible();
    await tab.close();
  });

  test('a member can neither write nor list routes', async ({ request }) => {
    const member = required('MEMBER_TOKEN');
    expect((await api(request, 'GET', '/api/ui-routes', undefined, { token: member })).status).toBe(403);
    expect((await write(request, 'ui-routes', routeRow(`/${segment()}`, external('https://example.com/')), member)).status).toBe(403);
    const view = await makeView(request, owned);
    const route = await makeRoute(request, owned, routeRow(`/${segment()}`, viewTarget(view.name)));
    const foreign = await api(request, 'GET', `/api/ui-routes/${route.id}`, undefined, { base: required('TENANT_B_API_BASE_URL'), token: required('TENANT_B_TOKEN') });
    expect(foreign.status).toBe(404);
  });

  test('the validator refuses each bad row and writes nothing', async ({ request }) => {
    const view = await makeView(request, owned);
    const target = viewTarget(view.name);
    const path = `/${segment()}`;
    await makeRoute(request, owned, routeRow(`${path}/:a`, target));
    const cases: [ReturnType<typeof routeRow>, string, string][] = [
      [routeRow('/api/x', target), 'routePathReserved', 'path'],
      [routeRow('/internal/x', target), 'routePathReserved', 'path'],
      [routeRow('/actuator', target), 'routePathReserved', 'path'],
      [routeRow(`${path}/:b`, target), 'routePathCollision', 'path'],
      [routeRow(`/${segment()}`, target, { name: 'core.acc-mine' }), 'routeNameReserved', 'name'],
      [routeRow(`/${segment()}`, { kind: 'view', ref: key() }), 'routeTargetUnavailable', 'target'],
      [routeRow(`/${segment()}`, { kind: 'redirect', ref: 'core.app.record' }), 'routeParamUnbound', 'target'],
      [routeRow(`/${segment()}`, target, { permissions: ['NOT_A_PERMISSION'] }), 'routePermissionUnknown', 'permissions'],
    ];
    for (const [row, code, attribute] of cases) {
      expectFieldError(await write(request, 'ui-routes', row), code, attribute);
      expect(routeNames(await manifest(request))).not.toContain(row.name);
    }
  });

  test('stale writes and concurrent collisions leave one winner', async ({ request }) => {
    const view = await makeView(request, owned);
    const route = await makeRoute(request, owned, routeRow(`/${segment()}`, viewTarget(view.name)));
    const read = await api(request, 'GET', `/api/ui-routes/${route.id}`);
    const etag = String(read.headers.etag);
    expect((await update(request, 'ui-routes', route.id, { title: 'First' }, etag)).status).toBe(200);
    const stale = await update(request, 'ui-routes', route.id, { title: 'Second' }, etag);
    expect(stale.status).toBe(409);
    expect(errorOf(stale, 'STALE_WRITE')).toBeDefined();
    const path = `/${segment()}`;
    const replies = await Promise.all([1, 2].map(() => write(request, 'ui-routes', routeRow(path, viewTarget(view.name)))));
    expect(replies.map(reply => reply.status).sort()).toEqual([201, 400]);
    const won = replies.find(reply => reply.status === 201);
    owned.add('ui-routes', String(resource(won!.body).id));
  });

  test('setup routes change like any row and keep a permission', async ({ request }) => {
    const users = await seeded(request, 'core.users');
    const view = await makeView(request, owned);
    const before = (await api(request, 'GET', `/api/ui-routes/${users.id}`)).body;
    const { target, permissions, chrome } = attributes(before);
    try {
      for (const change of [{ target: viewTarget(view.name) }, { permissions: ['CUSTOMIZE_APPLICATION'] }, { chrome: 'none' }, { enabled: false }]) {
        expect((await update(request, 'ui-routes', users.id, change)).status, Object.keys(change)[0]).toBe(200);
      }
      expectFieldError(await update(request, 'ui-routes', users.id, { permissions: [] }), 'routeSetupPermission', 'permissions');
    } finally {
      expect((await update(request, 'ui-routes', users.id, { target, permissions, chrome, enabled: true })).status).toBe(200);
    }
  });

  test('a portal caller gets only portal rows', async ({ request }) => {
    const view = await makeView(request, owned);
    // Spec p5/10 C16: a portal route shows a portal view.
    const portalView = await makeView(request, owned, definition(), { area: 'portal' });
    const portal = await makeRoute(request, owned, routeRow(`/${segment()}`, viewTarget(portalView.name), { area: 'portal' }));
    const app = await makeRoute(request, owned, routeRow(`/${segment()}`, viewTarget(view.name)));
    const seen = await manifest(request, required('PORTAL_TOKEN'));
    expect(routeNames(seen)).toContain(portal.name);
    expect(routeNames(seen)).not.toContain(app.name);
    expect(rowsOf(seen, 'ui-routes').every(row => row.area === 'portal')).toBe(true);
    expect(routeNames(await manifest(request))).not.toContain(portal.name);
    expectFieldError(await write(request, 'ui-routes', routeRow(`/${segment()}`, viewTarget(view.name), { area: 'public' })), 'routeAreaUnknown', 'area');
  });

  test('a member route cannot pull setup code', async ({ request }) => {
    const component = { kind: 'component', ref: 'kn.record-list', params: { collection: 'users' } };
    const reply = await write(request, 'ui-routes', routeRow(`/${segment()}`, component, { chrome: 'setup' }));
    expectFieldError(reply, 'routeSetupCode', 'chrome');
    // A setup-bundle key as the target's ref: the catalog's `bundle: setup` says so (C7). p2/41 made
    // the setup pages views, so no setup key is placed on routes; the boundary holds for any key.
    const code = await write(request, 'ui-routes', routeRow(`/${segment()}`, { kind: 'component', ref: 'kn.setup-directory' }));
    expectFieldError(code, 'routeSetupCode', 'target');
    // A setup-bundle block a view may hold.
    const block = { kind: 'component', id: 'palette', type: 'kn.builder-palette', componentVersion: '1.0.0', props: {}, slots: {}, events: {} };
    const view = await makeView(request, owned, definition([block]), { area: 'setup' });
    expectFieldError(await write(request, 'ui-routes', routeRow(`/${segment()}`, viewTarget(view.name))), 'routeSetupCode', 'target');
    const plain = await makeView(request, owned);
    const refused = await update(request, 'ui-views', plain.id, { definition: definition([block]) });
    expect(refused.status).toBe(422);
    // A view write's diagnostics ride under VIEW_INVALID (spec p2/29).
    expect(errorOf(refused, 'VIEW_INVALID')?.meta).toMatchObject({ diagnostic: 'VIEW_SETUP_CODE' });
  });

  test('the stamp follows the caller\'s document', async ({ request }) => {
    const member = required('MEMBER_TOKEN');
    const first = await manifest(request);
    const memberFirst = await manifest(request, member);
    expect(first.version).toMatch(/^[0-9a-f]{64}$/);
    expect((await manifest(request)).version).toBe(first.version);
    const view = await makeView(request, owned);
    await makeRoute(request, owned, routeRow(`/${segment()}`, viewTarget(view.name), { permissions: ['CUSTOMIZE_APPLICATION'] }));
    expect((await manifest(request)).version).not.toBe(first.version);
    expect((await manifest(request, member)).version).toBe(memberFirst.version);
  });

  test('an open shell gains a route without a reload', async ({ page, request }) => {
    const view = await makeView(request, owned, definition([heading('Arrived live')]));
    await signIn(page, true);
    await page.goto(shellPath('/app'));
    // The shell has booted (its manifest read answered) before the route is written: a route written
    // during boot is a new document, not a change to an open shell.
    await expect(page.getByTestId('user-menu-button')).toBeVisible();
    await markDocument(page);
    const route = await makeRoute(request, owned, routeRow(`/${segment()}`, viewTarget(view.name)));
    const started = Date.now();
    await expect.poll(() => page.evaluate(path => {
      history.pushState(null, '', path);
      dispatchEvent(new PopStateEvent('popstate'));
      return document.body.innerText;
    }, shellPath(route.path)), { timeout: 5000 }).toContain('Arrived live');
    expect(Date.now() - started).toBeLessThanOrEqual(5000);
    await expectNoReload(page);
  });

  test('a renamed path keeps the mounted page', async ({ page, request }) => {
    const view = await makeView(request, owned, definition([heading('Still mounted')]));
    const route = await makeRoute(request, owned, routeRow(`/${segment()}`, viewTarget(view.name)));
    await signIn(page, true);
    await page.goto(shellPath(route.path));
    // A remount would render a new element, without the mark.
    const mounted = page.getByRole('heading', { name: 'Still mounted' });
    await mounted.evaluate(element => element.setAttribute('data-acc-kept', 'yes'));
    await markDocument(page);
    const next = `/${segment()}`;
    expect((await update(request, 'ui-routes', route.id, { path: next })).status).toBe(200);
    await expect(page).toHaveURL(new RegExp(`${next}$`), { timeout: 5000 });
    await expect(mounted).toHaveAttribute('data-acc-kept', 'yes');
    await expectNoReload(page);
  });

  test('a disabled route unmounts at once', async ({ page, request }) => {
    const view = await makeView(request, owned, definition([heading('Soon gone')]));
    const route = await makeRoute(request, owned, routeRow(`/${segment()}`, viewTarget(view.name)));
    await signIn(page, true);
    await page.goto(shellPath(route.path));
    await expect(page.getByRole('heading', { name: 'Soon gone' })).toBeVisible();
    await markDocument(page);
    expect((await update(request, 'ui-routes', route.id, { enabled: false })).status).toBe(200);
    await expect(page.getByTestId(notFound)).toBeVisible({ timeout: 5000 });
    await expect(page.getByRole('heading', { name: 'Soon gone' })).toHaveCount(0);
    await expectNoReload(page);
  });

  test('a missed event is caught before not found', async ({ context, page, request }) => {
    const view = await makeView(request, owned, definition([heading('Caught up')]));
    const first = await makeView(request, owned, definition([heading('Booted')]));
    const ready = await makeRoute(request, owned, routeRow(`/${segment()}`, viewTarget(first.name)));
    await signIn(page, true);
    await page.goto(shellPath(ready.path));
    // The shell has booted before the connection drops.
    await expect(page.getByRole('heading', { name: 'Booted' })).toBeVisible();
    await context.setOffline(true);
    const route = await makeRoute(request, owned, routeRow(`/${segment()}`, viewTarget(view.name)));
    await context.setOffline(false);
    await page.evaluate(path => { history.pushState(null, '', path); dispatchEvent(new PopStateEvent('popstate')); }, shellPath(route.path));
    await expect(page.getByRole('heading', { name: 'Caught up' })).toBeVisible();
  });

  test('an admin adds a route on the page by keyboard', async ({ page, request }) => {
    const view = await makeView(request, owned);
    const path = `/${segment()}`;
    const name = key();
    await signIn(page);
    await page.goto(shellPath('/routes'));
    await expect(page.getByRole('tab', { name: 'Routes' })).toBeVisible();
    await expect(page.getByRole('tab', { name: 'Menus' })).toBeVisible();
    const axe = await new AxeBuilder({ page }).analyze();
    expect(axe.violations.filter(item => ['serious', 'critical'].includes(item.impact ?? ''))).toEqual([]);
    await page.getByRole('link', { name: 'New', exact: true }).focus();
    await page.keyboard.press('Enter');
    // The generated config form (p2/19), its start values from the view's data.
    await expect(page).toHaveURL(/\/routes\/new$/);
    const form = page.getByTestId('config-form');
    await expect(form.getByRole('button', { name: 'Save' })).toBeVisible();
    const nameInput = form.getByRole('textbox', { name: /^name\b/i });
    await expect(nameInput).toHaveValue('tenant.');
    await nameInput.fill(name);
    await form.getByRole('textbox', { name: /^path\b/i }).fill(path);
    await form.getByRole('textbox', { name: /^title\b/i }).fill('Keyboard route');
    // The target is one custom block: the kind, then a picker.
    await form.getByLabel('Target kind').selectOption('view');
    await form.getByLabel('View', { exact: true }).selectOption(view.name);
    await form.getByRole('button', { name: 'Save' }).focus();
    const posted = page.waitForResponse(reply => reply.request().method() === 'POST' && new URL(reply.url()).pathname.endsWith('/api/ui-routes'));
    await page.keyboard.press('Enter');
    const reply = await posted;
    // The refusal's error objects name the field and code the form sent wrong.
    expect(reply.status(), await reply.text()).toBe(201);
    const id = String(resource(await reply.json()).id);
    owned.add('ui-routes', id);
    await expect(page).toHaveURL(new RegExp(`/routes/${id}/edit$`));
    await expect(page.getByTestId('config-item-provenance')).toContainText('This workspace');
    const saved = await api(request, 'GET', `/api/ui-routes/${id}`);
    expect(attributes(saved.body).target).toEqual(viewTarget(view.name));
    expect(attributes(saved.body)).toMatchObject({ name, path, area: 'app', chrome: 'app' });
  });

  test('a refused target shows at its block', async ({ page }) => {
    await signIn(page);
    await page.goto(shellPath('/routes/new'));
    const form = page.getByTestId('config-form');
    await form.getByRole('textbox', { name: /^name\b/i }).fill(key());
    await form.getByRole('textbox', { name: /^path\b/i }).fill(`/${segment()}`);
    await form.getByLabel('Target kind').selectOption('external');
    await form.getByTestId('route-target-url').fill('javascript:alert(1)');
    const posted = page.waitForResponse(reply => reply.request().method() === 'POST' && new URL(reply.url()).pathname.endsWith('/api/ui-routes'));
    await form.getByRole('button', { name: 'Save' }).click();
    expect((await posted).status()).toBe(400);
    await expect(form.getByTestId('route-target').getByRole('alert')).toBeVisible();
    await expect(page).toHaveURL(/\/routes\/new$/);
  });

  test('the list shows each row\'s provenance and the modified mark', async ({ page, request }) => {
    const view = await makeView(request, owned);
    const own = await makeRoute(request, owned, routeRow(`/${segment()}`, viewTarget(view.name), { title: `Own ${segment()}` }));
    const seededRow = await row(request, 'ui-routes', 'core.routes');
    const title = String((seededRow.attributes as { title: string }).title);
    expect((await patch(request, 'ui-routes', seededRow, { title: `${title} (changed)` })).status).toBe(200);
    try {
      await signIn(page);
      // The list sorts by `-updatedAt`: both changed rows are on its first page.
      await page.goto(shellPath('/routes'));
      const changed = page.getByRole('row').filter({ hasText: `${title} (changed)` });
      await expect(changed.getByTestId('config-provenance')).toHaveText(/Core/);
      await expect(changed.getByTestId('config-modified')).toBeVisible();
      const mine = page.getByRole('row').filter({ hasText: own.path });
      await expect(mine.getByTestId('config-provenance')).toHaveText('This workspace');
      await expect(mine.getByTestId('config-modified')).toHaveCount(0);
    } finally {
      expect((await reset(request, { configType: 'ui-routes', key: 'core.routes' })).status).toBe(201);
    }
    const restored = await row(request, 'ui-routes', 'core.routes');
    expect((restored.attributes as { title: string }).title).toBe(title);
  });

  test('an admin reverts a route from its history', async ({ page, request }) => {
    const view = await makeView(request, owned);
    const route = await makeRoute(request, owned, routeRow(`/${segment()}`, viewTarget(view.name), { title: 'First title' }));
    expect((await update(request, 'ui-routes', route.id, { title: 'Second title' })).status).toBe(200);
    await signIn(page);
    await page.goto(shellPath(`/routes/${route.id}/edit`));
    const history = page.getByTestId('config-history');
    await expect(history.getByTestId('config-version')).toHaveCount(2);
    const first = history.locator('[data-testid="config-version"][data-version="1"]');
    await first.getByRole('button', { name: 'Compare with current' }).click();
    await expect(first.getByTestId('config-diff')).toContainText('title');
    await first.getByRole('button', { name: 'Revert' }).click();
    const reverted = page.waitForResponse(reply => reply.request().method() === 'POST' && new URL(reply.url()).pathname.endsWith('/_revert'));
    await page.getByRole('alertdialog').getByRole('button', { name: 'Revert' }).click();
    expect((await reverted).status()).toBeLessThan(300);
    await expect(history.getByTestId('config-version')).toHaveCount(3);
    const stored = await api(request, 'GET', `/api/ui-routes/${route.id}`);
    expect(attributes(stored.body).title).toBe('First title');
  });
});
