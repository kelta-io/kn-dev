/** Draft P2/34: a record page is a view, and slot assignments place it. No mocked replies. */
import { forSlice } from '../support/slices';
import { api, attributes, definition, expect, required, resource, signIn, test, type Json } from '../support/runtime';
import { Owned, expectFieldError, expectViewDiagnostic, expectNoReload, key, makeRecord, makeSlot, makeView, manifest, markDocument, rowsOf, shellPath, update, write } from '../support/routing';

const node = (id: string, type: string, props: Json = {}, slots: Json = {}): Json =>
  ({ kind: 'component', id, type, componentVersion: '1.0.0', props, slots, events: {} });
const recordPage = (collection: string, heading = 'Arranged'): Json => definition([node('page', 'kn.record-detail',
  { collection, id: { $route: 'id' } },
  { body: [node('main', 'kn.record-section', { title: heading, columns: 2 }, { children: [node('subject', 'kn.record-field', { field: 'subject', label: 'What' })] })] })]);
const formPage = (collection: string, fields = ['subject']): Json => definition([node('form', 'kn.record-form',
  { collection, id: { $route: 'id' } },
  { sections: [node('main', 'kn.record-section', { title: 'Fill in' }, { children: fields.map(field => node(`f-${field}`, 'kn.record-control', { field })) })] })]);
const viewOf = (ref: string) => ({ kind: 'view', ref });
const action = (label: string) => ({ kind: 'component', ref: 'kn.action-button', params: { label, route: 'core.app' } });
const recordUrl = (collection: string, id: string) => shellPath(`/app/o/${collection}/${id}`);

test.describe('P2.34 record pages and slots', forSlice('p2/34'), () => {
  let owned: Owned;
  test.beforeEach(({ request }) => { owned = new Owned(request); });
  test.afterEach(async () => { await owned.drop(); });

  test('with no assignment the generated page renders', async ({ page, request }) => {
    const { collection, record } = await makeRecord(request, owned);
    await signIn(page);
    await page.goto(recordUrl(collection, record));
    await expect(page.getByTestId('record-detail')).toBeVisible();
    await expect(page.getByTestId('field-values')).toContainText('Acceptance subject');
  });

  test('the validator refuses a bad page or assignment', async ({ request }) => {
    const { collection } = await makeRecord(request, owned);
    const view = await makeView(request, owned, recordPage(collection));
    const other = await makeView(request, owned, recordPage('users'));
    const row = (values: Json) => ({ name: key(), active: true, ...values });
    expectFieldError(await write(request, 'ui-slot-assignments', row({ slot: 'detail.page', collection, target: viewOf(other.name) })), 'slotViewMismatch', 'target');
    expectFieldError(await write(request, 'ui-slot-assignments', row({ slot: 'shell.header', collection, target: action('Go') })), 'slotScope', 'collection');
    expectFieldError(await write(request, 'ui-slot-assignments', row({ slot: 'detail.tab', target: viewOf(view.name), title: 'Tab' })), 'slotScope', 'collection');
    expectFieldError(await write(request, 'ui-slot-assignments', row({ slot: 'list.toolbar', collection, target: { kind: 'component', ref: 'core.setup-hub' } })), 'slotScope', 'target');
    const setup = await makeView(request, owned, recordPage(collection), { area: 'setup' });
    expectFieldError(await write(request, 'ui-slot-assignments', row({ slot: 'detail.page', collection, target: viewOf(setup.name) })), 'slotSetupCode', 'target');
    await makeSlot(request, owned, { slot: 'detail.page', collection, target: viewOf(view.name) });
    expectFieldError(await write(request, 'ui-slot-assignments', row({ slot: 'detail.page', collection, target: viewOf(view.name) })), 'slotDuplicate', 'slot');
    const twice = await write(request, 'ui-views', { name: key(), displayName: 'Twice', active: true, published: true, definition: definition([node('page', 'kn.record-detail',
      { collection, id: { $route: 'id' } }, { body: [node('a', 'kn.record-field', { field: 'subject' }), node('b', 'kn.record-field', { field: 'subject' })] })]) });
    expectViewDiagnostic(twice, 'VIEW_FIELD_DUPLICATE');
  });

  test('an assigned view arranges the record page', async ({ page, request }) => {
    const { collection, record } = await makeRecord(request, owned);
    const view = await makeView(request, owned, recordPage(collection));
    await makeSlot(request, owned, { slot: 'detail.page', collection, target: viewOf(view.name) });
    await signIn(page);
    await page.goto(recordUrl(collection, record));
    await expect(page.getByRole('heading', { name: 'Arranged' })).toBeVisible();
    await expect(page.getByText('What')).toBeVisible();
    await expect(page.getByText('Acceptance subject')).toBeVisible();
  });

  test('a placed field the caller may not read stays hidden', async ({ page, request }) => {
    const { collection, collectionId, record } = await makeRecord(request, owned);
    const fls = await write(request, 'field-permissions', { collectionId, field: 'subject', profile: required('MEMBER_PROFILE'), access: 'NONE' });
    expect(fls.status).toBe(201);
    owned.add('field-permissions', String(resource(fls.body).id));
    const view = await makeView(request, owned, recordPage(collection));
    await makeSlot(request, owned, { slot: 'detail.page', collection, target: viewOf(view.name) });
    await signIn(page, true);
    await page.goto(recordUrl(collection, record));
    await expect(page.getByRole('heading', { name: 'Arranged' })).toHaveCount(0);
    await expect(page.getByText('Acceptance subject')).toHaveCount(0);
  });

  test('an assigned form saves and refuses a missing required field', async ({ page, request }) => {
    const { collection, record } = await makeRecord(request, owned);
    const refused = await write(request, 'ui-views', { name: key(), displayName: 'No fields', active: true, published: true, definition: formPage(collection, []) });
    expectViewDiagnostic(refused, 'VIEW_FORM_REQUIRED_FIELD_MISSING');
    const view = await makeView(request, owned, formPage(collection));
    await makeSlot(request, owned, { slot: 'form.page', collection, target: viewOf(view.name) });
    await signIn(page);
    await page.goto(`${recordUrl(collection, record)}/edit`);
    await expect(page.getByRole('heading', { name: 'Fill in' })).toBeVisible();
    await page.getByLabel('Subject').fill('Edited in a view');
    await page.getByRole('button', { name: 'Save' }).click();
    await expect(page.getByText('Edited in a view')).toBeVisible();
  });

  test('a lost view falls back to the default page', async ({ page, request }) => {
    const { collection, record } = await makeRecord(request, owned);
    const view = await makeView(request, owned, recordPage(collection), { requiredPermission: 'CUSTOMIZE_APPLICATION' });
    await makeSlot(request, owned, { slot: 'detail.page', collection, target: viewOf(view.name) });
    await signIn(page, true);
    await page.goto(recordUrl(collection, record));
    await expect(page.getByTestId('field-values')).toBeVisible();
    await expect(page.getByRole('heading', { name: 'Arranged' })).toHaveCount(0);
  });

  test('inline edit in a view keeps if-match', async ({ page, request }) => {
    const { collection, record } = await makeRecord(request, owned);
    const view = await makeView(request, owned, recordPage(collection));
    await makeSlot(request, owned, { slot: 'detail.page', collection, target: viewOf(view.name) });
    await signIn(page);
    await page.goto(recordUrl(collection, record));
    const patched = page.waitForRequest(req => req.method() === 'PATCH' && req.url().includes(`/api/${collection}/`));
    await page.getByRole('button', { name: 'Edit What' }).click();
    await page.getByLabel('What').fill('Inline');
    await page.keyboard.press('Enter');
    expect((await patched).headers()['if-match']).toBeTruthy();
  });

  test('assignments are admin config', async ({ request }) => {
    const { collection } = await makeRecord(request, owned);
    const view = await makeView(request, owned, recordPage(collection));
    const slot = await makeSlot(request, owned, { slot: 'detail.page', collection, target: viewOf(view.name) });
    const member = required('MEMBER_TOKEN');
    expect((await api(request, 'GET', '/api/ui-slot-assignments', undefined, { token: member })).status).toBe(403);
    expect((await write(request, 'ui-slot-assignments', { name: key(), slot: 'shell.overlay', target: action('Go') }, member)).status).toBe(403);
    const foreign = await api(request, 'GET', `/api/ui-slot-assignments/${slot.id}`, undefined, { base: required('TENANT_B_API_BASE_URL'), token: required('TENANT_B_TOKEN') });
    expect(foreign.status).toBe(404);
    const deletion = await api(request, 'DELETE', `/api/ui-views/${view.id}`);
    expect(deletion.status).toBe(409);
  });

  test('a profile gets its page and only its rows', async ({ request }) => {
    const { collection } = await makeRecord(request, owned);
    const general = await makeView(request, owned, recordPage(collection, 'General'));
    const mine = await makeView(request, owned, recordPage(collection, 'Mine'));
    const other = await makeView(request, owned, recordPage(collection, 'Other'));
    await makeSlot(request, owned, { slot: 'detail.page', collection, target: viewOf(general.name) });
    const own = await makeSlot(request, owned, { slot: 'detail.page', collection, profile: required('MEMBER_PROFILE'), target: viewOf(mine.name) });
    const hidden = await makeSlot(request, owned, { slot: 'detail.page', collection, profile: required('OTHER_PROFILE'), target: viewOf(other.name) });
    const rows = rowsOf(await manifest(request, required('MEMBER_TOKEN')), 'ui-slot-assignments');
    const pages = rows.filter(row => row.slot === 'detail.page' && row.collection === collection);
    expect(pages.map(row => row.name)).toEqual([own.name]);
    expect(JSON.stringify(rows)).not.toContain(hidden.name);
    expect(JSON.stringify(rows)).not.toContain(other.name);
  });

  test('setup screens take only setup slots', async ({ page, request }) => {
    const app = await makeView(request, owned, recordPage('users', 'App arrangement'));
    const setup = await makeView(request, owned, recordPage('users', 'Setup arrangement'), { area: 'setup' });
    await makeSlot(request, owned, { slot: 'detail.page', collection: 'users', target: viewOf(app.name) });
    const row = await makeSlot(request, owned, { slot: 'detail.page', area: 'setup', collection: 'users', target: viewOf(setup.name) });
    const users = await api(request, 'GET', '/api/users?page[size]=1');
    await signIn(page);
    await page.goto(shellPath(`/users/${(users.body.data as { id: string }[])[0].id}`));
    await expect(page.getByRole('heading', { name: 'Setup arrangement' })).toBeVisible();
    await expect(page.getByRole('heading', { name: 'App arrangement' })).toHaveCount(0);
    expect(JSON.stringify(await manifest(request, required('MEMBER_TOKEN')))).not.toContain(row.name);
  });

  test('action tab and toolbar slots render in order', async ({ page, request }) => {
    const { collection, record } = await makeRecord(request, owned);
    const tab = await makeView(request, owned);
    await makeSlot(request, owned, { slot: 'detail.actions', collection, sortOrder: 2, target: action('Second') });
    await makeSlot(request, owned, { slot: 'detail.actions', collection, sortOrder: 1, target: action('First') });
    await makeSlot(request, owned, { slot: 'detail.tab', collection, title: 'Extra', target: viewOf(tab.name) });
    await makeSlot(request, owned, { slot: 'list.toolbar', collection, target: action('Toolbar') });
    await signIn(page);
    await page.goto(recordUrl(collection, record));
    await page.getByRole('button', { name: 'More actions' }).click();
    await expect(page.getByRole('menuitem').filter({ hasText: /First|Second/ })).toHaveText(['First', 'Second']);
    await page.keyboard.press('Escape');
    await page.getByRole('tab', { name: 'Extra' }).click();
    await expect(page).toHaveURL(/[?&]tab=/);
    await page.goto(shellPath(`/app/o/${collection}`));
    await expect(page.getByRole('link', { name: 'Toolbar' })).toBeVisible();
  });

  test('shell slots render and load no setup code', async ({ page, request }) => {
    await makeSlot(request, owned, { slot: 'shell.header', target: action('Header item') });
    const urls: string[] = [];
    page.on('request', req => urls.push(new URL(req.url()).pathname));
    await signIn(page, true);
    await page.goto(shellPath('/app'));
    await expect(page.getByRole('link', { name: 'Header item' })).toBeVisible();
    expect(urls.filter(url => url.includes('/ui/setup/'))).toEqual([]);
  });

  test('an open page follows an assignment change', forSlice('p2/33'), async ({ page, request }) => {
    const { collection, record } = await makeRecord(request, owned);
    const view = await makeView(request, owned, recordPage(collection));
    await signIn(page);
    await page.goto(recordUrl(collection, record));
    await expect(page.getByTestId('field-values')).toBeVisible();
    await markDocument(page);
    await makeSlot(request, owned, { slot: 'detail.page', collection, target: viewOf(view.name) });
    await expect(page.getByRole('heading', { name: 'Arranged' })).toBeVisible({ timeout: 5000 });
    await expectNoReload(page);
  });

  test('the same write twice changes nothing', async ({ request }) => {
    const { collection } = await makeRecord(request, owned);
    const view = await makeView(request, owned, recordPage(collection));
    const slot = await makeSlot(request, owned, { slot: 'detail.page', collection, target: viewOf(view.name) });
    const before = await api(request, 'GET', `/api/ui-slot-assignments/${slot.id}`);
    expect((await update(request, 'ui-slot-assignments', slot.id, { sortOrder: attributes(before.body).sortOrder })).status).toBe(200);
    const after = await api(request, 'GET', `/api/ui-slot-assignments/${slot.id}`);
    expect(after.headers.etag).toBe(before.headers.etag);
  });
});
