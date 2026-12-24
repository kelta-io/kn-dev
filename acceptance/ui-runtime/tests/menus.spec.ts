/** Draft P2/22 cases (specs/p2/22-menus.md): menus, favorites, the palette. None has run. */
import type { Page } from '@playwright/test';
import { forSlice } from '../support/slices';
import { api, definition, expect, path, required, signIn, test, type Json } from '../support/runtime';
import { Owned, makeView } from '../support/routing';
import {
  attrs, createCollection, createRecord, createRow, jsonapi, dropCollection, dropRow, errorsOf, expectRefused, idOf, included,
  manifest, manifestMenu, memberToken, pointers, removeOwnSetting, requestedPaths, rows, routePath, tenantB, tenantPath, unique,
  writeOwnSetting, writeTenantSetting,
} from '../support/config';

const home: Json = { key: 'home', route: 'core.app.home' };
const setup: Json = { key: 'users', route: 'core.users' };
const menuBody = (items: Json[], extra: Json = {}) => ({ name: unique('menu'), displayName: 'Acceptance menu', items, ...extra });

/** Opens the app bar's Views popover (`nav-views`, spec p2/22 → Navigation): the app links mount only while it is open. */
async function openViews(page: Page): Promise<void> {
  const panel = page.getByTestId('nav-views-panel');
  if (!(await panel.isVisible())) await page.getByTestId('nav-views').click();
  await panel.waitFor({ timeout: 2000 });
}

test.describe('P2.22 menus', forSlice('p2/22'), () => {
  const owned = new Map<string, string[]>();
  test.afterEach(async ({ request }, info) => {
    for (const route of owned.get(info.testId) ?? []) await dropRow(request, route);
    owned.delete(info.testId);
  });
  async function menu(request: Parameters<typeof api>[0], testId: string, attributes: Json) {
    const id = await createRow(request, '/api/ui-menus', 'ui-menus', attributes);
    owned.set(testId, [...(owned.get(testId) ?? []), `/api/ui-menus/${id}`]);
    return id;
  }

  test('an item names a route, not a path', async ({ request }, info) => {
    const body = menuBody([{ key: 'a', route: 'core.app.home' }]);
    await menu(request, info.testId, body);
    const refused = await api(request, 'POST', '/api/ui-menus', jsonapi('ui-menus', menuBody([{ key: 'a', route: '/app/home' }])));
    expectRefused(refused, 400);
    expect(pointers(refused)).toContain('/data/attributes/items/0/route');
  });

  test('a bad tree is refused whole, with a pointer per item', async ({ request }) => {
    const reply = await api(request, 'POST', '/api/ui-menus', jsonapi('ui-menus', menuBody([
      { key: 'gone', route: 'core.no-such-route' },
      { key: 'params', route: 'core.app.records' },
      { key: 'deep', label: 'Deep', children: [{ key: 'inner', label: 'Inner', children: [home] }] },
      { key: 'both', label: 'Both', route: 'core.app.home', children: [{ key: 'child', route: 'core.app.home' }] },
      { key: 'gone', route: 'core.app.home' },
    ])));
    expectRefused(reply, 400);
    for (const pointer of ['items/0/route', 'items/1/params', 'items/2/children/0', 'items/3', 'items/4/key']) {
      expect(pointers(reply)).toContain(`/data/attributes/${pointer}`);
    }
  });

  test('a patch replaces the tree and writing it back changes nothing', async ({ request }, info) => {
    const id = await menu(request, info.testId, menuBody([home, { key: 'drop', route: 'core.app.home' }]));
    const items = [{ key: 'group', label: 'Group', children: [home] }];
    const patched = await api(request, 'PATCH', `/api/ui-menus/${id}`, jsonapi('ui-menus', { items }, undefined, id));
    expect(patched.status, JSON.stringify(patched.body)).toBe(200);
    const read = await api(request, 'GET', `/api/ui-menus/${id}`);
    expect(attrs(read.body.data as Json).items).toEqual(items);
    const again = await api(request, 'PATCH', `/api/ui-menus/${id}`, jsonapi('ui-menus', { items: attrs(read.body.data as Json).items }, undefined, id));
    expect(again.status).toBe(200);
    expect(attrs(again.body.data as Json).items).toEqual(items);
    const bad = await api(request, 'PATCH', `/api/ui-menus/${id}`, jsonapi('ui-menus', { items: [home, { key: 'x', route: 'core.no-such-route' }] }, undefined, id));
    expectRefused(bad, 400);
    expect(attrs((await api(request, 'GET', `/api/ui-menus/${id}`)).body.data as Json).items, 'a refused write changes nothing').toEqual(items);
  });

  test('the manifest lists enabled menus in order, filtered for the caller', async ({ request }, info) => {
    const late = menuBody([home], { sortOrder: 20 });
    const early = menuBody([home, setup], { sortOrder: 10 });
    const off = menuBody([home], { enabled: false });
    for (const body of [late, early, off]) await menu(request, info.testId, body);
    const reply = await manifest(request, memberToken());
    const names = included(reply, 'ui-menus').map(row => attrs(row).name);
    expect(names.indexOf(early.name)).toBeLessThan(names.indexOf(late.name));
    expect(names).not.toContain(off.name);
    expect(manifestMenu(reply, early.name)?.items, 'a member never sees a setup route').toEqual([expect.objectContaining({ key: 'home', route: 'core.app.home', label: expect.any(String) })]);
    expect(manifestMenu(await manifest(request), early.name)?.items).toHaveLength(2);
  });

  test('a group with nothing visible is left out', async ({ request }, info) => {
    const mixed = menuBody([home, { key: 'admin', label: 'Admin', children: [setup] }]);
    const empty = menuBody([setup]);
    for (const body of [mixed, empty]) await menu(request, info.testId, body);
    const reply = await manifest(request, memberToken());
    expect(JSON.stringify(manifestMenu(reply, mixed.name)?.items)).not.toContain('"admin"');
    expect(manifestMenu(reply, empty.name), 'a menu with nothing visible is left out').toBeUndefined();
  });

  test('a member cannot read or write shared menus', async ({ request }, info) => {
    const id = await menu(request, info.testId, menuBody([home]));
    const token = memberToken();
    expectRefused(await api(request, 'GET', `/api/ui-menus/${id}`, undefined, { token }), 403, 'FORBIDDEN');
    expectRefused(await api(request, 'GET', '/api/ui-menus', undefined, { token }), 403, 'FORBIDDEN');
    expectRefused(await api(request, 'POST', '/api/ui-menus', jsonapi('ui-menus', menuBody([home])), { token }), 403, 'FORBIDDEN');
  });

  test('another tenant\'s menu is not found', async ({ request }, info) => {
    const id = await menu(request, info.testId, menuBody([home]));
    expectRefused(await api(request, 'GET', `/api/ui-menus/${id}`, undefined, tenantB()), 404, 'NOT_FOUND');
  });

  test('the tenant default and the user\'s choice are one setting', async ({ request }, info) => {
    const body = menuBody([home]);
    await menu(request, info.testId, body);
    const restore = await writeTenantSetting(request, 'ui.nav.menu', body.name);
    const token = memberToken();
    try {
      const inherited = await api(request, 'GET', '/api/me/settings/ui.nav.menu', undefined, { token });
      expect(attrs(inherited.body.data as Json)).toMatchObject({ value: body.name, source: { scope: 'tenant' } });
      expect((await writeOwnSetting(request, 'ui.nav.menu', 'another-menu', token)).status).toBe(201);
      const own = await api(request, 'GET', '/api/me/settings/ui.nav.menu', undefined, { token });
      expect(attrs(own.body.data as Json)).toMatchObject({ value: 'another-menu', source: { scope: 'user' } });
    } finally {
      await removeOwnSetting(request, 'ui.nav.menu', token);
      await restore();
    }
  });
});

test.describe('P2.22 regions', forSlice('p2/22'), () => {
  test.describe.configure({ mode: 'serial' });
  async function regionRow(request: Parameters<typeof api>[0], region: string) {
    const row = rows((await api(request, 'GET', `/api/ui-menus?filter[region][eq]=${region}`)).body)[0];
    expect(row, `the ${region} row is seeded`).toBeDefined();
    return { id: String(row?.id), items: attrs(row as Json).items as Json[] };
  }
  const write = (request: Parameters<typeof api>[0], id: string, items: Json[]) =>
    api(request, 'PATCH', `/api/ui-menus/${id}`, jsonapi('ui-menus', { items }, undefined, id));
  const extra: Json = { key: 'acc-extra', label: 'Acceptance extra', route: 'core.app.home' };

  test('each region serves its own row', async ({ request }) => {
    const regions = included(await manifest(request), 'ui-menus').map(row => attrs(row).region);
    for (const region of ['app', 'setup', 'user']) expect(regions).toContain(region);
    const member = included(await manifest(request, memberToken()), 'ui-menus').map(row => attrs(row).region);
    expect(member, 'a member has no setup route, so no setup menu').not.toContain('setup');
  });

  test('a second setup or user row is refused', async ({ request }) => {
    for (const region of ['setup', 'user']) {
      const items = region === 'user' ? [{ key: 'out', action: 'shell.sign-out' }] : [{ key: 'setup', route: 'core.setup' }];
      expectRefused(await api(request, 'POST', '/api/ui-menus', jsonapi('ui-menus', menuBody(items, { region }))), 409, 'UNIQUE_VIOLATION');
    }
  });

  test('the region rows cannot lock anyone out', async ({ request }) => {
    const user = await regionRow(request, 'user');
    const setupRow = await regionRow(request, 'setup');
    expectRefused(await write(request, user.id, user.items.filter(item => item.action !== 'shell.sign-out')), 400);
    expectRefused(await write(request, setupRow.id, [home]), 400);
    expectRefused(await api(request, 'DELETE', `/api/ui-menus/${user.id}`), 409, 'IN_USE');
    expectRefused(await api(request, 'DELETE', `/api/ui-menus/${setupRow.id}`), 409, 'IN_USE');
  });

  test('sources expand for the caller', async ({ request }) => {
    // The grant goes to the member's profile (createCollection's fourth argument): the third grants
    // the admin's, and the source lists only what the caller may read.
    const readable = await createCollection(request, [{ name: 'title', type: 'STRING' }], { canRead: true }, { canRead: true });
    const closed = await createCollection(request, [{ name: 'title', type: 'STRING' }]);
    const body = menuBody([{ key: 'all', source: 'collections' }, { key: 'admin', source: 'setup-categories' }]);
    const id = await createRow(request, '/api/ui-menus', 'ui-menus', body);
    try {
      const served = JSON.stringify(manifestMenu(await manifest(request, memberToken()), body.name)?.items);
      expect(served).toContain(readable.name);
      expect(served).not.toContain(closed.name);
      expect(served, 'a member gets no setup group').not.toContain('core.users');
      expect(JSON.stringify(manifestMenu(await manifest(request), body.name)?.items)).toContain('core.users');
    } finally {
      await dropRow(request, `/api/ui-menus/${id}`);
      await dropCollection(request, closed);
      await dropCollection(request, readable);
    }
  });

  test('the setup row drives the sidebar', async ({ page, request }) => {
    const row = await regionRow(request, 'setup');
    expect((await write(request, row.id, [...row.items, extra])).status).toBe(200);
    try {
      await signIn(page);
      await page.goto(tenantPath('/setup'));
      await expect(page.getByTestId('nav-item-acc-extra')).toHaveText(/Acceptance extra/);
    } finally { expect((await write(request, row.id, row.items)).status).toBe(200); }
  });

  test('the user row drives the user menu', async ({ page, request }) => {
    const row = await regionRow(request, 'user');
    const trimmed = [...row.items.filter(item => item.key !== 'password'), extra];
    expect((await write(request, row.id, trimmed)).status).toBe(200);
    try {
      await signIn(page, true);
      await page.getByTestId('user-menu-button').click();
      await expect(page.getByTestId('user-menu-acc-extra')).toBeVisible();
      await expect(page.getByTestId('user-menu-password')).toHaveCount(0);
      await expect(page.getByTestId('user-menu-sign-out')).toBeVisible();
    } finally { expect((await write(request, row.id, row.items)).status).toBe(200); }
  });
});

test.describe('P2.22 personal menus', forSlice('p2/22'), () => {
  test.describe.configure({ mode: 'serial' });
  const favorites = (items: Json[] = [home]) => jsonapi('ui-menus', { name: 'favorites', displayName: 'Favorites', items });
  async function clear(request: Parameters<typeof api>[0], token?: string) {
    const mine = await api(request, 'GET', '/api/me/ui-menus', undefined, { token });
    for (const row of rows(mine.body)) await dropRow(request, `/api/me/ui-menus/${String(row.id)}`, token);
  }
  test.afterEach(async ({ request }) => { await clear(request, memberToken()); await clear(request); });

  test('personal rows stay out of the generic route', async ({ request }) => {
    const token = memberToken();
    const made = await api(request, 'POST', '/api/me/ui-menus', favorites(), { token });
    expect(made.status, JSON.stringify(made.body)).toBe(201);
    expect(attrs(made.body.data as Json)).not.toHaveProperty('ownerId');
    const id = idOf(made);
    expectRefused(await api(request, 'GET', `/api/ui-menus/${id}`), 404, 'NOT_FOUND');
    expect(rows((await api(request, 'GET', '/api/ui-menus')).body).map(row => row.id)).not.toContain(id);
    expect(rows((await api(request, 'GET', '/api/me/ui-menus', undefined, { token })).body).map(row => row.id)).toEqual([id]);
    expect(included(await manifest(request, token), 'ui-menus').map(row => row.id), 'the manifest serves it as `favorites`').toContain(id);
    const naming = await api(request, 'POST', '/api/ui-menus', jsonapi('ui-menus', menuBody([home]), { ownerId: { data: { type: 'users', id: 'x' } } }));
    expectRefused(naming, 400);
  });

  test('another user\'s personal menu is not found', async ({ request }) => {
    const id = idOf(await api(request, 'POST', '/api/me/ui-menus', favorites(), { token: memberToken() }));
    expectRefused(await api(request, 'GET', `/api/me/ui-menus/${id}`), 404, 'NOT_FOUND');
    expectRefused(await api(request, 'PATCH', `/api/me/ui-menus/${id}`, jsonapi('ui-menus', { items: [] }, undefined, id)), 404, 'NOT_FOUND');
    expectRefused(await api(request, 'DELETE', `/api/me/ui-menus/${id}`), 404, 'NOT_FOUND');
  });

  test('a personal menu is not a config item', async ({ request }) => {
    const token = memberToken();
    const id = idOf(await api(request, 'POST', '/api/me/ui-menus', favorites(), { token }));
    const items = await api(request, 'GET', '/api/admin/config/types/ui-menus/items?page[size]=200');
    expect(items.status).toBe(200);
    expect(JSON.stringify(items.body)).not.toContain(id);
    expectRefused(await api(request, 'GET', `/api/ui-menus/${id}/_history`), 404);
  });

  test('favorites stop at the limit', async ({ request }) => {
    const token = memberToken();
    const restore = await writeTenantSetting(request, 'ui.favorites.max', 2);
    try {
      const link = (key: string) => ({ key, route: 'core.app.home' });
      const id = idOf(await api(request, 'POST', '/api/me/ui-menus', favorites([link('a'), link('b')]), { token }));
      expectRefused(await api(request, 'PATCH', `/api/me/ui-menus/${id}`, jsonapi('ui-menus', { items: [link('a'), link('b'), link('c')] }, undefined, id), { token }), 400);
      expectRefused(await api(request, 'POST', '/api/me/ui-menus', favorites(), { token }), 409, 'UNIQUE_VIOLATION');
      const group = await api(request, 'PATCH', `/api/me/ui-menus/${id}`, jsonapi('ui-menus', { items: [{ key: 'g', label: 'G', children: [home] }] }, undefined, id), { token });
      expectRefused(group, 400);
      expect(errorsOf(group).length).toBeGreaterThan(0);
    } finally { await restore(); }
  });
});

test.describe('P2.22 navigation in the shell', forSlice('p2/22'), () => {
  test.describe.configure({ mode: 'serial' });

  test('the switcher changes the nav and the choice follows the user', async ({ browser, request }) => {
    const one = menuBody([{ key: 'first-home', route: 'core.app.home' }], { sortOrder: 1 });
    const two = menuBody([{ key: 'second-home', route: 'core.app.home' }], { sortOrder: 2 });
    const ids = [await createRow(request, '/api/ui-menus', 'ui-menus', one), await createRow(request, '/api/ui-menus', 'ui-menus', two)];
    const first = await browser.newContext();
    const second = await browser.newContext();
    try {
      const page = await first.newPage();
      await signIn(page, true);
      await page.getByTestId('menu-switcher').click();
      await page.getByTestId(`menu-switcher-${two.name}`).click();
      await openViews(page);
      await expect(page.getByTestId('nav-item-second-home')).toBeVisible();
      await expect(page.getByTestId('nav-item-first-home')).toHaveCount(0);
      const other = await second.newPage();
      await signIn(other, true);
      await openViews(other);
      await expect(other.getByTestId('nav-item-second-home')).toBeVisible();
    } finally {
      await first.close();
      await second.close();
      await removeOwnSetting(request, 'ui.nav.menu', memberToken());
      for (const id of ids) await dropRow(request, `/api/ui-menus/${id}`);
    }
  });

  test('a link carries its params and query to the URL', async ({ page, request }) => {
    const collection = await createCollection(request, [{ name: 'title', type: 'STRING' }], { canRead: true }, { canRead: true });
    const body = menuBody([{ key: 'group', label: 'Group', children: [
      { key: 'list', route: 'core.app.records', params: { collection: collection.name }, query: { pageSize: '10' } },
    ] }], { sortOrder: -1 });
    const id = await createRow(request, '/api/ui-menus', 'ui-menus', body);
    try {
      await signIn(page, true);
      // The Views popover renders its groups open (MenuItems layout "sidebar").
      // A page that finishes loading focuses its heading, which closes a menu opened before that.
      await expect(async () => {
        await openViews(page);
        await expect(page.getByTestId('nav-group-group')).toHaveAttribute('aria-expanded', 'true', { timeout: 1000 });
        await page.getByTestId('nav-item-list').click({ timeout: 2000 });
      }).toPass({ timeout: 20_000 });
      await expect(page).toHaveURL(new RegExp(`/app/o/${collection.name}\\?pageSize=10$`));
    } finally {
      await dropRow(request, `/api/ui-menus/${id}`);
      await dropCollection(request, collection);
    }
  });

  test('a favorite shows in a kn.favorites block in another browser', async ({ browser, request }) => {
    // The default home draws nothing (spec p1/11 → Home): the favorites are a block a view places.
    const owned = new Owned(request);
    const favorites: Json = { kind: 'component', id: 'favorites', type: 'kn.favorites', componentVersion: '1.0.0', props: {}, slots: {}, events: {} };
    const view = await makeView(request, owned, definition([favorites]));
    const collection = await createCollection(request, [{ name: 'title', type: 'STRING' }], { canRead: true }, { canRead: true });
    // A favorite's label is the record's display value; without a display field that is its id.
    const display = await api(request, 'PATCH', `/api/collections/${collection.id}`, { data: { type: 'collections', id: collection.id,
      attributes: {}, relationships: { displayFieldId: { data: { type: 'fields', id: collection.fields?.title } } } } });
    expect(display.status, JSON.stringify(display.body)).toBe(200);
    const record = await createRecord(request, collection.name, { title: 'Favored record' });
    const first = await browser.newContext();
    const second = await browser.newContext();
    try {
      const page = await first.newPage();
      await signIn(page, true);
      await page.goto(tenantPath(`/app/o/${collection.name}/${record}`));
      await page.getByTestId('favorite-toggle').click();
      await expect(page.getByTestId('favorite-toggle')).toHaveAttribute('aria-pressed', 'true');
      const other = await second.newPage();
      await signIn(other, true);
      await other.goto(path(view.name));
      await expect(other.getByTestId('favorites-block')).toContainText('Favored record', { timeout: 15_000 });
    } finally {
      await first.close();
      await second.close();
      await owned.drop();
      const token = memberToken();
      for (const row of rows((await api(request, 'GET', '/api/me/ui-menus', undefined, { token })).body)) {
        await dropRow(request, `/api/me/ui-menus/${String(row.id)}`, token);
      }
      await dropCollection(request, collection);
    }
  });

  test('the palette finds pages and a member never loads setup code', async ({ page }) => {
    const paths = requestedPaths(page);
    await signIn(page, true);
    await page.keyboard.press('ControlOrMeta+k');
    await expect(page.getByTestId('command-palette')).toBeVisible();
    await page.getByTestId('palette-input').fill('home');
    await expect(page.getByTestId('palette-option-core.app.home')).toBeVisible();
    await page.getByTestId('palette-input').fill('users');
    await expect(page.getByTestId('palette-option-core.users')).toHaveCount(0);
    await page.getByTestId('palette-input').fill('home');
    await page.keyboard.press('Enter');
    await expect(page).toHaveURL(new RegExp(`/${required('UI_TENANT_SLUG')}/app/home$`));
    expect(paths.filter(path => path.includes('/ui/setup/'))).toEqual([]);
  });

  test('the editor keeps a nested group', async ({ page, request }) => {
    const body = menuBody([]);
    const id = await createRow(request, '/api/ui-menus', 'ui-menus', body);
    try {
      await signIn(page);
      await page.goto(await routePath(request, 'core.menus.edit', { id }));
      const tree = page.getByTestId('menu-tree');
      await tree.getByRole('button', { name: 'Add group' }).click();
      await tree.getByRole('textbox', { name: 'Label' }).fill('Group');
      await tree.getByRole('button', { name: 'Add link' }).click();
      await tree.getByRole('combobox', { name: 'Route' }).fill('core.app.home');
      await tree.getByRole('button', { name: 'Indent' }).click();
      const saved = page.waitForResponse(reply => reply.request().method() === 'PATCH' && reply.url().includes(`/api/ui-menus/${id}`));
      await page.getByRole('button', { name: 'Save' }).click();
      expect((await saved).status()).toBe(200);
      await page.reload();
      await expect(page.getByTestId('menu-tree').getByRole('treeitem', { level: 2 })).toHaveCount(1);
      const items = attrs((await api(request, 'GET', `/api/ui-menus/${id}`)).body.data as Json).items as Json[];
      expect(items[0]).toMatchObject({ label: 'Group', children: [expect.objectContaining({ route: 'core.app.home' })] });
    } finally { await dropRow(request, `/api/ui-menus/${id}`); }
  });
});
