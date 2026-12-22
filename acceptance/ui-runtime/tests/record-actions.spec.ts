/** Draft P8.23 record actions are data (specs/p8/23-record-page-work-surface.md, R11-R19). No mocked replies. */
import { forSlice } from '../support/slices';
import { api, attributes, expect, required, resource, signIn, test, type Json } from '../support/runtime';
import { enableComposer, entryRows } from '../support/entries';
import { createCollection, dropCollection } from '../support/config';
import { Owned, expectFieldError, key, makeRecord, manifest, profileName, rowsOf, shellPath, update, write } from '../support/routing';

const recordUrl = (collection: string, id: string) => shellPath(`/app/o/${collection}/${id}`);
/** One `ui-record-actions` row: an `update` of `subject` unless `values` say otherwise. */
const actionRow = (collection: string, label: string, values: Json = {}): Json => ({
  name: `tenant.${key().slice('tenant.'.length)}`, collection, label, kind: 'update', config: { set: { subject: label } }, placement: 'menu', active: true, ...values });
async function makeAction(request: Parameters<typeof write>[0], owned: Owned, row: Json): Promise<string> {
  const made = await write(request, 'ui-record-actions', row);
  expect(made.status, JSON.stringify(made.body)).toBe(201);
  return owned.add('ui-record-actions', String(resource(made.body).id));
}

test.describe('P8.23 record actions', forSlice('p8/23'), () => {
  let owned: Owned;
  test.beforeEach(({ request }) => { owned = new Owned(request); });
  test.afterEach(async () => { await owned.drop(); });

  // R13, R14: a token names a field of the collection; a `visibleWhen` compiles against it.
  test('a save is refused for an unknown token field or a visibleWhen that does not compile', async ({ request }) => {
    const { collection } = await makeRecord(request, owned);
    const unknown = await write(request, 'ui-record-actions', actionRow(collection, 'Bad token', { config: { set: { subject: { $record: 'nothing' } } } }));
    expectFieldError(unknown, 'recordActionFieldUnknown', 'config');
    const when = await write(request, 'ui-record-actions', actionRow(collection, 'Bad when', { visibleWhen: 'nothing = 1' }));
    expectFieldError(when, 'recordActionWhenInvalid', 'visibleWhen');
  });

  // R15, R17: the manifest carries only the rows that apply to this caller, in order.
  test('the manifest lists active rows of the caller\'s profile, ordered by sortOrder then name', async ({ request }) => {
    const { collection } = await makeRecord(request, owned);
    const own = await profileName(request, required('MEMBER_PROFILE'));
    const other = await profileName(request, required('OTHER_PROFILE'));
    const second = actionRow(collection, 'Second', { sortOrder: 2 });
    const first = actionRow(collection, 'First', { sortOrder: 1, profile: own });
    const inactive = actionRow(collection, 'Inactive', { active: false });
    const foreign = actionRow(collection, 'Foreign', { profile: other });
    for (const row of [second, first, inactive, foreign]) await makeAction(request, owned, row);
    const mine = rowsOf(await manifest(request, required('MEMBER_TOKEN')), 'ui-record-actions').filter(row => row.collection === collection);
    expect(mine.map(row => row.name)).toEqual([first.name, second.name]);
    // Not part of what a client needs: the profile and the flag stay on the server.
    expect(JSON.stringify(mine)).not.toContain(String(foreign.name));
  });

  // R12 `update`, R16, R18: a primary action is a header button; a press changes the record and the page reads it again.
  test('a primary update action changes the record and the page shows it', async ({ page, request }) => {
    const { collection, record } = await makeRecord(request, owned);
    await makeAction(request, owned, actionRow(collection, 'Mark covered', { placement: 'primary', config: { set: { subject: 'Covered' } } }));
    await signIn(page);
    await page.goto(recordUrl(collection, record));
    const button = page.getByRole('button', { name: 'Mark covered' });
    await expect(button).toBeVisible();
    await button.click();
    await expect(page.getByTestId('field-values')).toContainText('Covered');
    const read = await api(request, 'GET', `/api/${collection}/${record}`);
    expect(attributes(read.body).subject).toBe('Covered');
  });

  // R14: a formula that is false hides the action, so a button cannot show on a record it does not fit.
  test('visibleWhen hides the action on a record it does not fit', async ({ page, request }) => {
    const { collection, record } = await makeRecord(request, owned);
    await makeAction(request, owned, actionRow(collection, 'Only when covered', { placement: 'primary', visibleWhen: 'subject = "Covered"' }));
    await signIn(page);
    await page.goto(recordUrl(collection, record));
    await expect(page.getByTestId('record-detail')).toBeVisible();
    await expect(page.getByRole('button', { name: 'Only when covered' })).toHaveCount(0);
    expect((await update(request, collection, record, { subject: 'Covered' })).status).toBe(200);
    await page.reload();
    await expect(page.getByRole('button', { name: 'Only when covered' })).toBeVisible();
  });

  // R15: a gate that does not hold hides the action (here an unknown flow and a route the manifest lacks).
  test('gates: an action whose flow is not launchable or whose route is unlisted is not drawn', async ({ page, request }) => {
    const { collection, record } = await makeRecord(request, owned);
    await makeAction(request, owned, actionRow(collection, 'Run missing flow', { placement: 'primary', kind: 'flow', config: { flow: 'tenant.acc-no-such-flow' } }));
    await makeAction(request, owned, actionRow(collection, 'Go nowhere', { placement: 'primary', kind: 'route', config: { route: 'acc.no-such-route', params: {} } }));
    await signIn(page);
    await page.goto(recordUrl(collection, record));
    await expect(page.getByTestId('record-detail')).toBeVisible();
    await expect(page.getByRole('button', { name: 'Run missing flow' })).toHaveCount(0);
    await expect(page.getByRole('button', { name: 'Go nowhere' })).toHaveCount(0);
  });

  // R16, R21: primary actions are header buttons (three at most), the rest are in More actions, Delete last.
  test('primary and menu order', async ({ page, request }) => {
    const { collection, record } = await makeRecord(request, owned);
    for (const [index, label] of ['One', 'Two', 'Three', 'Four'].entries()) {
      await makeAction(request, owned, actionRow(collection, `Primary ${label}`, { placement: 'primary', sortOrder: index }));
    }
    await makeAction(request, owned, actionRow(collection, 'In the menu', { placement: 'menu', sortOrder: 9 }));
    await signIn(page);
    await page.goto(recordUrl(collection, record));
    const buttons = page.getByTestId('record-header-action');
    await expect(buttons).toHaveCount(3);
    await expect(buttons.nth(0)).toHaveText('Primary One');
    await page.getByRole('button', { name: 'More actions' }).click();
    const items = page.getByRole('menuitem');
    // The fourth primary overflows into the menu after the code actions and before Delete.
    await expect(items.filter({ hasText: 'Primary Four' })).toHaveCount(1);
    await expect(items.filter({ hasText: 'In the menu' })).toHaveCount(1);
    await expect(items.last()).toHaveText(/Delete/);
  });

  // R18: `confirm` asks first; declining changes nothing.
  test('a confirmation is asked before the write; declining writes nothing', async ({ page, request }) => {
    const { collection, record } = await makeRecord(request, owned);
    await makeAction(request, owned, actionRow(collection, 'Close it', { placement: 'primary', confirm: { message: 'Close this record?' } }));
    await signIn(page);
    await page.goto(recordUrl(collection, record));
    await page.getByRole('button', { name: 'Close it' }).click();
    await expect(page.getByText('Close this record?')).toBeVisible();
    await page.getByTestId('record-action-cancel').click();
    expect(attributes((await api(request, 'GET', `/api/${collection}/${record}`)).body).subject).toBe('Acceptance subject');
    await page.getByRole('button', { name: 'Close it' }).click();
    await page.getByTestId('record-action-confirm').click();
    await expect(page.getByTestId('field-values')).toContainText('Close it');
  });
});

// Kn-dev spec p8/25 R27.
test.describe('P8.25 the log-activity record action', forSlice('p8/25'), () => {
  let owned: Owned;
  test.beforeEach(({ request }) => { owned = new Owned(request); });
  test.afterEach(async () => { await owned.drop(); });

  test('log-activity', async ({ page, request }) => {
    const fixture = await makeRecord(request, owned);
    await enableComposer(request, fixture.collectionId, ['note', 'task']);
    await makeAction(request, owned, actionRow(fixture.collection, 'Plan a call', { kind: 'log-activity', placement: 'primary',
      config: { entryType: 'task', title: 'Call them back', dueInDays: 1, assignee: '$caller' } }));
    await signIn(page);
    await page.goto(recordUrl(fixture.collection, fixture.record));
    await page.getByRole('button', { name: 'Plan a call' }).click();
    await expect(page.getByTestId('record-activity').getByText('Call them back')).toBeVisible();
    const rows = await entryRows(request, fixture);
    expect(rows.map((row) => row.attributes)).toMatchObject([{ entryType: 'task', title: 'Call them back', status: 'open' }]);
    expect(rows[0]?.attributes.dueDate).toMatch(/^\d{4}-\d{2}-\d{2}$/);
  });
});

// Kn-dev spec p8/28 R15-R16: create related opens a drawer on the page; saving closes it and the related list updates.
test.describe('P8.28 create related in a drawer', forSlice('p8/28'), () => {
  let owned: Owned;
  test.beforeEach(({ request }) => { owned = new Owned(request); });
  test.afterEach(async () => { await owned.drop(); });

  test('create related stays on the page and the list updates', async ({ page, request }) => {
    const parent = await makeRecord(request, owned);
    const child = await createCollection(request, [{ name: 'title', type: 'STRING', required: true },
      { name: 'parent', type: 'LOOKUP', referenceCollectionId: parent.collectionId }]);
    try {
      await enableRelatedList(request, parent.collectionId, child.name);
      await makeAction(request, owned, actionRow(parent.collection, 'Add child', { kind: 'create-related', placement: 'primary',
        config: { collection: child.name, field: 'parent', values: { title: 'From the parent' } } }));
      await signIn(page);
      await page.goto(recordUrl(parent.collection, parent.record));
      const before = page.url();
      await page.getByRole('button', { name: 'Add child' }).click();
      const drawer = page.getByRole('dialog', { name: 'Add child' });
      await expect(drawer).toBeVisible();
      await expect(drawer.getByLabel('Title')).toHaveValue('From the parent');
      expect(new URL(page.url()).searchParams.get('panel')).toMatch(/^action:/);
      await drawer.getByLabel('Title').fill('Child one');
      await drawer.getByTestId('save-button').click();
      await expect(page.getByRole('dialog')).toHaveCount(0);
      // Nothing navigated: the page is the parent's, and its related list shows the new row.
      expect(new URL(page.url()).pathname).toBe(new URL(before).pathname);
      await expect(page.getByText('Child one')).toBeVisible();
    } finally {
      await dropCollection(request, child);
    }
  });
});

/** Opts the parent collection into a related list of the child's `parent` lookup (p8/23). */
async function enableRelatedList(request: Parameters<typeof write>[0], collectionId: string, child: string): Promise<void> {
  const reply = await api(request, 'PATCH', `/api/collections/${collectionId}`,
    { data: { type: 'collections', id: collectionId, attributes: { relatedLists: [{ collection: child, field: 'parent' }] } } }, { timeout: 30_000 });
  expect(reply.status, JSON.stringify(reply.body)).toBe(200);
}
