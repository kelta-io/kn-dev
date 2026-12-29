/** Draft P2/41 jobs: no hard-coded admin. Real stack, real sign-in, trusted SQL only on the disposable stack. */
import { forSlice } from '../support/slices';
import { api, attributes, createView, definition, dropView, expect, heading, name, object, path, render, required, signIn, test, type Json } from '../support/runtime';
import { breakViewBySql, catalog, manifest, patch, reset, resetAdminUi, retitleBySql, row, rows, adminPath, sql } from '../support/admin';

const member = () => required('MEMBER_TOKEN');
const block = (type: string, id = 'block'): Json => ({ kind: 'component', id, type, componentVersion: '1.0.0', props: {}, slots: {}, events: {} });
const routesOf = (doc: Json) => doc.routes as Json[];
const codes = (body: Json) => (body.errors as Json[]).map((error) => error.code);
/** A view validator refusal answers VIEW_INVALID; its stable diagnostic code is in `meta` (spec p2/29). */
const diagnostics = (body: Json) => (body.errors as Json[]).map((error) => (error.meta as Json | undefined)?.diagnostic);

test.describe('P2.41 admin as views', forSlice('p2/41'), () => {
  // One worker, in order: the cases mutate and reset the shared setup rows. The gate runs this
  // file in a pass of its own (acceptance/gate/p2.yaml, kn-ui-runtime-admin).
  test.describe.configure({ mode: 'default' });
  test.afterEach(async ({ request }) => { await resetAdminUi(request); });

  test.describe('rows', () => {
    test('every seeded setup route targets a published setup view', async ({ request }) => {
      const setup = (await rows(request, 'ui-routes')).filter((route) => (route.attributes as Json).area === 'setup');
      expect(setup.length).toBeGreaterThan(17);
      for (const route of setup) {
        const target = (route.attributes as Json).target as Json;
        if (target.kind === 'redirect') continue;
        expect(target.kind, String((route.attributes as Json).name)).toBe('view');
        const reply = await render(request, String(target.ref));
        expect(reply.status).toBe(200);
        expect(attributes(reply.body).area).toBe('setup');
      }
    });

    test('a generated editor route reads its literal param', async ({ request }) => {
      const target = (await row(request, 'ui-routes', 'core.config.new')).attributes as Json;
      expect(target.target).toMatchObject({ kind: 'view', ref: 'core.config-editor', params: { mode: 'new' } });
      const view = (await row(request, 'ui-views', 'core.config-editor')).attributes as Json;
      expect(JSON.stringify(view.definition)).toContain('{"$route":"mode"}');
    });

    test('another tenant does not see an edited admin view', async ({ request }) => {
      const title = name();
      await retitleBySql('core.setup', title);
      expect(JSON.stringify((await render(request, 'core.setup')).body)).toContain(title);
      const other = await api(request, 'GET', '/api/ui-views/core.setup/render', undefined,
        { token: required('TENANT_B_TOKEN'), base: required('TENANT_B_API_BASE_URL') });
      expect(other.status).toBe(200);
      expect(JSON.stringify(other.body)).not.toContain(title);
    });
  });

  test.describe('authority', () => {
    test('a member gets not found for a setup view', async ({ request }) => {
      const reply = await render(request, 'core.setup', member());
      expect(reply.status).toBe(404);
      expect(codes(reply.body)).toEqual(['VIEW_NOT_FOUND']);
    });

    test('an edited route opens a screen but the api still refuses', async ({ request }) => {
      const token = required('LIMITED_AUTHOR_TOKEN');
      const route = await row(request, 'ui-routes', 'core.users');
      expect((await patch(request, 'ui-routes', route, { permissions: ['CUSTOMIZE_APPLICATION'] })).status).toBe(200);
      expect(routesOf(await manifest(request, token)).map((item) => item.name)).toContain('core.users');
      const write = await api(request, 'POST', '/api/users', { data: { type: 'users', attributes: { email: `${name()}@example.com` } } }, { token });
      expect(write.status).toBe(403);
    });

    test('a setup route cannot open to a member permission', async ({ request }) => {
      for (const permission of ['API_ACCESS', 'MANAGE_LISTVIEWS']) {
        const reply = await patch(request, 'ui-routes', await row(request, 'ui-routes', 'core.users'), { permissions: [permission] });
        expect(reply.status).toBe(400);
        expect(codes(reply.body)).toContain('routeSetupPermission');
      }
    });

    test('a setup route opened to a member by sql stays closed', async ({ request }) => {
      await sql(`UPDATE ui_route SET permissions = '["API_ACCESS"]', updated_at = now()
        WHERE name = 'core.users' AND tenant_id = (SELECT id FROM tenant WHERE slug = :'slug')`);
      expect(routesOf(await manifest(request, member())).map((item) => item.name)).not.toContain('core.users');
      expect((await render(request, 'core.users', member())).status).toBe(404);
    });

    test('a tenant cannot take a seeded view name', async ({ request }) => {
      const reply = await api(request, 'POST', '/api/ui-views', { data: { type: 'ui-views', attributes: {
        name: `core.${name().replaceAll('_', '-')}`, displayName: 'Taken', active: true, published: true, definition: definition(),
      } } });
      expect(reply.status).toBe(400);
      expect(codes(reply.body)).toContain('viewNameReserved');
    });

    test('an app view cannot hold a setup block', async ({ request }) => {
      const reply = await api(request, 'POST', '/api/ui-views', { data: { type: 'ui-views', attributes: {
        name: `acc.${name().replaceAll('_', '-')}`, displayName: 'Setup block', area: 'app', active: true, published: true, definition: definition([block('kn.setup-stats')]),
      } } });
      expect(reply.status).toBe(422);
      expect(diagnostics(reply.body)).toContain('VIEW_SETUP_CODE');
    });

    test('an app route cannot target a setup view', async ({ request }) => {
      const reply = await api(request, 'POST', '/api/ui-routes', { data: { type: 'ui-routes', attributes: {
        name: `acc.${name().replaceAll('_', '-')}`, path: `/${name().replaceAll('_', '-')}`, area: 'app', chrome: 'app',
        target: { kind: 'view', ref: 'core.setup' }, permissions: [],
      } } });
      expect(reply.status).toBe(400);
      expect(codes(reply.body)).toContain('routeSetupCode');
    });

    test('an author cannot place what they may not do', async ({ request }) => {
      const token = required('LIMITED_AUTHOR_TOKEN');
      const view = await row(request, 'ui-views', 'core.users.detail');
      const def = structuredClone((view.attributes as Json).definition) as Json;
      (def.nodes as Json[]).push(block('kn.grant-matrix', 'added'));
      const reply = await patch(request, 'ui-views', view, { definition: def }, token);
      expect(reply.status).toBe(403);
      expect(codes(reply.body)).toEqual(['VIEW_AUTHOR_NOT_PERMITTED']);
    });

    test('an author cannot route to what they may not do', async ({ request }) => {
      const reply = await patch(request, 'ui-routes', await row(request, 'ui-routes', 'core.components'),
        { target: { kind: 'component', ref: 'kn.grant-matrix' } }, required('LIMITED_AUTHOR_TOKEN'));
      expect(reply.status).toBe(403);
      expect(codes(reply.body)).toEqual(['VIEW_AUTHOR_NOT_PERMITTED']);
    });

    test('the csp is unchanged on a setup view', async ({ page }) => {
      const reply = await page.goto(adminPath());
      expect(reply?.headers()['content-security-policy']).toContain("connect-src 'self'");
      expect(reply?.headers()['content-security-policy']).not.toMatch(/'unsafe-eval'/);
    });
  });

  test.describe('the setup bundle stays out of a member browser', () => {
    function watchSetup(page: Parameters<typeof signIn>[0]): string[] {
      const seen: string[] = [];
      page.on('request', (item) => { if (new URL(item.url()).pathname.includes('/ui/setup/')) seen.push(item.url()); });
      return seen;
    }

    test("a member's walk fetches nothing under the setup path", async ({ page }) => {
      const seen = watchSetup(page);
      await signIn(page, true);
      await page.goto(adminPath());
      await expect(page.getByTestId('not-found-page')).toBeVisible();
      await page.goto(path('core.setup'));
      await expect(page.getByTestId('view-not-found')).toBeVisible();
      expect(seen).toEqual([]);
    });

    test('a setup block put in an app view by sql loads nothing', async ({ page, request }) => {
      const view = await createView(request, definition([heading()]));
      try {
        await sql(`UPDATE ui_view SET definition = jsonb_set(definition, '{nodes,0,type}', '"kn.setup-stats"'), updated_at = now()
          WHERE name = :'view' AND tenant_id = (SELECT id FROM tenant WHERE slug = :'slug')`, { view: view.name });
        const seen = watchSetup(page);
        await signIn(page, true);
        await page.goto(path(view.name));
        await expect(page.locator('[data-testid$="-unsupported"]').first()).toBeVisible();
        expect(seen).toEqual([]);
      } finally { await dropView(request, view.id); }
    });
  });

  test.describe('a database update reconfigures the admin', () => {
    test('a setup view changed by sql shows at the next read', async ({ request }) => {
      const title = name();
      await retitleBySql('core.setup', title);
      for (let read = 0; read < 4; read += 1) expect(JSON.stringify((await render(request, 'core.setup')).body)).toContain(title);
    });

    test('a menu and a message changed by sql show at the next read', async ({ request }) => {
      const label = name(), text = name();
      await sql(`UPDATE ui_menu SET items = jsonb_set(items, '{0,label}', to_jsonb(:'label'::text)), updated_at = now()
        WHERE region = 'setup' AND tenant_id = (SELECT id FROM tenant WHERE slug = :'slug')`, { label });
      // A message no one edited has no row in the tenant (kn-dev spec ops/tenant-provisioning A2).
      await sql(`INSERT INTO ui_message (id, tenant_id, key, locale, area, text, updated_at)
        SELECT id, tenant_id, key, locale, area, to_jsonb(:'text'::text), now() FROM ui_message_live
        WHERE key = 'shell.setup.title' AND locale = 'en' AND message_set IS NULL
          AND tenant_id = (SELECT id FROM tenant WHERE slug = :'slug')
        ON CONFLICT (tenant_id, id) DO UPDATE SET text = excluded.text, updated_at = excluded.updated_at`, { text });
      expect(JSON.stringify(await manifest(request))).toContain(label);
      expect((await catalog(request))['shell.setup.title']).toBe(text);
    });

    test('an open admin shell catches a sql change without an event', async ({ page }) => {
      await signIn(page);
      await page.goto(adminPath());
      await expect(page.getByTestId('setup-frame')).toBeVisible();
      const title = name();
      await retitleBySql('core.setup', title);
      await expect(page.getByRole('heading', { name: title })).toBeVisible({ timeout: 90_000 });
    });

    test('a malformed route row does not stop the manifest', async ({ request }) => {
      await sql(`UPDATE ui_route SET target = '{"kind":"nonsense"}', updated_at = now()
        WHERE name = 'core.components' AND tenant_id = (SELECT id FROM tenant WHERE slug = :'slug')`);
      const names = routesOf(await manifest(request)).map((item) => item.name);
      expect(names).not.toContain('core.components');
      expect(names).toContain('core.setup');
    });

    test('a wrong-typed permission list never opens a row', async ({ request }) => {
      await sql(`UPDATE ui_route SET permissions = '"VIEW_SETUP"', updated_at = now()
        WHERE name = 'core.components' AND tenant_id = (SELECT id FROM tenant WHERE slug = :'slug')`);
      expect(routesOf(await manifest(request, member())).map((item) => item.name)).not.toContain('core.components');
      expect(routesOf(await manifest(request)).map((item) => item.name)).not.toContain('core.components');
    });
  });

  test.describe('copy', () => {
    test('copy comes from rows, by locale', async ({ request }) => {
      const packaged = await row(request, 'ui-messages', 'shell.setup.title', 'key');
      const text = name();
      expect((await patch(request, 'ui-messages', packaged, { text })).status).toBe(200);
      expect((await catalog(request))['shell.setup.title']).toBe(text);
    });

    test("a member's catalog holds no admin copy", async ({ request }) => {
      const admin = (await rows(request, 'ui-messages')).map((item) => item.attributes as Json).filter((item) => item.area === 'setup');
      expect(admin.length).toBeGreaterThan(0);
      const held = await catalog(request, member());
      expect(admin.filter((item) => String(item.key) in held)).toEqual([]);
    });

    test('a packaged message keeps its placeholders', async ({ request }) => {
      const packaged = (await rows(request, 'ui-messages')).find((item) => /\{[a-zA-Z]+\}/.test(JSON.stringify((item.attributes as Json).text)));
      expect(packaged).toBeTruthy();
      const reply = await patch(request, 'ui-messages', packaged as Json, { text: 'No placeholders' });
      expect(reply.status).toBe(400);
      expect(codes(reply.body)).toContain('messagePlaceholders');
    });

    test('message text is never html', async ({ page, request }) => {
      const packaged = await row(request, 'ui-messages', 'shell.setup.title', 'key');
      const marker = '<img src=x onerror="window.__kn41=1">';
      expect((await patch(request, 'ui-messages', packaged, { text: marker })).status).toBe(200);
      await signIn(page);
      await page.goto(adminPath());
      await expect(page.getByText(marker)).toBeVisible();
      expect(await page.evaluate(() => (window as unknown as Json).__kn41)).toBeUndefined();
    });
  });

  test.describe('builder and chrome', () => {
    test('the builder changes a setup view and the screen follows', async ({ page }) => {
      await signIn(page);
      await page.goto(adminPath('/views/core.setup/edit'));
      // A setup view opens on the live design surface (kn-shell #782): its nodes are in the outline.
      // The outline opens when the author asks (spec p2/35 R26: the stage is never blank): open it only if closed.
      const outline = page.getByRole('button', { name: 'Outline', exact: true });
      await expect(async () => {
        if ((await outline.getAttribute('aria-expanded')) !== 'true') await outline.click();
        await expect(outline).toHaveAttribute('aria-expanded', 'true', { timeout: 1_000 });
      }).toPass();
      await expect(page.getByTestId('builder-outline')).toBeVisible();
      const title = name();
      await page.getByTestId('builder-node-heading').click();
      await page.getByTestId('builder-inspector').getByRole('textbox', { name: /^Title/ }).first().fill(title);
      const saved = page.waitForResponse((reply) => reply.request().method() === 'PATCH' && reply.url().includes('/api/ui-views/'));
      await page.getByTestId('builder-save').click();
      expect((await saved).status()).toBe(200);
      await page.goto(adminPath());
      await expect(page.getByRole('heading', { name: title })).toBeVisible();
    });

    test('the chrome must keep its outlet', async ({ request }) => {
      const reply = await patch(request, 'ui-views', await row(request, 'ui-views', 'core.chrome.setup'), { definition: definition([heading()]) });
      expect(reply.status).toBe(400);
      expect(codes(reply.body)).toContain('VIEW_CHROME_OUTLET');
    });

    test('a hidden outlet is refused', async ({ request }) => {
      const chrome = await row(request, 'ui-views', 'core.chrome.setup');
      const def = structuredClone((chrome.attributes as Json).definition) as Json;
      const hide = (nodes: Json[]): void => nodes.forEach((node) => {
        if (node.type === 'kn.outlet') node.visible = false;
        Object.values((node.slots ?? {}) as Record<string, Json[]>).forEach(hide);
      });
      hide(def.nodes as Json[]);
      const reply = await patch(request, 'ui-views', chrome, { definition: def });
      expect(reply.status).toBe(400);
      expect(codes(reply.body)).toContain('VIEW_CHROME_OUTLET');
    });

    test('a broken chrome view still shows the screen', async ({ page }) => {
      const repair = await breakViewBySql('core.chrome.setup');
      try {
        await signIn(page);
        await page.goto(adminPath());
        await expect(page.getByRole('main')).toBeVisible();
        await expect(page.getByTestId('open-safe-mode')).toBeVisible();
      } finally {
        await repair();
      }
    });
  });

  test.describe('recovery', () => {
    test('a broken route and view revert', async ({ request }) => {
      const route = await row(request, 'ui-routes', 'core.components');
      const before = (route.attributes as Json).title;
      expect((await patch(request, 'ui-routes', route, { title: name() })).status).toBe(200);
      const revert = await api(request, 'POST', `/api/ui-routes/${String(route.id)}/_revert`, { data: { type: 'metadata-reverts', attributes: { version: 1 } } });
      expect(revert.status).toBe(201);
      expect(((await row(request, 'ui-routes', 'core.components')).attributes as Json).title).toBe(before);
    });

    test('reset restores a modified and a deleted package row', async ({ request }) => {
      const title = name();
      await retitleBySql('core.setup', title);
      await sql(`DELETE FROM ui_view WHERE name = 'core.components' AND tenant_id = (SELECT id FROM tenant WHERE slug = :'slug')`);
      expect((await reset(request, { scope: 'admin-ui' })).status).toBe(201);
      expect(JSON.stringify((await render(request, 'core.setup')).body)).not.toContain(title);
      expect((await render(request, 'core.components')).status).toBe(200);
    });

    test('reset refuses a tenant row', async ({ request }) => {
      const view = await createView(request);
      try {
        const reply = await reset(request, { configType: 'ui-views', key: view.name });
        expect(reply.status).toBe(409);
        expect(codes(reply.body)).toEqual(['RESET_NOT_AVAILABLE']);
      } finally { await dropView(request, view.id); }
    });

    test('reset can disable a colliding tenant route', async ({ request }) => {
      const seeded = (await row(request, 'ui-routes', 'core.components')).attributes as Json;
      await sql(`DELETE FROM ui_route WHERE name = 'core.components' AND tenant_id = (SELECT id FROM tenant WHERE slug = :'slug')`);
      const tenantRoute = `tenant.${name().replaceAll('_', '-')}`;
      const view = await createView(request);
      let routeId: string | undefined;
      try {
        const created = await api(request, 'POST', '/api/ui-routes', { data: { type: 'ui-routes', attributes: {
          name: tenantRoute, path: seeded.path, area: 'app', chrome: 'app', target: { kind: 'view', ref: view.name }, permissions: [],
        } } });
        expect(created.status).toBe(201);
        routeId = String((created.body.data as Json).id);
        const refused = await reset(request, { scope: 'admin-ui' });
        expect(refused.status).toBe(422);
        expect(codes(refused.body)).toEqual(['routePathCollision']);
        expect((await reset(request, { scope: 'admin-ui', disableColliding: true })).status).toBe(201);
        expect(((await row(request, 'ui-routes', tenantRoute)).attributes as Json).enabled).toBe(false);
        expect(((await row(request, 'ui-routes', 'core.components')).attributes as Json).path).toBe(seeded.path);
      } finally {
        if (routeId !== undefined) await api(request, 'DELETE', `/api/ui-routes/${routeId}`);
        await dropView(request, view.id);
      }
    });

    test("reset needs the collection's write permission", async ({ request }) => {
      expect((await reset(request, { scope: 'admin-ui' }, member())).status).toBe(403);
    });

    test('safe mode recovers a broken admin view', async ({ page, request }) => {
      const repair = await breakViewBySql('core.setup');
      try {
        await signIn(page);
        await page.goto(`${adminPath()}?safe-mode=1`);
        await expect(page.getByTestId('safe-mode-banner')).toBeVisible();
        await expect(page.getByTestId('setup-frame')).toBeVisible();
        await page.goto(adminPath('/recovery'));
        await page.getByTestId('admin-changes-reset-all').click();
        await page.getByTestId('confirm-dialog-confirm').click();
        // The list re-reads every config type of the admin set (`page[size]=1000` each, in parallel):
        // on one loaded replica each read took over 5 s (gate 42474510326, split).
        await expect(page.getByTestId('admin-changes-empty')).toBeVisible({ timeout: 30_000 });
        expect((await render(request, 'core.setup')).status).toBe(200);
        const audit = await api(request, 'GET', '/api/audit-events?filter[eventType][eq]=ui.safe-mode.entered');
        expect(audit.status).toBe(200);
        expect((audit.body.data as Json[]).length).toBeGreaterThan(0);
      } finally {
        await repair();
      }
    });

    test('safe mode is not found for a member', async ({ request }) => {
      for (const route of ['/api/ui/safe/manifest', '/api/ui/safe/views/core.setup', '/api/ui/safe/messages']) {
        expect((await api(request, 'GET', route, undefined, { token: member() })).status).toBe(404);
      }
      const entry = await api(request, 'POST', '/api/ui/safe/entries', { data: { type: 'ui-safe-entries', attributes: {} } }, { token: member() });
      expect(entry.status).toBe(404);
    });

    test('safe mode survives a tenant with no setup rows', async ({ request }) => {
      // The deleted rows are kept aside: when the admin-ui reset fails (gate 42942791189: a 500
      // after 30 s), they go back by SQL, so later suites on this tenant still find their setup
      // pages. The case still fails on the reset; only the damage is undone.
      const saved = `acc_setup_routes_${Date.now().toString(36)}`;
      const tenant = `tenant_id = (SELECT id FROM tenant WHERE slug = :'slug')`;
      await sql(`CREATE TABLE ${saved} AS SELECT * FROM ui_route WHERE area = 'setup' AND ${tenant}`);
      try {
        await sql(`DELETE FROM ui_route WHERE area = 'setup' AND ${tenant}`);
        const safe = await api(request, 'GET', '/api/ui/safe/manifest');
        expect(safe.status).toBe(200);
        expect(object(attributes(safe.body))).toBe(true);
        const routes = ((safe.body.included ?? []) as Json[]).filter((item) => item.type === 'ui-routes').map((item) => item.attributes as Json);
        expect(routes.map((item) => item.name)).toContain('core.setup');
        await resetAdminUi(request);
      } finally {
        await sql(`INSERT INTO ui_route SELECT s.* FROM ${saved} s
          WHERE NOT EXISTS (SELECT 1 FROM ui_route r WHERE r.tenant_id = s.tenant_id AND r.name = s.name)`);
        await sql(`DROP TABLE ${saved}`);
      }
    });
  });
});
