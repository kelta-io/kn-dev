/**
 * P2/28 cases (specs/p2/28-list-views.md): saved views and list modes. They passed on a local all-in-one stack (spec §9).
 * P8/18's case (specs/p8/18-view-rough-edges.md R12, R15) is at the end: a shared view's relative
 * values bind for each reader. It was written with the spec and has not run.
 */
import type { APIRequestContext, Page } from '@playwright/test';
import { forSlice } from '../support/slices';
import { api, expect, object, resource, signIn, test, type Json } from '../support/runtime';
import {
  attrs, createCollection, createRecord, createRow, jsonapi, dropCollection, dropRow, errorsOf, expectRefused, memberToken,
  pointers, removeOwnSetting, requestedPaths, rows, tenantB, tenantPath, unique, writeTenantSetting, type OwnedCollection,
} from '../support/config';

const stages = { values: ['open', 'won'].map(value => ({ value, label: value, active: true })) };
const fields: Json[] = [
  { name: 'title', type: 'STRING' },
  { name: 'amount', type: 'INTEGER' },
  { name: 'stage', type: 'PICKLIST', picklist: stages },
  { name: 'dueAt', type: 'DATETIME' },
  { name: 'coverUrl', type: 'URL' },
];
const access = { canRead: true, canCreate: true, canEdit: true, canDelete: true };
const relation = (collection: OwnedCollection) => ({ collectionId: { data: { type: 'collections', id: collection.id } } });
const view = (extra: Json = {}) => ({ name: unique('view'), displayName: 'Acceptance view', columns: ['title', 'amount'], ...extra });
const listPath = (collection: OwnedCollection, query = '') => tenantPath(`/app/o/${collection.name}${query}`);

function shared(request: APIRequestContext, collection: OwnedCollection, attributes: Json = view()): Promise<string> {
  return createRow(request, '/api/list-views', 'list-views', attributes, relation(collection));
}
function personal(request: APIRequestContext, collection: OwnedCollection, attributes: Json = view(), token?: string): Promise<string> {
  return createRow(request, '/api/me/list-views', 'list-views', attributes, relation(collection), token);
}
/** A new profile with API_ACCESS and read on `collection`, without MANAGE_LISTVIEWS (Standard User holds it). */
async function profileWithoutListViews(request: APIRequestContext, collection: OwnedCollection): Promise<string> {
  const id = await createRow(request, '/api/profiles', 'profiles', { name: unique('No list views'), description: 'kn-dev acceptance p2/28' });
  const profile = { profileId: { data: { type: 'profiles', id } } };
  await createRow(request, '/api/profile-system-permissions', 'profile-system-permissions', { permissionName: 'API_ACCESS' }, profile);
  await createRow(request, '/api/profile-object-permissions', 'profile-object-permissions',
    { canRead: true, canCreate: false, canEdit: false, canDelete: false },
    { ...profile, collectionId: { data: { type: 'collections', id: collection.id } } });
  return id;
}

/** A token of a new user on `profileWithoutListViews`, minted by the admin. */
async function readerWithoutListViews(request: APIRequestContext, collection: OwnedCollection): Promise<string> {
  const profile = { profileId: { data: { type: 'profiles', id: await profileWithoutListViews(request, collection) } } };
  const user = await createRow(request, '/api/users', 'users', { email: `${unique('acc-p228')}@example.com`, userType: 'INTERNAL', status: 'ACTIVE' }, profile);
  const expiresAt = new Date(Date.now() + 86_400_000).toISOString();
  const minted = await api(request, 'POST', `/api/admin/users/${user}/tokens`, jsonapi('personal-access-tokens', { name: unique('p228'), expiresAt }));
  expect(minted.status, JSON.stringify(minted.body)).toBe(201);
  return String(attrs(resource(minted.body)).token);
}

/**
 * Runs `body` with the browser member (UI_MEMBER_*) moved to `profileWithoutListViews`, then moves
 * the member back. Built-in profiles cannot lose a permission, so the member changes profile.
 */
async function memberWithoutListViews(request: APIRequestContext, collection: OwnedCollection, body: () => Promise<void>): Promise<void> {
  const me = resource((await api(request, 'GET', '/api/me', undefined, { token: memberToken() })).body);
  const related = (name: string) => String(((object(me.relationships) ? me.relationships[name] : undefined) as { data?: { id?: string } } | undefined)?.data?.id);
  const user = related('user'), before = related('profile');
  const move = async (profile: string) => {
    const moved = await api(request, 'PATCH', `/api/users/${user}`, jsonapi('users', {}, { profileId: { data: { type: 'profiles', id: profile } } }, user));
    expect(moved.status, JSON.stringify(moved.body)).toBe(200);
  };
  await move(await profileWithoutListViews(request, collection));
  try { await body(); } finally { await move(before); }
}
async function open(page: Page, collection: OwnedCollection, query = '', member = true): Promise<void> {
  await signIn(page, member);
  await page.goto(listPath(collection, query));
}

test.describe('P2.28 list views', forSlice('p2/28'), () => {
  let collection: OwnedCollection;
  test.beforeAll(async ({ request }) => { collection = await createCollection(request, fields, access, access); });
  test.afterAll(async ({ request }) => { await dropCollection(request, collection); });

  test('a shared view round-trips and goes with its collection', async ({ request }) => {
    const own = await createCollection(request, fields, access, access);
    const body = view({ filters: [{ field: 'stage', op: 'eq', value: 'open' }], sort: [{ field: 'amount', direction: 'desc' }, { field: 'title', direction: 'asc' }], pageSize: 25, mode: 'table' });
    const id = await shared(request, own, body);
    expect(attrs((await api(request, 'GET', `/api/list-views/${id}`)).body.data as Json)).toMatchObject(body);
    await dropCollection(request, own);
    expectRefused(await api(request, 'GET', `/api/list-views/${id}`), 404, 'NOT_FOUND');
  });

  test('only MANAGE_LISTVIEWS writes a shared view', async ({ request }) => {
    const id = await shared(request, collection);
    try {
      const noGrant = process.env.UI_NO_LISTVIEWS_TOKEN ?? await readerWithoutListViews(request, collection);
      expectRefused(await api(request, 'PATCH', `/api/list-views/${id}`, jsonapi('list-views', { displayName: 'No' }, undefined, id), { token: noGrant }), 403, 'FORBIDDEN');
      expect((await api(request, 'GET', `/api/list-views/${id}`, undefined, { token: noGrant })).status, 'reading needs only the collection').toBe(200);
    } finally { await dropRow(request, `/api/list-views/${id}`); }
  });

  test('a bad view is refused with a pointer per field', async ({ request }) => {
    const cases: Array<[Json, string]> = [
      [{ columns: [] }, '/data/attributes/columns'],
      [{ columns: ['nope'] }, '/data/attributes/columns/0'],
      [{ columns: ['title', 'title'] }, '/data/attributes/columns/1'],
      [{ filters: [{ field: 'nope', op: 'eq', value: 'x' }] }, '/data/attributes/filters/0/field'],
      [{ filters: [{ field: 'amount', op: 'contains', value: 'x' }] }, '/data/attributes/filters/0/op'],
      [{ sort: [{ field: 'nope', direction: 'asc' }] }, '/data/attributes/sort/0/field'],
      [{ mode: 'kanban', modeConfig: { kanban: { laneField: 'title' } } }, '/data/attributes/modeConfig/kanban/laneField'],
      [{ mode: 'calendar', modeConfig: { calendar: { dateField: 'title' } } }, '/data/attributes/modeConfig/calendar/dateField'],
      [{ mode: 'gallery', modeConfig: { gallery: { imageField: 'title' } } }, '/data/attributes/modeConfig/gallery/imageField'],
    ];
    for (const [extra, pointer] of cases) {
      const reply = await api(request, 'POST', '/api/list-views', jsonapi('list-views', view(extra), relation(collection)));
      expectRefused(reply, 400);
      expect(pointers(reply)).toContain(pointer);
    }
  });

  test('a second default is refused and names the first', async ({ request }) => {
    const first = await shared(request, collection, view({ isDefault: true }));
    try {
      const second = await api(request, 'POST', '/api/list-views', jsonapi('list-views', view({ isDefault: true }), relation(collection)));
      expectRefused(second, 409, 'DEFAULT_VIEW_EXISTS');
      expect(JSON.stringify(errorsOf(second)[0]?.meta)).toContain(first);
      const mine = await personal(request, collection, view({ isDefault: true }), memberToken());
      await dropRow(request, `/api/me/list-views/${mine}`, memberToken());
    } finally { await dropRow(request, `/api/list-views/${first}`); }
  });

  test('a personal view stays private', async ({ request }) => {
    const token = memberToken();
    const id = await personal(request, collection, view(), token);
    try {
      expectRefused(await api(request, 'GET', `/api/list-views/${id}`), 404, 'NOT_FOUND');
      expectRefused(await api(request, 'GET', `/api/me/list-views/${id}`), 404, 'NOT_FOUND');
      expect(rows((await api(request, 'GET', `/api/list-views?filter[collectionId][eq]=${collection.id}`)).body).map(row => row.id)).not.toContain(id);
      const items = await api(request, 'GET', '/api/admin/config/types/list-views/items?page[size]=200');
      expect(JSON.stringify(items.body)).not.toContain(id);
      expect(rows((await api(request, 'GET', `/api/me/list-views?filter[collectionId][eq]=${collection.id}`, undefined, { token })).body).map(row => row.id)).toEqual([id]);
    } finally { await dropRow(request, `/api/me/list-views/${id}`, token); }
  });

  test('personal views stop at the limit', async ({ request }) => {
    const token = memberToken();
    const restore = await writeTenantSetting(request, 'ui.list-views.max-personal-per-collection', 1);
    const id = await personal(request, collection, view(), token);
    try {
      const over = await api(request, 'POST', '/api/me/list-views', jsonapi('list-views', view(), relation(collection)), { token });
      expectRefused(over, 400);
      expect(pointers(over)).toContain('/data/attributes/_record');
    } finally {
      await dropRow(request, `/api/me/list-views/${id}`, token);
      await restore();
    }
  });

  test('a shared view protects its field and a personal one does not', async ({ request }) => {
    const own = await createCollection(request, [...fields, { name: 'extra', type: 'STRING' }, { name: 'other', type: 'STRING' }], access, access);
    const token = memberToken();
    const fieldId = async (name: string) => String(rows((await api(request, 'GET', `/api/fields?filter[collectionId][eq]=${own.id}&filter[name][eq]=${name}`)).body)[0]?.id);
    const sharedId = await shared(request, own, view({ columns: ['title', 'extra'] }));
    const personalId = await personal(request, own, view({ columns: ['title', 'other'] }), token);
    try {
      expectRefused(await api(request, 'DELETE', `/api/fields/${await fieldId('extra')}`), 409, 'IN_USE');
      expect((await api(request, 'DELETE', `/api/fields/${await fieldId('other')}`)).status).toBe(204);
      expect((await api(request, 'GET', `/api/me/list-views/${personalId}`, undefined, { token })).status, 'the view stays, with a dangling column').toBe(200);
    } finally {
      await dropRow(request, `/api/me/list-views/${personalId}`, token);
      await dropRow(request, `/api/list-views/${sharedId}`);
      await dropCollection(request, own);
    }
  });

  test('a view of an unreadable collection is not listed', async ({ request }) => {
    const closed = await createCollection(request, fields);
    const id = await shared(request, closed);
    try {
      const token = memberToken();
      expectRefused(await api(request, 'GET', `/api/list-views/${id}`, undefined, { token }), 404, 'NOT_FOUND');
      expect(rows((await api(request, 'GET', '/api/list-views', undefined, { token })).body).map(row => row.id)).not.toContain(id);
    } finally {
      await dropRow(request, `/api/list-views/${id}`);
      await dropCollection(request, closed);
    }
  });

  test('another tenant\'s view is not found', async ({ request }) => {
    const id = await shared(request, collection);
    try { expectRefused(await api(request, 'GET', `/api/list-views/${id}`, undefined, tenantB()), 404, 'NOT_FOUND'); }
    finally { await dropRow(request, `/api/list-views/${id}`); }
  });
});

test.describe('P2.28 lists in the shell', forSlice('p2/28'), () => {
  test.describe.configure({ mode: 'serial' });
  let collection: OwnedCollection;
  const records: string[] = [];
  test.beforeAll(async ({ request }) => {
    collection = await createCollection(request, fields, access, access);
    for (const [title, amount, stage, cover] of [['Alpha', 10, 'open', 'https://images.invalid/a.png'], ['Beta', 20, 'open', 'http://images.invalid/b.png'], ['Gamma', 30, 'won', '']] as const) {
      records.push(await createRecord(request, collection.name, { title, amount, stage, dueAt: '2026-11-16T23:30:00Z', ...(cover === '' ? {} : { coverUrl: cover }) }));
    }
  });
  test.afterAll(async ({ request }) => { await dropCollection(request, collection); });

  test('columns, multi-sort and filters reach the URL and a saved view', async ({ browser, page, request }) => {
    const token = memberToken();
    await open(page, collection);
    await page.getByTestId('column-chooser').click();
    await page.getByTestId('column-toggle-amount').click();
    await expect(page.getByRole('columnheader', { name: 'amount' })).toHaveCount(0);
    await page.getByTestId('column-toggle-amount').click();
    await page.getByTestId('column-up-amount').focus();
    await page.keyboard.press('Enter');
    await page.keyboard.press('Escape');
    await page.getByRole('columnheader', { name: 'stage' }).click();
    await page.getByRole('columnheader', { name: 'amount' }).click({ modifiers: ['Shift'] });
    await expect(page).toHaveURL(/sort=stage%2C?amount|sort=stage,amount/);
    await page.getByTestId('filter-add').click();
    await page.getByTestId('filter-field-0').click();
    await page.getByTestId('field-binder-row-stage').click();
    await page.getByTestId('filter-row-0').getByLabel('Value').selectOption('open');
    await page.getByTestId('filter-add').click();
    await page.getByTestId('filter-field-1').click();
    await page.getByTestId('field-binder-row-amount').click();
    await page.getByTestId('filter-row-1').getByLabel('Operator').selectOption('gt');
    await page.getByTestId('filter-row-1').getByLabel('Value').fill('15');
    await expect(page.getByRole('row').filter({ hasText: 'Beta' })).toBeVisible();
    await expect(page.getByRole('row').filter({ hasText: 'Alpha' })).toHaveCount(0);
    expect(new URL(page.url()).searchParams.get('filter')).toContain('stage');
    const name = unique('Saved');
    await page.getByTestId('save-view-button').click();
    await page.getByLabel('View name').fill(name);
    await page.getByRole('button', { name: 'Save view' }).click();
    const other = await browser.newContext();
    try {
      const second = await other.newPage();
      await open(second, collection);
      await second.getByTestId('view-selector').click();
      await second.getByRole('option', { name }).click();
      await expect(second.getByRole('row').filter({ hasText: 'Beta' })).toBeVisible();
      await expect(second.getByRole('row').filter({ hasText: 'Alpha' })).toHaveCount(0);
    } finally {
      await other.close();
      for (const row of rows((await api(request, 'GET', `/api/me/list-views?filter[collectionId][eq]=${collection.id}`, undefined, { token })).body)) {
        await dropRow(request, `/api/me/list-views/${String(row.id)}`, token);
      }
    }
  });

  test('a personal default wins and the URL wins over it', async ({ page, request }) => {
    const token = memberToken();
    const publicId = await shared(request, collection, view({ isDefault: true, filters: [{ field: 'title', op: 'eq', value: 'Alpha' }] }));
    const mineId = await personal(request, collection, view({ isDefault: true, filters: [{ field: 'title', op: 'eq', value: 'Beta' }] }), token);
    try {
      await open(page, collection);
      await expect(page.getByRole('row').filter({ hasText: 'Beta' })).toBeVisible();
      await expect(page.getByRole('row').filter({ hasText: 'Alpha' })).toHaveCount(0);
      await page.goto(listPath(collection, `?view=${publicId}`));
      await expect(page.getByRole('row').filter({ hasText: 'Alpha' })).toBeVisible();
      await expect(page.getByRole('row').filter({ hasText: 'Beta' })).toHaveCount(0);
    } finally {
      await dropRow(request, `/api/me/list-views/${mineId}`, token);
      await dropRow(request, `/api/list-views/${publicId}`);
    }
  });

  test('a link opens the exact state', async ({ page }) => {
    const filter = encodeURIComponent(JSON.stringify([{ field: 'stage', op: 'eq', value: 'won' }]));
    await open(page, collection, `?filter=${filter}&sort=-amount&page=1&pageSize=10`);
    await expect(page.getByRole('row').filter({ hasText: 'Gamma' })).toBeVisible();
    await expect(page.getByRole('row').filter({ hasText: 'Alpha' })).toHaveCount(0);
    await expect(page.getByRole('columnheader', { name: 'amount' })).toHaveAttribute('aria-sort', 'descending');
  });

  test('a switched mode is the user\'s alone', async ({ browser, page, request }) => {
    const id = await shared(request, collection, view({ mode: 'table' }));
    const token = memberToken();
    try {
      await open(page, collection, `?view=${id}`);
      await page.getByTestId('mode-switcher').click();
      await page.getByTestId('mode-gallery').click();
      await expect(page.getByTestId('gallery-grid')).toBeVisible();
      expect(attrs((await api(request, 'GET', `/api/list-views/${id}`)).body.data as Json).mode, 'the shared row is unchanged').toBe('table');
      await page.goto(listPath(collection, `?view=${id}`));
      await expect(page.getByTestId('gallery-grid')).toBeVisible();
      const context = await browser.newContext();
      const admin = await context.newPage();
      await open(admin, collection, `?view=${id}`, false);
      // A list with row selection is a grid (spec p8/26).
      await expect(admin.getByRole('grid')).toBeVisible();
      await context.close();
    } finally {
      await removeOwnSetting(request, 'ui.list.mode-choices', token);
      await dropRow(request, `/api/list-views/${id}`);
    }
  });

  /** An app menu linking the list at each `query`, and home, for in-app navigation (no reload). */
  async function listMenu(request: APIRequestContext, links: Record<string, Json>): Promise<() => Promise<void>> {
    const route = { route: 'core.app.records', params: { collection: collection.name } };
    const id = await createRow(request, '/api/ui-menus', 'ui-menus', {
      name: unique('list-menu'), displayName: 'Acceptance list', sortOrder: -1,
      items: [
        { key: 'home', route: 'core.app.home' },
        ...Object.entries(links).map(([key, query]) => ({ key, label: key, ...route, query })),
      ],
    });
    return () => dropRow(request, `/api/ui-menus/${id}`);
  }
  const follow = (page: Page, key: string) => page.getByTestId(`nav-item-${key}`).click();
  const amount = (page: Page) => page.getByRole('columnheader', { name: 'amount' });

  test('a menu link to another view of the same list applies it', async ({ page, request }) => {
    const drop = await listMenu(request, { up: { sort: 'amount' }, down: { sort: '-amount' } });
    try {
      await signIn(page, true);
      await follow(page, 'up');
      await expect(amount(page)).toHaveAttribute('aria-sort', 'ascending');
      await follow(page, 'down');
      await expect(amount(page)).toHaveAttribute('aria-sort', 'descending');
      await expect(page.getByRole('row').nth(1)).toContainText('Gamma');
    } finally { await drop(); }
  });

  test('back and forward restore the list', async ({ page, request }) => {
    const drop = await listMenu(request, { up: { sort: 'amount' }, down: { sort: '-amount' } });
    try {
      await signIn(page, true);
      await follow(page, 'up');
      await expect(amount(page)).toHaveAttribute('aria-sort', 'ascending');
      await follow(page, 'down');
      await expect(amount(page)).toHaveAttribute('aria-sort', 'descending');
      await page.goBack();
      await expect(amount(page)).toHaveAttribute('aria-sort', 'ascending');
      await expect(page.getByRole('row').nth(1)).toContainText('Alpha');
      await page.goForward();
      await expect(amount(page)).toHaveAttribute('aria-sort', 'descending');
      await expect(page.getByRole('row').nth(1)).toContainText('Gamma');
    } finally { await drop(); }
  });

  test('a switched mode holds after leaving and returning, without a reload', async ({ page, request }) => {
    const id = await shared(request, collection, view({ mode: 'table' }));
    const drop = await listMenu(request, { cards: { view: id } });
    try {
      await signIn(page, true);
      await follow(page, 'cards');
      await page.getByTestId('mode-switcher').click();
      // P8/34 R7: the next session sees the choice after own_setting has stored it. The
      // gallery renders optimistically, so wait for the browser write and exact server value.
      const [stored] = await Promise.all([
        page.waitForResponse(response => {
          const method = response.request().method();
          return new URL(response.url()).pathname.includes('/api/me/setting-values')
            && (method === 'POST' || method === 'PATCH') && response.ok();
        }, { timeout: 15_000 }),
        page.getByTestId('mode-gallery').click(),
      ]);
      await stored.finished();
      await expect(page.getByTestId('gallery-grid')).toBeVisible();
      await expect.poll(async () => {
        const reply = await api(request, 'GET', '/api/me/setting-values?filter[key]=ui.list.mode-choices', undefined, { token: memberToken() });
        expect(reply.status).toBe(200);
        const value = rows(reply.body).map(attrs).find(row => row.key === 'ui.list.mode-choices')?.value;
        return object(value) ? value[id] : undefined;
      }, { timeout: 15_000 }).toBe('gallery');
      await follow(page, 'home');
      await expect(page.getByTestId('gallery-grid')).toHaveCount(0);
      await follow(page, 'cards');
      await expect(page.getByTestId('gallery-grid')).toBeVisible();
    } finally {
      await drop();
      await removeOwnSetting(request, 'ui.list.mode-choices', memberToken());
      await dropRow(request, `/api/list-views/${id}`);
    }
  });

  test('group totals are true across pages', async ({ page }) => {
    await open(page, collection, '?group=stage&pageSize=10&sort=title');
    await expect(page.getByTestId('group-header-open')).toContainText('2');
    await expect(page.getByTestId('group-header-open')).toContainText('30');
    await page.goto(listPath(collection, '?group=stage&pageSize=1&sort=title'));
    await expect(page.getByTestId('group-header-open'), 'one row shows, the total is the whole result').toContainText('2');
  });

  test('the view switcher shows the records as a board', async ({ page }) => {
    await open(page, collection, '?mode=kanban');
    await expect(page.getByTestId('kanban-board')).toBeVisible();
    await expect(page.getByTestId('kanban-lane-open').getByTestId(`kanban-card-${records[0]}`)).toBeVisible();
    await expect(page.getByTestId('kanban-lane-won').getByTestId(`kanban-card-${records[2]}`)).toBeVisible();
  });

  test('a move by keyboard patches and a refusal snaps back', async ({ page, request }) => {
    const id = String(records[1]);
    await open(page, collection, '?mode=kanban');
    await page.getByTestId(`kanban-move-${id}`).focus();
    await page.keyboard.press('Enter');
    await page.getByRole('menuitem', { name: 'won' }).click();
    await expect(page.getByTestId('kanban-lane-won').getByTestId(`kanban-card-${id}`)).toBeVisible();
    await expect.poll(async () => attrs((await api(request, 'GET', `/api/${collection.name}/${id}`)).body.data as Json).stage).toBe('won');
    // A validation rule refuses the next write of this record (amount 20). A stale version would
    // race the realtime update that refreshes the card, so the refusal is the rule's.
    // A metadata write: it may wait on the tenant's metadata lock, as createCollection's do.
    const made = await api(request, 'POST', '/api/validation-rules', jsonapi('validation-rules',
      { name: unique('no-move'), errorConditionFormula: 'amount > 15', errorMessage: 'Amount over 15 is locked' },
      { collectionId: { data: { type: 'collections', id: collection.id } } }), { timeout: 30_000 });
    expect(made.status, JSON.stringify(made.body)).toBe(201);
    const rule = String(resource(made.body).id);
    try {
      await page.getByTestId(`kanban-move-${id}`).click();
      await page.getByRole('menuitem', { name: 'open' }).click();
      await expect(page.getByTestId('kanban-error')).toBeVisible();
      await expect(page.getByTestId('kanban-lane-won').getByTestId(`kanban-card-${id}`), 'a refused move snaps back').toBeVisible();
    } finally { await api(request, 'DELETE', `/api/validation-rules/${rule}`, undefined, { timeout: 30_000 }); }
    await api(request, 'PATCH', `/api/${collection.name}/${id}`, jsonapi(collection.name, { stage: 'open' }, undefined, id));
  });

  test('the calendar places a datetime on the user\'s day', async ({ browser, request }) => {
    // The list draws in the user's zone (kn-dev spec p2/43 Q1, p8/34 C7): the profile's, not the browser's.
    // `open` signs the member in.
    const me = resource((await api(request, 'GET', '/api/me', undefined, { token: memberToken() })).body);
    const user = `/api/users/${String(me.id)}`;
    const zone = (timezone: unknown) => api(request, 'PATCH', user, jsonapi('users', { timezone }, undefined, String(me.id)));
    const before = attrs(resource((await api(request, 'GET', user)).body)).timezone;
    expect((await zone('Asia/Tokyo')).status).toBe(200);
    const context = await browser.newContext({ timezoneId: 'Asia/Tokyo' });
    try {
      const page = await context.newPage();
      await open(page, collection, '?mode=calendar');
      await expect(page.getByTestId('calendar-grid')).toBeVisible();
      // The calendar opens on today's month: walk back to the record's month, or forward to it.
      const toward = Date.now() > Date.parse('2026-11-16T23:30:00Z') ? 'calendar-prev' : 'calendar-next';
      // Each step waits for its month's grid (its label is the month) to draw, so the walk never
      // passes the record's month; the heading above it may draw first.
      const grid = page.getByTestId('calendar-grid');
      for (let step = 0; step < 24 && (await page.getByTestId('calendar-day-2026-11-17').count()) === 0; step += 1) {
        const shown = await grid.getAttribute('aria-label');
        await page.getByTestId(toward).click();
        await expect(grid).not.toHaveAttribute('aria-label', shown ?? '');
      }
      // The fixture collection has no display field, so a chip is titled by its record id (spec p2/28 R21).
      await expect(page.getByTestId('calendar-day-2026-11-17').getByRole('link', { name: records[0], exact: true }), '23:30 UTC is the next day in Tokyo').toBeVisible();
    } finally {
      await context.close();
      expect((await zone(before)).status).toBe(200);
    }
  });

  test('the gallery shows an https image and a placeholder', async ({ page }) => {
    await open(page, collection, '?mode=gallery');
    await expect(page.getByTestId('gallery-grid')).toBeVisible();
    await expect(page.getByTestId(`gallery-placeholder-${records[1]}`), 'http is not loaded').toBeVisible();
    await expect(page.getByTestId(`gallery-placeholder-${records[2]}`), 'no image').toBeVisible();
    await expect(page.getByTestId(`gallery-card-${records[0]}`)).toContainText('Alpha');
  });

  test('page sizes come from the setting', async ({ page, request }) => {
    const restore = await writeTenantSetting(request, 'ui.list.page-sizes', [5, 15]);
    try {
      await open(page, collection);
      await expect(page.getByRole('combobox', { name: 'Rows per page' }).getByRole('option')).toHaveText(['5', '15']);
    } finally { await restore(); }
  });

  test('a view that cannot apply reads nothing', async ({ page, request }) => {
    const own = await createCollection(request, [...fields, { name: 'gone', type: 'STRING' }], access, access);
    await createRecord(request, own.name, { title: 'Hidden by the filter' });
    const token = memberToken();
    const id = await personal(request, own, view({ filters: [{ field: 'gone', op: 'eq', value: 'x' }] }), token);
    const field = rows((await api(request, 'GET', `/api/fields?filter[collectionId][eq]=${own.id}&filter[name][eq]=gone`)).body)[0];
    await dropRow(request, `/api/fields/${String(field?.id)}`);
    const paths = requestedPaths(page);
    try {
      await open(page, own, `?view=${id}`);
      await expect(page.getByTestId('view-unavailable')).toBeVisible();
      await expect(page.getByText('Hidden by the filter')).toHaveCount(0);
      expect(paths.filter(path => path.endsWith(`/api/${own.name}`)), 'no record read').toEqual([]);
    } finally {
      await dropRow(request, `/api/me/list-views/${id}`, token);
      await dropCollection(request, own);
    }
  });

  test('a member gets no controls for a shared view', async ({ page, request }) => {
    const id = await shared(request, collection);
    try {
      await memberWithoutListViews(request, collection, async () => {
        await open(page, collection, `?view=${id}`);
        await expect(page.getByTestId('save-view-button'), 'a personal view needs no permission').toBeVisible();
        await expect(page.getByTestId('publish-view-button')).toHaveCount(0);
        await expect(page.getByTestId('view-actions'), 'no rename or delete of a shared view').toHaveCount(0);
      });
    } finally { await dropRow(request, `/api/list-views/${id}`); }
  });
});

test.describe('P8.36 groups in option order', forSlice('p8/36'), () => {
  test('groups follow the option order across pages', async ({ page, request }) => {
    const values = [['new', 'New'], ['agreed', 'Agreed'], ['closed', 'Closed']].map(([value, label]) => ({ value, label, active: true }));
    const own = await createCollection(request, [
      { name: 'title', type: 'STRING' }, { name: 'stage', type: 'PICKLIST', picklist: { values } },
    ], access, access);
    try {
      for (const [title, stage] of [['C', 'closed'], ['A1', 'agreed'], ['N1', 'new'], ['A2', 'agreed'], ['N2', 'new']] as const) {
        await createRecord(request, own.name, { title, stage });
      }
      const headers = page.locator('[data-testid^="group-header-"]');
      await open(page, own, '?group=stage&pageSize=3&sort=title');
      await expect(headers).toHaveText([/New/, /Agreed/]);
      await page.goto(listPath(own, '?group=stage&pageSize=3&sort=title&page=2'));
      await expect(headers).toHaveText([/Agreed/, /Closed/]);
    } finally { await dropCollection(request, own); }
  });
});

/** The id the shell binds `{"$user": "id"}` to: its boot read of `/api/me` for this page's sign-in. */
async function signedInUser(page: Page, member: boolean): Promise<string> {
  const me = page.waitForResponse(reply => reply.request().method() === 'GET' && reply.ok() &&
    new URL(reply.url()).pathname.endsWith('/api/me'), { timeout: 60_000 });
  await signIn(page, member);
  return String(resource((await (await me).json()) as Json).id);
}

test.describe('P8.18 relative values in a shared view', forSlice('p8/18'), () => {
  test('a shared view with $today and $user shows each reader their own rows', async ({ browser, page, request }) => {
    const users = rows((await api(request, 'GET', '/api/collections?filter[name][eq]=users')).body)[0];
    expect(users, 'the users collection').toBeDefined();
    const collection = await createCollection(request, [
      { name: 'title', type: 'STRING' },
      { name: 'dueAt', type: 'DATETIME' },
      { name: 'owner', type: 'LOOKUP', referenceCollectionId: String(users?.id) },
    ], access, access);
    const context = await browser.newContext();
    try {
      const admin = await context.newPage();
      const memberId = await signedInUser(page, true);
      const adminId = await signedInUser(admin, false);
      expect(adminId, 'two readers').not.toBe(memberId);
      const soon = new Date(Date.now() + 3_600_000).toISOString();
      const old = new Date(Date.now() - 30 * 86_400_000).toISOString();
      const owner = (id: string) => ({ owner: { data: { type: 'users', id } } });
      for (const [title, dueAt, id] of [
        ['Member soon', soon, memberId], ['Member old', old, memberId],
        ['Admin soon', soon, adminId], ['Admin old', old, adminId],
      ] as const) {
        await createRecord(request, collection.name, { title, dueAt }, owner(id));
      }
      // Due from the start of yesterday in the reader's zone, and the reader's own.
      const filters = [
        { field: 'owner', op: 'eq', value: { $user: 'id' } },
        { field: 'dueAt', op: 'gte', value: { $today: '-P1D' } },
      ];
      const id = await shared(request, collection, view({ columns: ['title', 'dueAt'], filters }));
      expect(attrs(resource((await api(request, 'GET', `/api/list-views/${id}`)).body)).filters, 'stored as tokens, never bound').toEqual(filters);
      for (const [reader, mine, others] of [
        [page, 'Member soon', ['Member old', 'Admin soon', 'Admin old']],
        [admin, 'Admin soon', ['Admin old', 'Member soon', 'Member old']],
      ] as const) {
        await reader.goto(listPath(collection, `?view=${id}`));
        await expect(reader.getByRole('row').filter({ hasText: mine })).toBeVisible();
        for (const other of others) await expect(reader.getByRole('row').filter({ hasText: other }), other).toHaveCount(0);
      }
    } finally {
      await context.close();
      // The shared view goes with its collection.
      await dropCollection(request, collection);
    }
  });
});
