/**
 * P8.40 the field binder (specs/p8/40-field-binder.md R14, R27, R28, R30-R34): what it offers, what a
 * record page drops, and what each setup editor stores. No mocked replies.
 *
 * Fixture (per case): `child` with `subject`, `note`, `owner` -> `parent` (`subject`, `city`) and
 * `other` -> `third` (`subject`); one record of `child` points at both, a second at neither.
 */
import type { APIRequestContext, Locator, Page } from '@playwright/test';
import { forSlice } from '../support/slices';
import { api, attributes, definition, expect, object, required, resource, signIn, test, type Json } from '../support/runtime';
import { Owned, displaySubject, grantMemberRead, key, makeRecord, makeSlot, makeView, segment, shellPath, write } from '../support/routing';

const SCHEMA_WRITE_MS = 30_000;
const node = (id: string, type: string, props: Json, slots: Json = {}): Json => ({
  kind: 'component', id, type, componentVersion: '1.0.0', props, slots, events: {} });
/** A record page of `collection` whose header is `kn.record-header` with `props`. */
const headerPage = (collection: string, props: Json): Json => definition([node('page', 'kn.record-detail',
  { collection, id: { $route: 'id' } }, { header: [node('head', 'kn.record-header', props)] })]);
const recordUrl = (collection: string, id: string) => shellPath(`/app/o/${collection}/${id}`);

type Collection = Awaited<ReturnType<typeof makeRecord>>;

async function field(request: APIRequestContext, on: Collection, name: string, displayName: string, target?: Collection): Promise<string> {
  const made = await api(request, 'POST', '/api/fields', { data: { type: 'fields',
    attributes: { name, displayName, fieldType: target === undefined ? 'STRING' : 'LOOKUP' },
    relationships: { collectionId: { data: { type: 'collections', id: on.collectionId } },
      ...(target === undefined ? {} : { referenceCollectionId: { data: { type: 'collections', id: target.collectionId } } }) } } },
  { timeout: SCHEMA_WRITE_MS });
  expect(made.status, JSON.stringify(made.body)).toBe(201);
  return String(resource(made.body).id);
}
async function record(request: APIRequestContext, collection: string, values: Json, relationships: Json = {}): Promise<string> {
  const made = await api(request, 'POST', `/api/${collection}`, { data: { type: collection, attributes: values, relationships } }, { timeout: SCHEMA_WRITE_MS });
  expect(made.status, JSON.stringify(made.body)).toBe(201);
  return String(resource(made.body).id);
}

async function family(request: APIRequestContext, owned: Owned) {
  const parent = await makeRecord(request, owned);
  const third = await makeRecord(request, owned);
  const child = await makeRecord(request, owned);
  for (const one of [parent, third, child]) await displaySubject(request, one);
  const cityField = await field(request, parent, 'city', 'City');
  const noteField = await field(request, child, 'note', 'Note');
  await field(request, child, 'owner', 'Owner', parent);
  await field(request, child, 'other', 'Other', third);
  const ownerId = await record(request, parent.collection, { subject: 'Alpha person', city: 'Lisbon' });
  const linked = await record(request, child.collection, { subject: 'Linked child', note: 'open' }, {
    owner: { data: { type: parent.collection, id: ownerId } },
    other: { data: { type: third.collection, id: third.record } } });
  const empty = await record(request, child.collection, { subject: 'Lone child', note: 'open' });
  return { parent, third, child, cityField, noteField, ownerId, linked, empty };
}

const asMember = () => ({ token: required('MEMBER_TOKEN') });

/** Hides a field from `profile`, and waits until the member reads `row` without it. */
async function hide(request: APIRequestContext, owned: Owned, profile: string, fieldId: string, name: string, row: string): Promise<void> {
  const hidden = await api(request, 'POST', '/api/profile-field-permissions', { data: { type: 'profile-field-permissions', attributes: { visibility: 'HIDDEN' },
    relationships: { profileId: { data: { type: 'profiles', id: profile } }, fieldId: { data: { type: 'fields', id: fieldId } } } } });
  expect(hidden.status, JSON.stringify(hidden.body)).toBe(201);
  owned.add('profile-field-permissions', String(resource(hidden.body).id));
  await expect.poll(async () => {
    const read = await api(request, 'GET', row, undefined, asMember());
    return read.status === 200 && !(name in attributes(read.body));
  }, { message: `the member reads ${row} without ${name}`, timeout: 15_000 }).toBe(true);
}

/**
 * Moves the browser member to a new profile that may open setup and holds no data permission: the
 * admin reads all data, so only such an author can meet a hidden field in a setup editor. Built-in
 * profiles cannot lose a permission. The cleanup moves the member back first.
 */
async function memberAsAuthor(request: APIRequestContext, owned: Owned): Promise<string> {
  const made = await write(request, 'profiles', { name: `Setup author ${key()}`, description: 'kn-dev acceptance p8/40' });
  expect(made.status, JSON.stringify(made.body)).toBe(201);
  const profile = owned.add('profiles', String(resource(made.body).id));
  for (const permissionName of ['API_ACCESS', 'VIEW_SETUP', 'CUSTOMIZE_APPLICATION']) {
    const granted = await api(request, 'POST', '/api/profile-system-permissions', { data: { type: 'profile-system-permissions',
      attributes: { permissionName }, relationships: { profileId: { data: { type: 'profiles', id: profile } } } } });
    expect(granted.status, JSON.stringify(granted.body)).toBe(201);
  }
  const related = async (name: string): Promise<string> => {
    const me = await api(request, 'GET', '/api/me', undefined, asMember());
    const relations = me.status === 200 ? resource(me.body).relationships : undefined;
    const one = object(relations) ? relations[name] : undefined;
    return object(one) && object(one.data) ? String(one.data.id) : '';
  };
  const user = await related('user'), before = await related('profile');
  expect(user).not.toBe('');
  expect(before).not.toBe('');
  const move = async (to: string) => {
    const moved = await api(request, 'PATCH', `/api/users/${user}`, { data: { type: 'users', id: user, attributes: {},
      relationships: { profileId: { data: { type: 'profiles', id: to } } } } });
    expect(moved.status, JSON.stringify(moved.body)).toBe(200);
    await expect.poll(() => related('profile'), { message: 'the member has the profile', timeout: 15_000 }).toBe(to);
  };
  owned.undo(() => move(before));
  await move(profile);
  return profile;
}

/** Opens the builder on `name` with the header block selected; returns its inspector. A `503` load is a converging core: loaded again. */
async function openHeader(page: Page, name: string): Promise<Locator> {
  const stage = page.getByTestId('builder-stage');
  await expect(async () => {
    await page.goto(shellPath(`/views/${encodeURIComponent(name)}/edit`));
    await expect(stage).toBeVisible({ timeout: 10_000 });
  }).toPass({ timeout: 45_000 });
  const outline = page.getByRole('button', { name: 'Outline', exact: true });
  await expect(async () => {
    if ((await outline.getAttribute('aria-expanded')) !== 'true') await outline.click();
    await expect(outline).toHaveAttribute('aria-expanded', 'true', { timeout: 1_000 });
  }).toPass();
  await page.getByTestId('builder-node-head').click();
  return page.getByTestId('builder-inspector');
}

const list = (within: Locator, label: string | RegExp) => within.getByRole('group', { name: label, exact: true });
const row = (page: Page, path: string) => page.getByTestId(`field-binder-row-${path}`);
/** Picks `path` in the open tree, opening each relationship on the way. */
async function pick(page: Page, path: string): Promise<void> {
  const names = path.split('.');
  for (let hop = 1; hop < names.length; hop += 1) await page.getByTestId(`field-binder-toggle-${names.slice(0, hop).join('.')}`).click();
  await row(page, path).click();
  await expect(page.getByTestId('field-binder-tree')).toHaveCount(0);
}
/** Runs `act` and returns the row's attributes as the API stores them after its write. */
async function saved(page: Page, request: APIRequestContext, collection: string, id: string, act: () => Promise<void>): Promise<Json> {
  const wrote = page.waitForResponse(reply => reply.request().method() === 'PATCH' && new URL(reply.url()).pathname.endsWith(`/api/${collection}/${id}`));
  await act();
  const reply = await wrote;
  expect(reply.status(), await reply.text()).toBe(200);
  return attributes((await api(request, 'GET', `/api/${collection}/${id}`)).body);
}
async function made(request: APIRequestContext, owned: Owned, collection: string, values: Json, relationships: Json = {}): Promise<string> {
  return owned.add(collection, await record(request, collection, values, relationships));
}

test.describe('P8.40 field binder', forSlice('p8/40'), () => {
  let owned: Owned;
  test.beforeEach(({ request }) => { owned = new Owned(request); });
  test.afterEach(async () => { await owned.drop(); });

  // R14: the tree, a search and a typed path all leave out what the author may not read, and say nothing about it.
  test('a hidden field and an unreadable collection are not offered', async ({ browser, page, request }) => {
    const { child, parent, cityField, noteField, linked, ownerId } = await family(request, owned);
    const view = await makeView(request, owned, headerPage(child.collection, { metaFields: ['subject'] }));

    // The admin reads everything: each row is there, so its absence below is the access.
    await signIn(page);
    await list(await openHeader(page, view.name), 'Meta fields').getByTestId('field-binder-add').click();
    await expect(row(page, 'note')).toBeVisible();
    await page.getByTestId('field-binder-toggle-owner').click();
    await expect(row(page, 'owner.city')).toBeVisible();
    await page.getByTestId('field-binder-toggle-other').click();
    await expect(row(page, 'other.subject')).toBeVisible();

    const profile = await memberAsAuthor(request, owned);
    await grantMemberRead(request, owned, child);
    await grantMemberRead(request, owned, parent);
    await hide(request, owned, profile, noteField, 'note', `/api/${child.collection}/${linked}`);
    await hide(request, owned, profile, cityField, 'city', `/api/${parent.collection}/${ownerId}`);

    const context = await browser.newContext();
    try {
      const mine = await context.newPage();
      await signIn(mine, true);
      await list(await openHeader(mine, view.name), 'Meta fields').getByTestId('field-binder-add').click();
      const tree = mine.getByTestId('field-binder-tree');
      await expect(row(mine, 'subject')).toBeVisible();
      await expect(row(mine, 'note')).toHaveCount(0);
      await mine.getByTestId('field-binder-toggle-owner').click();
      await expect(row(mine, 'owner.subject')).toBeVisible();
      await expect(row(mine, 'owner.city')).toHaveCount(0);
      // The reference itself is the child's own field; the collection behind it does not open.
      await expect(row(mine, 'other')).toBeVisible();
      await expect(mine.getByTestId('field-binder-toggle-other')).toHaveCount(0);
      await expect(tree).not.toContainText('Note');
      await expect(tree).not.toContainText('City');

      const search = mine.getByTestId('field-binder-search');
      // `subject` is a field of all three collections: the readable two answer, the third does not.
      await search.fill('subject');
      await expect(row(mine, 'owner.subject')).toBeVisible();
      await expect(row(mine, 'other.subject')).toHaveCount(0);
      for (const hidden of ['note', 'city', 'owner.city', 'other.subject']) {
        await search.fill(hidden);
        await expect(mine.getByTestId('field-binder-matches')).not.toHaveText('');
        await expect(tree.getByRole('treeitem'), `nothing answers ${hidden}`).toHaveCount(0);
      }
    } finally {
      await context.close();
    }
  });

  // R27, R28: the page draws the entry or nothing; the three reasons look the same.
  test('empty, unreadable and hidden sources all drop the entry', async ({ page, request }) => {
    const { child, parent, cityField, linked, empty, ownerId } = await family(request, owned);
    await grantMemberRead(request, owned, child);
    const view = await makeView(request, owned, headerPage(child.collection, {
      highlightFields: ['owner.city'],
      metaFields: ['note', 'owner.city', { formula: 'UPPER(owner.city)', label: 'Place' }],
    }));
    await makeSlot(request, owned, { slot: 'detail.page', collection: child.collection, target: { kind: 'view', ref: view.name } });
    const header = page.getByTestId('record-header');
    const meta = header.getByRole('listitem');
    const shown = async (id: string) => {
      await page.goto(recordUrl(child.collection, id));
      await expect(meta).toHaveText(['open', 'Lisbon', 'LISBON']);
      await expect(page.getByTestId('record-header-highlights')).toContainText('Lisbon');
    };
    const dropped = async (id: string) => {
      await page.goto(recordUrl(child.collection, id));
      await expect(header).toBeVisible();
      await expect(meta).toHaveText(['open']);
      await expect(page.getByTestId('record-header-highlights')).toHaveCount(0);
      await expect(header).not.toContainText(/lisbon/i);
    };

    await signIn(page, true);
    // The member may not read the owner's collection.
    await dropped(linked);
    // It may now: the related and the calculated value show, and a record with no owner drops both.
    await grantMemberRead(request, owned, parent);
    await shown(linked);
    await dropped(empty);
    // The owner's city is hidden from it.
    await hide(request, owned, required('MEMBER_PROFILE'), cityField, 'city', `/api/${parent.collection}/${ownerId}`);
    await dropped(linked);
  });

  // R30: picked in the inspector, stored as a path, published, and drawn on the record's page.
  test('the builder puts Account › Region in the header and publishes', async ({ page, request }) => {
    const { child, linked } = await family(request, owned);
    const view = await makeView(request, owned, headerPage(child.collection, { metaFields: ['note'] }), { published: false });
    await signIn(page);
    const metaFields = list(await openHeader(page, view.name), 'Meta fields');
    await metaFields.getByTestId('field-binder-add').click();
    await pick(page, 'owner.city');
    await expect(metaFields.getByTestId('field-binder-chip-1')).toContainText('Owner › City');

    const stored = await saved(page, request, 'ui-views', view.id, () => page.getByTestId('builder-publish').click());
    expect(stored.published).toBe(true);
    const [detail] = (stored.definition as { nodes: { slots: { header: { props: Json }[] } }[] }).nodes;
    expect(detail.slots.header[0].props.metaFields).toEqual(['note', 'owner.city']);

    await makeSlot(request, owned, { slot: 'detail.page', collection: child.collection, target: { kind: 'view', ref: view.name } });
    await page.goto(recordUrl(child.collection, linked));
    await expect(page.getByTestId('record-header').getByRole('listitem')).toHaveText(['open', 'Lisbon']);
  });

  // R31-R34: each editor's binder writes what the server stores, read back through the API.
  test('list view, validation rule, document template and record trigger save what was picked', async ({ page, request }) => {
    const { child } = await family(request, owned);
    const ofChild = { collectionId: { data: { type: 'collections', id: child.collectionId } } };
    await signIn(page);

    await test.step('list view: columns, group and filter', async () => {
      const id = await made(request, owned, 'list-views', { name: segment(), displayName: 'Acceptance view', columns: ['subject'] }, ofChild);
      await page.goto(shellPath(`/config/list-views/${id}`));
      const form = page.getByTestId('config-form');
      const columns = list(form, /^columns$/i);
      await columns.getByTestId('field-binder-add').click();
      await pick(page, 'note');
      await expect(columns.getByTestId('field-binder-chip-1')).toContainText('Note');
      await form.getByRole('button', { name: /^group ?by, /i }).click();
      await pick(page, 'note');
      await form.getByTestId('filter-add').click();
      const filter = form.getByTestId('filter-row-0');
      await filter.getByTestId('filter-field-0').click();
      await pick(page, 'note');
      await filter.getByLabel('Operator').selectOption('eq');
      await filter.getByLabel('Value').fill('open');
      const stored = await saved(page, request, 'list-views', id, () => form.getByTestId('save-button').click());
      expect(stored).toMatchObject({ columns: ['subject', 'note'], groupBy: 'note', filters: [{ field: 'note', op: 'eq', value: 'open' }] });
    });

    await test.step('validation rule: a related field in the condition, and the error field', async () => {
      await page.goto(shellPath(`/collections/${child.collectionId}`));
      await page.getByRole('tab', { name: /validation rules/i }).click();
      await page.getByTestId('add-rule-button').click();
      const dialog = page.getByTestId('rule-dialog');
      await dialog.getByLabel(/^name/i).fill('not-nowhere');
      await dialog.getByLabel(/error message/i).fill('The owner has no city');
      await dialog.getByTestId('formula-insert-field').click();
      await pick(page, 'owner.city');
      const expression = dialog.getByTestId('formula-expression');
      await expect(expression).toHaveValue('owner.city');
      await expression.press('End');
      await expression.pressSequentially(" = 'Nowhere'");
      await dialog.getByRole('button', { name: /^error field, /i }).click();
      await pick(page, 'note');
      const wrote = page.waitForResponse(reply => reply.request().method() === 'POST' && new URL(reply.url()).pathname.endsWith('/api/validation-rules'));
      await dialog.getByTestId('rule-dialog-submit').click();
      const reply = await wrote;
      expect(reply.status(), await reply.text()).toBe(201);
      const id = owned.add('validation-rules', String(resource((await reply.json()) as Json).id));
      expect(attributes((await api(request, 'GET', `/api/validation-rules/${id}`)).body))
        .toMatchObject({ errorConditionFormula: "owner.city = 'Nowhere'", errorField: 'note' });
    });

    await test.step('document template: a field through a reference', async () => {
      const id = await made(request, owned, 'document-templates', {
        key: segment(), label: 'Acceptance document', collection: child.collection, active: false,
        body: [{ type: 'paragraph', content: [{ type: 'field', path: 'subject' }] }] });
      await page.goto(shellPath(`/document-templates/${id}`));
      const block = page.getByTestId('document-editor-block').and(page.locator('[data-pointer="/body/0"]'));
      await block.getByRole('button').first().click();
      const chip = page.getByTestId('document-editor-inspector').getByTestId('document-editor-field-path-chip');
      await expect(chip).toContainText('Subject');
      await chip.click();
      await pick(page, 'owner.city');
      await expect(chip).toContainText('Owner › City');
      const stored = await saved(page, request, 'document-templates', id, () => page.getByTestId('document-editor-save').click());
      expect(stored.body).toMatchObject([{ type: 'paragraph', content: [{ type: 'field', path: 'owner.city' }] }]);
    });

    await test.step('record trigger: the watched fields and the condition', async () => {
      const id = await made(request, owned, 'flows', { name: segment(), displayName: 'Acceptance flow', active: false,
        trigger: { type: 'record', config: { collection: child.collection, changeTypes: ['UPDATED'] } },
        definition: { startAt: 'Done', states: { Done: { type: 'succeed' } } } });
      await page.goto(shellPath(`/flows/${id}`));
      await page.getByTestId('flow-designer-tab-settings').click();
      const settings = page.getByTestId('flow-settings');
      const watched = list(settings, /^fields$/i);
      await watched.getByTestId('field-binder-add').click();
      await pick(page, 'note');
      await expect(watched.getByTestId('field-binder-chip-0')).toContainText('Note');
      await settings.getByTestId('formula-insert-field').click();
      await pick(page, 'note');
      const condition = settings.getByTestId('formula-expression');
      await expect(condition).toHaveValue('note');
      await condition.press('End');
      await condition.pressSequentially(" = 'open'");
      const stored = await saved(page, request, 'flows', id, () => page.getByTestId('flow-designer-save').click());
      expect(stored.trigger).toEqual({ type: 'record',
        config: { collection: child.collection, changeTypes: ['UPDATED'], fields: ['note'], condition: "note = 'open'" } });
    });
  });
});
