/** Draft P2/34: a record page is a view, and slot assignments place it. No mocked replies. */
import { memberToken, removeOwnSetting } from '../support/config';
import { forSlice } from '../support/slices';
import { api, attributes, definition, expect, required, resource, signIn, test, type Json } from '../support/runtime';
import { encodeKey } from '../../support/tree-key';
import { Owned, expectFieldError, expectViewDiagnostic, expectNoReload, grantMemberRead, key, makeRecord, makeSlot, makeView, manifest, markDocument, profileName, rowsOf, shellPath, update, write } from '../support/routing';

const node = (id: string, type: string, props: Json = {}, slots: Json = {}): Json =>
  ({ kind: 'component', id, type, componentVersion: '1.0.0', props, slots, events: {} });
// `field` must be a field of `collection` (VIEW_FIELD_UNKNOWN): `users` has `email`, not `subject`.
const recordPage = (collection: string, heading = 'Arranged', field = 'subject'): Json => definition([node('page', 'kn.record-detail',
  { collection, id: { $route: 'id' } },
  { body: [node('main', 'kn.record-section', { title: heading, columns: 2 }, { children: [node('subject', 'kn.record-field', { field, label: 'What' })] })] })]);
const formPage = (collection: string, fields = ['subject']): Json => definition([node('form', 'kn.record-form',
  { collection, id: { $route: 'id' } },
  { sections: [node('main', 'kn.record-section', { title: 'Fill in' }, { children: fields.map(field => node(`f-${field}`, 'kn.record-control', { field })) })] })]);
const viewOf = (ref: string) => ({ kind: 'view', ref });
const button = (id: string, label: string, action: string): Json => ({ kind: 'component', id, type: 'kn.button', componentVersion: '1.0.0', props: {},
  slots: { children: [{ kind: 'text', id: `${id}Label`, value: label }] }, events: { click: [action] } });
/** A record page whose one section holds one field, shown only while the view state `show` is true. */
const ruledPage = (collection: string): Json => ({ ...definition([node('page', 'kn.record-detail',
  { collection, id: { $route: 'id' } },
  { body: [button('reveal', 'Reveal', 'reveal'),
    node('main', 'kn.record-section', { title: 'Ruled' }, { children: [{ ...node('subject', 'kn.record-field', { field: 'subject', label: 'What' }), visible: { $state: 'show' } }] })] })]),
  state: { show: { schema: { type: 'boolean' }, default: false } }, actions: { reveal: { kind: 'setState', name: 'show', value: true } } });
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
    const other = await makeView(request, owned, recordPage('users', 'Arranged', 'email'));
    const row = (values: Json) => ({ name: key(), active: true, ...values });
    expectFieldError(await write(request, 'ui-slot-assignments', row({ slot: 'detail.page', collection, target: viewOf(other.name) })), 'slotViewMismatch', 'target');
    expectFieldError(await write(request, 'ui-slot-assignments', row({ slot: 'shell.header', collection, target: action('Go') })), 'slotScope', 'collection');
    expectFieldError(await write(request, 'ui-slot-assignments', row({ slot: 'detail.tab', target: viewOf(view.name), title: 'Tab' })), 'slotScope', 'collection');
    expectFieldError(await write(request, 'ui-slot-assignments', row({ slot: 'list.toolbar', collection, target: { kind: 'component', ref: 'kn.record-detail' } })), 'slotScope', 'target');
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
    await expect(page.getByText('What', { exact: true })).toBeVisible();
    await expect(page.getByText('Acceptance subject')).toBeVisible();
  });

  // R9: "show all" opens the child's list filtered on the reference to this record, with the
  // filter shown as a removable chip; another parent's children stay out.
  test('show all opens the child list filtered to this record', async ({ page, request }) => {
    const parent = await makeRecord(request, owned);
    const other = await write(request, parent.collection, { subject: 'Other parent' }, undefined, 30_000);
    expect(other.status, 'create the other parent').toBe(201);
    const child = await makeRecord(request, owned);
    const link = await api(request, 'POST', '/api/fields', { data: { type: 'fields',
      attributes: { name: 'parent', displayName: 'Parent', fieldType: 'LOOKUP' },
      relationships: { collectionId: { data: { type: 'collections', id: child.collectionId } },
        referenceCollectionId: { data: { type: 'collections', id: parent.collectionId } } } } }, { timeout: 30_000 });
    expect(link.status, JSON.stringify(link.body)).toBe(201);
    const under = async (subject: string, of: string) => {
      const made = await api(request, 'POST', `/api/${child.collection}`, { data: { type: child.collection,
        attributes: { subject }, relationships: { parent: { data: { type: parent.collection, id: of } } } } }, { timeout: 30_000 });
      expect(made.status, JSON.stringify(made.body)).toBe(201);
    };
    for (let i = 1; i <= 6; i += 1) await under(`Mine ${i}`, parent.record);
    await under('Theirs', String(resource(other.body).id));
    const view = await makeView(request, owned, definition([node('page', 'kn.record-detail',
      { collection: parent.collection, id: { $route: 'id' } },
      { body: [node('kids', 'kn.related-list', { collection: child.collection, field: 'parent', columns: ['subject'], limit: 5, title: 'Children' })] })]));
    await makeSlot(request, owned, { slot: 'detail.page', collection: parent.collection, target: viewOf(view.name) });
    await signIn(page);
    await page.goto(recordUrl(parent.collection, parent.record));
    await expect(page.getByTestId(/^related-row-/)).toHaveCount(5);
    await page.getByTestId('related-more').click();
    await expect(page).toHaveURL((url) => url.pathname === shellPath(`/app/o/${child.collection}`)
      && JSON.parse(url.searchParams.get('filter') ?? '[]')[0]?.value === parent.record);
    const rows = page.getByTestId(/^row-\d+$/);
    await expect(rows).toHaveCount(6);
    await expect(page.getByText('Theirs', { exact: true })).toHaveCount(0);
    await expect(page.getByText('Acceptance subject', { exact: true })).toHaveCount(0);
    const chip = page.getByTestId('filter-chip-0');
    await expect(chip).toContainText(parent.record);
    await page.getByTestId('filter-chip-remove-0').click();
    await expect(rows).toHaveCount(8);
  });

  // Kn-dev spec ops/ui-portability R18 (was "a placed field the caller may not read stays hidden").
  test('a section whose fields the caller cannot read is not shown', async ({ page, request }) => {
    const fixture = await makeRecord(request, owned);
    const { collection, record } = fixture;
    await grantMemberRead(request, owned, fixture);
    const fls = await api(request, 'POST', '/api/profile-field-permissions', { data: { type: 'profile-field-permissions', attributes: { visibility: 'HIDDEN' },
      relationships: { profileId: { data: { type: 'profiles', id: required('MEMBER_PROFILE') } }, fieldId: { data: { type: 'fields', id: fixture.fieldId } } } } });
    expect(fls.status, JSON.stringify(fls.body)).toBe(201);
    owned.add('profile-field-permissions', String(resource(fls.body).id));
    await expect.poll(async () => {
      const read = await api(request, 'GET', `/api/${collection}/${record}`, undefined, { token: required('MEMBER_TOKEN') });
      return read.status === 200 && !('subject' in attributes(read.body));
    }, { message: 'the member reads the record without subject', timeout: 15_000 }).toBe(true);
    const view = await makeView(request, owned, recordPage(collection));
    await makeSlot(request, owned, { slot: 'detail.page', collection, target: viewOf(view.name) });
    await signIn(page, true);
    await page.goto(recordUrl(collection, record));
    await expect(page.getByRole('heading', { name: 'Arranged' })).toHaveCount(0);
    await expect(page.getByText('Acceptance subject')).toHaveCount(0);
  });

  // Kn-dev spec ops/ui-portability R18: the section's content is decided from the view's data.
  test('a section appears when its field\'s rule becomes true', async ({ page, request }) => {
    const { collection, record } = await makeRecord(request, owned);
    const view = await makeView(request, owned, ruledPage(collection));
    await makeSlot(request, owned, { slot: 'detail.page', collection, target: viewOf(view.name) });
    await signIn(page);
    await page.goto(recordUrl(collection, record));
    const reveal = page.getByRole('button', { name: 'Reveal', exact: true });
    await expect(reveal).toBeVisible();
    await expect(page.getByRole('heading', { name: 'Ruled' })).toHaveCount(0);
    await reveal.click();
    await expect(page.getByRole('heading', { name: 'Ruled' })).toBeVisible();
    await expect(page.getByText('Acceptance subject')).toBeVisible();
  });

  // Kn-dev spec ops/ui-portability R20: the collapse is the user's setting `ui.layout.collapsed`.
  test('section collapse follows the user to a new browser context', async ({ browser, page, request }) => {
    const fixture = await makeRecord(request, owned);
    const { collection, record } = fixture;
    await grantMemberRead(request, owned, fixture);
    const view = await makeView(request, owned, recordPage(collection));
    await makeSlot(request, owned, { slot: 'detail.page', collection, target: viewOf(view.name) });
    const other = await browser.newContext();
    try {
      await signIn(page, true);
      await page.goto(recordUrl(collection, record));
      await expect(page.getByText('Acceptance subject')).toBeVisible();
      const saved = page.waitForResponse(reply => new URL(reply.url()).pathname.includes('/api/me/setting-values') && reply.request().method() !== 'GET' && reply.ok());
      await page.getByRole('button', { name: 'Collapse Arranged' }).click();
      await saved;
      await expect(page.getByText('Acceptance subject')).not.toBeVisible();
      const next = await other.newPage();
      await signIn(next, true);
      await next.goto(recordUrl(collection, record));
      await expect(next.getByRole('button', { name: 'Expand Arranged' })).toHaveAttribute('aria-expanded', 'false');
      await expect(next.getByText('Acceptance subject')).not.toBeVisible();
    } finally {
      await other.close();
      await removeOwnSetting(request, 'ui.layout.collapsed', memberToken());
    }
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
    // The saved value shows in the field and, as the record's title, in the header's highlights.
    await expect(page.getByText('Edited in a view').first()).toBeVisible();
  });

  // R5a: only the server knows a value is taken, so the refusal comes after the save.
  test('a refused save focuses its field and opens the section around it', async ({ page, request }) => {
    const { collection, collectionId } = await makeRecord(request, owned);
    for (const [name, unique] of [['notes', false], ['code', true]] as const) {
      const field = await api(request, 'POST', '/api/fields', { data: { type: 'fields',
        attributes: { name, displayName: name, fieldType: 'STRING', uniqueConstraint: unique },
        relationships: { collectionId: { data: { type: 'collections', id: collectionId } } } } }, { timeout: 30_000 });
      expect(field.status, JSON.stringify(field.body)).toBe(201);
    }
    expect((await write(request, collection, { subject: 'First', code: 'taken' })).status).toBe(201);
    const control = (field: string) => node(`f-${field}`, 'kn.record-control', { field });
    const view = await makeView(request, owned, definition([node('form', 'kn.record-form', { collection, id: { $route: 'id' } }, { sections: [
      node('main', 'kn.record-section', { title: 'Main' }, { children: [control('subject')] }),
      node('more', 'kn.record-section', { title: 'More', collapsed: true }, { children: [control('notes'), control('code')] }),
    ] })]));
    await makeSlot(request, owned, { slot: 'form.page', collection, target: viewOf(view.name) });
    await signIn(page);
    // A short window: the form is longer than its scroll box.
    await page.setViewportSize({ width: 1000, height: 420 });
    await page.goto(shellPath(`/app/o/${collection}/new`));
    await page.getByTestId('field-subject').fill('Second');
    await page.getByRole('button', { name: 'Expand More' }).click();
    const code = page.getByTestId('field-code');
    await code.fill('taken');
    await page.getByRole('button', { name: 'Collapse More' }).click();
    await expect(code).toBeHidden();
    await page.getByTestId('save-button').click();
    await expect(code).toBeFocused();
    await expect(code).toBeInViewport();
    await expect(code).toHaveAttribute('aria-invalid', 'true');
    // The summary's link comes back to it.
    await page.getByRole('button', { name: 'Collapse More' }).click();
    await page.getByRole('alert').getByRole('link').first().click();
    await expect(code).toBeFocused();
  });

  test('a lost view falls back to the default page', async ({ page, request }) => {
    const fixture = await makeRecord(request, owned);
    const { collection, record } = fixture;
    await grantMemberRead(request, owned, fixture);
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
    // `profile` holds the profile's natural key, its name (spec p2/34 R14); the env gives ids.
    const own = await makeSlot(request, owned, { slot: 'detail.page', collection, profile: await profileName(request, required('MEMBER_PROFILE')), target: viewOf(mine.name) });
    const hidden = await makeSlot(request, owned, { slot: 'detail.page', collection, profile: await profileName(request, required('OTHER_PROFILE')), target: viewOf(other.name) });
    const rows = rowsOf(await manifest(request, required('MEMBER_TOKEN')), 'ui-slot-assignments');
    const pages = rows.filter(row => row.slot === 'detail.page' && row.collection === collection);
    expect(pages.map(row => row.name)).toEqual([own.name]);
    expect(JSON.stringify(rows)).not.toContain(hidden.name);
    expect(JSON.stringify(rows)).not.toContain(other.name);
  });

  test('setup screens take only setup slots', async ({ page, request }) => {
    const app = await makeView(request, owned, recordPage('users', 'App arrangement', 'email'));
    const setup = await makeView(request, owned, recordPage('users', 'Setup arrangement', 'email'), { area: 'setup' });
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
    // R26 is apply by natural key (p2/31). A record PATCH always moves `updatedAt` (p1/08 C6), so the
    // second write is the exported files applied again: a `merge` of the view and the assignment.
    const before = await api(request, 'GET', `/api/ui-slot-assignments/${slot.id}`);
    const exported = await api(request, 'POST', '/api/admin/config/exports', { data: { type: 'config-exports', attributes: {} } }, { timeout: 30_000 });
    expect(exported.status, 'export the tree').toBe(200);
    const paths = [`ui-views/k~${encodeKey(view.name)}.json`, `ui-slot-assignments/k~${encodeKey(slot.name)}.json`];
    // A plan file is `{ path, content }` alone (spec p2/31): the export's other members are refused.
    const files = (attributes(exported.body).files as Json[]).filter(file => paths.includes(String(file.path)))
      .map(file => ({ path: String(file.path), content: String(file.content) }));
    expect(files.map(file => file.path).sort()).toEqual([...paths].sort());
    const planned = await api(request, 'POST', '/api/admin/config/plans',
      { data: { type: 'config-plans', attributes: { environment: 'default', mode: 'merge', files } } }, { timeout: 30_000 });
    expect(planned.status, JSON.stringify(planned.body)).toBe(200);
    expect(attributes(planned.body).empty, 'the plan is empty').toBe(true);
    const applied = await api(request, 'POST', '/api/admin/config/applies', { data: { type: 'config-applies', attributes: {
      environment: 'default', mode: 'merge', files, planDigest: attributes(planned.body).digest,
      touchesAdministrators: attributes(planned.body).touchesAdministrators === true, allowDestructive: false } } }, { timeout: 30_000 });
    expect(applied.status, JSON.stringify(applied.body)).toBe(200);
    expect(applied.body.meta).toMatchObject({ outcome: 'no-changes' });
    const after = await api(request, 'GET', `/api/ui-slot-assignments/${slot.id}`);
    expect(after.headers.etag).toBe(before.headers.etag);
  });
});

/** A record page with sections that show by the record's own values (spec p8/24 R7, R11-R13). */
const when = (rule: string, id: string, title: string, children: Json[]): Json =>
  ({ ...node(id, 'kn.record-section', { title }, { children }), visibleWhen: rule });
const fieldNode = (name: string) => node(`field-${name}`, 'kn.record-field', { field: name, label: name });
const detailPage = (collection: string, body: Json[]): Json => definition([node('page', 'kn.record-detail',
  { collection, id: { $route: 'id' } }, { body })]);

test.describe('P8.24 conditional record blocks', forSlice('p8/24'), () => {
  let owned: Owned;
  test.beforeEach(({ request }) => { owned = new Owned(request); });
  test.afterEach(async () => { await owned.drop(); });

  /** `makeRecord` plus a STRING field `status`, set to `open` on the record. */
  async function ticket(request: Parameters<typeof makeRecord>[0]) {
    const made = await makeRecord(request, owned);
    const added = await api(request, 'POST', '/api/fields', { data: { type: 'fields',
      attributes: { name: 'status', displayName: 'Status', fieldType: 'STRING' },
      relationships: { collectionId: { data: { type: 'collections', id: made.collectionId } } } } }, { timeout: 30_000 });
    expect(added.status, JSON.stringify(added.body)).toBe(201);
    expect((await update(request, made.collection, made.record, { status: 'open' })).status).toBe(200);
    return { ...made, statusId: String(resource(added.body).id) };
  }

  async function place(request: Parameters<typeof makeRecord>[0], collection: string, body: Json[], sources: Json = {}) {
    const view = await makeView(request, owned, { ...detailPage(collection, body), sources });
    await makeSlot(request, owned, { slot: 'detail.page', collection, target: viewOf(view.name) });
  }

  test('a hidden related list and stat send no request', async ({ page, request }) => {
    const parent = await ticket(request);
    const child = await makeRecord(request, owned);
    const link = await api(request, 'POST', '/api/fields', { data: { type: 'fields',
      attributes: { name: 'parent', displayName: 'Parent', fieldType: 'LOOKUP' },
      relationships: { collectionId: { data: { type: 'collections', id: child.collectionId } },
        referenceCollectionId: { data: { type: 'collections', id: parent.collectionId } } } } }, { timeout: 30_000 });
    expect(link.status, JSON.stringify(link.body)).toBe(201);
    await place(request, parent.collection, [
      when("status == 'closed'", 'closed', 'Closed work', [
        node('kids', 'kn.related-list', { collection: child.collection, field: 'parent', columns: ['subject'], limit: 5, title: 'Kids' }),
        node('count', 'kn.stat', { label: 'Kids counted', value: { $source: 'count', path: ['data', 'attributes', 'total'] } }),
      ]),
      when("status == 'open'", 'open', 'Open work', [fieldNode('subject')]),
    ], { count: { kind: 'aggregate', collection: child.collection } });
    const asked: string[] = [];
    page.on('request', sent => {
      if (new URL(sent.url()).pathname.includes(`/api/${child.collection}`)) asked.push(sent.url());
    });
    await signIn(page);
    await page.goto(recordUrl(parent.collection, parent.record));
    await expect(page.getByRole('heading', { name: 'Open work' })).toBeVisible();
    await expect(page.getByRole('heading', { name: 'Closed work' })).toHaveCount(0);
    expect(asked).toEqual([]);
  });

  test('a conditional section follows inline edit and a record action', async ({ page, request }) => {
    const { collection, record } = await ticket(request);
    const made = await write(request, 'ui-record-actions', { name: `tenant.${key().slice('tenant.'.length)}`, collection,
      label: 'Close it', kind: 'update', config: { set: { status: 'closed' } }, placement: 'primary', active: true });
    expect(made.status, JSON.stringify(made.body)).toBe(201);
    owned.add('ui-record-actions', String(resource(made.body).id));
    await place(request, collection, [
      node('main', 'kn.record-section', { title: 'Main' }, { children: [fieldNode('status')] }),
      when("status == 'closed'", 'closed', 'Closed work', [fieldNode('subject')]),
    ]);
    await signIn(page);
    await page.goto(recordUrl(collection, record));
    const closed = page.getByRole('heading', { name: 'Closed work' });
    await expect(page.getByTestId('record-detail')).toBeVisible();
    await expect(closed).toHaveCount(0);
    await markDocument(page);
    await page.getByRole('button', { name: 'Edit status' }).click();
    await page.getByLabel('status').fill('closed');
    await page.keyboard.press('Enter');
    await expect(closed).toBeVisible();
    await page.getByRole('button', { name: 'Edit status' }).click();
    await page.getByLabel('status').fill('open');
    await page.keyboard.press('Enter');
    await expect(closed).toHaveCount(0);
    await page.getByRole('button', { name: 'Close it' }).click();
    await expect(closed).toBeVisible();
    await expectNoReload(page);
  });

  test('a condition on a field the caller cannot read hides the block and shows nothing', async ({ page, request }) => {
    const fixture = await ticket(request);
    const { collection, record } = fixture;
    await grantMemberRead(request, owned, fixture);
    const fls = await api(request, 'POST', '/api/profile-field-permissions', { data: { type: 'profile-field-permissions', attributes: { visibility: 'HIDDEN' },
      relationships: { profileId: { data: { type: 'profiles', id: required('MEMBER_PROFILE') } }, fieldId: { data: { type: 'fields', id: fixture.statusId } } } } });
    expect(fls.status, JSON.stringify(fls.body)).toBe(201);
    owned.add('profile-field-permissions', String(resource(fls.body).id));
    await expect.poll(async () => {
      const read = await api(request, 'GET', `/api/${collection}/${record}`, undefined, { token: required('MEMBER_TOKEN') });
      return read.status === 200 && !('status' in attributes(read.body));
    }, { message: 'the member reads the record without status', timeout: 15_000 }).toBe(true);
    await place(request, collection, [
      when("status != 'closed'", 'open', 'Open work', [fieldNode('subject')]),
      node('main', 'kn.record-section', { title: 'Always' }, { children: [] }),
    ]);
    await signIn(page, true);
    await page.goto(recordUrl(collection, record));
    await expect(page.getByTestId('record-detail')).toBeVisible();
    await expect(page.getByRole('heading', { name: 'Open work' })).toHaveCount(0);
    await expect(page.getByText('Acceptance subject')).toHaveCount(0);
  });
});

test.describe('P8.38 slot assignments keep to their area', forSlice('p8/38'), () => {
  let owned: Owned;
  test.beforeEach(({ request }) => { owned = new Owned(request); });
  test.afterEach(async () => { await owned.drop(); });

  test('assigning an app page leaves the setup screen alone', async ({ page, request }) => {
    const setup = await makeView(request, owned, recordPage('users', 'Setup arrangement', 'email'), { area: 'setup' });
    const kept = await makeSlot(request, owned, { slot: 'detail.page', area: 'setup', collection: 'users', target: viewOf(setup.name) });
    const app = await makeView(request, owned, recordPage('users', 'App arrangement', 'email'));
    const rows = async () => {
      const reply = await api(request, 'GET', '/api/ui-slot-assignments?filter[collection][eq]=users&filter[slot][eq]=detail.page');
      return (reply.body.data as { id: string }[]).map(row => ({ id: row.id, values: attributes({ data: row }) }));
    };
    const before = await api(request, 'GET', `/api/ui-slot-assignments/${kept.id}`);
    const others = (await rows()).map(row => row.id);
    owned.undo(async () => {
      for (const row of (await rows()).filter(item => !others.includes(item.id))) {
        expect((await api(request, 'DELETE', `/api/ui-slot-assignments/${row.id}`)).status).toBe(204);
      }
    });
    await signIn(page);
    await page.goto(shellPath(`/views/${encodeURIComponent(app.name)}/edit`));
    await page.getByTestId('builder-usage').click();
    await page.getByRole('button', { name: 'Assign', exact: true }).click();
    await expect(page.getByTestId('builder-usage')).toHaveText('Shown to everyone');
    const added = (await rows()).filter(row => !others.includes(row.id));
    expect(added.map(row => row.values)).toEqual([expect.objectContaining({ area: 'app', target: viewOf(app.name) })]);
    const after = await api(request, 'GET', `/api/ui-slot-assignments/${kept.id}`);
    expect(after.headers.etag).toBe(before.headers.etag);
    const users = await api(request, 'GET', '/api/users?page[size]=1');
    await page.goto(shellPath(`/users/${(users.body.data as { id: string }[])[0].id}`));
    await expect(page.getByRole('heading', { name: 'Setup arrangement' })).toBeVisible();
    await expect(page.getByRole('heading', { name: 'App arrangement' })).toHaveCount(0);
  });

  test('the old slot assignments link opens collections', async ({ page }) => {
    await signIn(page);
    await page.goto(shellPath('/slot-assignments'));
    await expect(page).toHaveURL(url => url.pathname === shellPath('/collections'));
    await expect(page.getByRole('heading', { name: 'Collections', level: 1 })).toBeVisible();
    await page.goto(shellPath('/setup'));
    await expect(page.getByTestId('setup-item-core.collections')).toBeVisible();
    await expect(page.getByRole('link', { name: /Slot assignments/ })).toHaveCount(0);
  });

  test('a shell slot is edited in the config editor', async ({ page, request }) => {
    const slot = await makeSlot(request, owned, { slot: 'shell.header', target: action('Header item'), sortOrder: 7 });
    await signIn(page);
    await page.goto(shellPath('/config/ui-slot-assignments'));
    await page.getByRole('link', { name: slot.name, exact: true }).click();
    await page.getByRole('spinbutton', { name: /^sortOrder/ }).fill('3');
    await page.getByRole('button', { name: 'Save' }).click();
    await expect.poll(async () => attributes((await api(request, 'GET', `/api/ui-slot-assignments/${slot.id}`)).body).sortOrder).toBe(3);
  });
});
