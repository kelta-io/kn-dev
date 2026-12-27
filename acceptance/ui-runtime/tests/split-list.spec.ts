/**
 * P8/36 part C (specs/p8/36-workbench.md → R21–R30): the split list, rows beside the chosen record.
 *
 * Fixture (this file's own): a collection named by `title`, with a stage whose option order (open,
 * won, lost) is not alphabetical and an amount, and six records. No mocked replies.
 */
import type { APIRequestContext, Page } from '@playwright/test';
import { forSlice } from '../support/slices';
import { api, definition, expect, signIn, test, type Json } from '../support/runtime';
import {
  createCollection, createRecord, createRow, dropCollection, dropRow, jsonapi, removeOwnSetting, tenantPath, unique, type OwnedCollection,
} from '../support/config';
import { Owned, displaySubject, makeSlot, makeView } from '../support/routing';

const access = { canRead: true, canCreate: true, canEdit: true, canDelete: true };
const option = (value: string, label: string) => ({ value, label, active: true });
const fields: Json[] = [
  { name: 'title', type: 'STRING', required: true },
  { name: 'stage', type: 'PICKLIST', picklist: { values: [option('open', 'Open'), option('won', 'Won'), option('lost', 'Lost')] } },
  { name: 'amount', type: 'INTEGER' },
];
const ROWS: ReadonlyArray<readonly [string, string, number]> = [
  ['Alpha', 'open', 10], ['Beta', 'open', 20], ['Gamma', 'won', 30],
  ['Delta', 'won', 40], ['Epsilon', 'lost', 50], ['Zeta', 'lost', 60],
];

const list = (page: Page) => page.getByTestId('split-list');
const row = (page: Page, title: string) => list(page).getByRole('button', { name: new RegExp(`^${title}`) });
const pane = (page: Page) => page.getByTestId('kn-split-view-detail');
const position = (page: Page) => page.getByTestId('kn-record-pager-position');
const next = (page: Page) => page.getByTestId('kn-record-pager-next');
const param = (page: Page, name: string) => new URL(page.url()).searchParams.get(name);
const question = (page: Page) => page.getByRole('dialog', { name: 'Discard unsaved changes?' });

async function toMode(page: Page, mode: string): Promise<void> {
  await page.getByTestId('mode-switcher').click();
  await page.getByTestId(`mode-${mode}`).click();
}

test.describe('P8.36 split list', forSlice('p8/36'), () => {
  test.use({ viewport: { width: 1440, height: 900 } });
  let collection: OwnedCollection;
  let ids: Record<string, string>;
  const listPath = (query = '') => tenantPath(`/app/o/${collection.name}${query}`);

  async function seed(request: APIRequestContext): Promise<void> {
    ids = {};
    for (const [title, stage, amount] of ROWS) ids[title] = await createRecord(request, collection.name, { title, stage, amount });
  }
  test.beforeEach(async ({ request }) => {
    collection = await createCollection(request, fields, access);
    await displaySubject(request, { collectionId: collection.id, fieldId: String(collection.fields?.title) });
    await seed(request);
  });
  test.afterEach(async ({ request }) => { await dropCollection(request, collection); });

  // R21, R28: the mode is the user's own choice for the view; a selection does not follow into it.
  test('the choice is kept for the view', async ({ page, request }) => {
    const view = await createRow(request, '/api/list-views', 'list-views',
      { name: unique('split'), displayName: 'Split choice', columns: ['title', 'stage', 'amount'], mode: 'table' },
      { collectionId: { data: { type: 'collections', id: collection.id } } });
    try {
      await signIn(page);
      await page.goto(listPath(`?view=${view}&sort=amount`));
      await page.getByTestId('select-row-0').click();
      await expect(page.getByTestId('bulk-bar')).toBeVisible();
      const kept = page.waitForResponse((reply) => reply.request().method() === 'POST' && reply.url().endsWith('/api/me/setting-values'));
      await toMode(page, 'split');
      await expect(list(page)).toBeVisible();
      expect((await kept).status()).toBe(201);
      await expect(page.getByTestId('bulk-bar')).toHaveCount(0);
      await expect(page.getByRole('checkbox')).toHaveCount(0);
      await expect(page.getByTestId('kn-split-view-empty')).toBeVisible();
      await page.goto(listPath(`?view=${view}`));
      await expect(list(page)).toBeVisible();
      const read = await api(request, 'GET', `/api/list-views/${view}`);
      expect(((read.body.data as Json).attributes as Json).mode, 'the shared view is unchanged').toBe('table');
    } finally {
      await removeOwnSetting(request, 'ui.list.mode-choices');
      await dropRow(request, `/api/list-views/${view}`);
    }
  });

  // R23, R24: two lines per row; search, filter, group and pages as in Table, groups in option order.
  test('filter, group and page inside the split', async ({ page }) => {
    await signIn(page);
    await page.goto(listPath('?mode=split&group=stage&sort=amount&pageSize=10'));
    await expect(row(page, 'Alpha')).toContainText('Open');
    await expect(list(page).locator('[data-testid^="group-header-"]')).toHaveText([/Open/, /Won/, /Lost/]);
    await expect(page.getByTestId('group-header-won')).toContainText('2');
    await page.getByTestId('group-header-won').click();
    await expect(row(page, 'Gamma')).toHaveCount(0);
    await expect(row(page, 'Epsilon')).toBeVisible();
    await expect(page.getByTestId('column-chooser')).toHaveCount(0);

    const filter = encodeURIComponent(JSON.stringify([{ field: 'stage', op: 'eq', value: 'lost' }]));
    await page.goto(listPath(`?mode=split&filter=${filter}&sort=amount&pageSize=1`));
    await expect(row(page, 'Epsilon')).toBeVisible();
    await expect(row(page, 'Alpha')).toHaveCount(0);
    await page.getByTestId('pagination').getByRole('button', { name: /next/i }).click();
    await expect(row(page, 'Zeta')).toBeVisible();
    await expect(row(page, 'Epsilon')).toHaveCount(0);
  });

  // R25, R26: the record page in the pane, its own actions, its place in the list and its own page.
  test("the pane shows the record's actions and opens the full page", async ({ page }) => {
    await signIn(page);
    await page.goto(listPath('?mode=split&sort=amount'));
    const entries = await page.evaluate(() => window.history.length);
    await row(page, 'Alpha').click();
    await expect(position(page)).toHaveText('1 of 6');
    await expect(pane(page).getByTestId('record-detail')).toContainText('Alpha');
    await expect(pane(page).getByTestId('edit-button')).toBeVisible();
    await expect(row(page, 'Alpha')).toHaveAttribute('aria-pressed', 'true');
    await next(page).click();
    await expect(position(page)).toHaveText('2 of 6');
    await expect.poll(() => param(page, 'row')).toBe(ids.Beta);
    expect(param(page, 'mode'), 'the list keeps its own parameters').toBe('split');
    expect(await page.evaluate(() => window.history.length), 'a row replaces the address').toBe(entries);
    await page.getByTestId('kn-record-pager-full-page').click();
    await expect(page).toHaveURL(new RegExp(`/app/o/${collection.name}/${ids.Beta}$`));
    await page.goBack();
    await expect(position(page)).toHaveText('2 of 6');
  });

  // R25 (Craig, spec §5): the pane is the generated page; the collection's own page is one click away.
  test('a collection with its own page shows the generated one', async ({ page, request }) => {
    const owned = new Owned(request);
    try {
      const own = await makeView(request, owned, definition([{ kind: 'component', id: 'page', type: 'kn.record-detail', componentVersion: '1.0.0',
        props: { collection: collection.name, id: { $route: 'id' } }, events: {},
        slots: { body: [{ kind: 'component', id: 'main', type: 'kn.record-section', componentVersion: '1.0.0', props: { title: 'Arranged' }, events: {},
          slots: { children: [{ kind: 'component', id: 'title', type: 'kn.record-field', componentVersion: '1.0.0', props: { field: 'title' }, slots: {}, events: {} }] } }] } }]));
      await makeSlot(request, owned, { slot: 'detail.page', collection: collection.name, target: { kind: 'view', ref: own.name } });
      await signIn(page);
      await page.goto(listPath(`?mode=split&row=${ids.Gamma}`));
      await expect(pane(page).getByTestId('record-detail')).toContainText('Gamma');
      await expect(page.getByRole('heading', { name: 'Arranged' })).toHaveCount(0);
      await page.getByTestId('kn-record-pager-full-page').click();
      await expect(page.getByRole('heading', { name: 'Arranged' })).toBeVisible();
    } finally { await owned.drop(); }
  });

  // R26.
  test('a link opens the list with its record', async ({ page }) => {
    await signIn(page);
    await page.goto(listPath(`?mode=split&sort=-amount&row=${ids.Delta}`));
    await expect(pane(page).getByTestId('record-detail')).toContainText('Delta');
    await expect(row(page, 'Delta')).toHaveAttribute('aria-pressed', 'true');
    await expect(position(page)).toHaveText('3 of 6');
  });

  // R26: an id nobody can read is "not found" in the pane; the list stands.
  test('an unreadable id shows not found', async ({ page, request }) => {
    const gone = String(ids.Zeta);
    await dropRow(request, `/api/${collection.name}/${gone}`);
    await signIn(page);
    await page.goto(listPath(`?mode=split&row=${gone}`));
    await expect(pane(page).getByTestId('not-found-page')).toBeVisible();
    await expect(row(page, 'Alpha')).toBeVisible();
    await row(page, 'Alpha').click();
    await expect(pane(page).getByTestId('record-detail')).toContainText('Alpha');
  });

  // R29. Leaving an inline field saves it, so what stays unsaved is an edit that is refused.
  test('unsaved work asks before the next record and before a mode change', async ({ page }) => {
    await signIn(page);
    await page.goto(listPath(`?mode=split&sort=amount&row=${ids.Alpha}`));
    await pane(page).getByTestId('inline-field-title').first().click();
    const input = pane(page).getByRole('textbox', { name: 'title' });
    await input.fill('');
    await input.press('Enter');
    await next(page).click();
    await question(page).getByRole('button', { name: 'Keep editing' }).click();
    await expect(input).toHaveValue('');
    await expect(position(page)).toHaveText('1 of 6');
    await toMode(page, 'table');
    await question(page).getByRole('button', { name: 'Keep editing' }).click();
    await expect(list(page)).toBeVisible();
    await expect(input).toHaveValue('');
    await next(page).click();
    await question(page).getByRole('button', { name: 'Discard' }).click();
    await expect(position(page)).toHaveText('2 of 6');
    await toMode(page, 'table');
    await expect(list(page)).toHaveCount(0);
    expect(param(page, 'row'), 'the row goes with the mode').toBeNull();
  });

  // R29, p8/28 R8a: the click that leaves the field saves it; the step waits for the answer, unasked.
  test('a valid edit is saved and Next goes on', async ({ page, request }) => {
    await signIn(page);
    await page.goto(listPath(`?mode=split&sort=amount&row=${ids.Alpha}`));
    // Hold the save on its way out, so Next always meets it in flight.
    let release = (): void => {};
    const held = new Promise<void>((resolve) => { release = resolve; });
    await page.route(`**/api/${collection.name}/${ids.Alpha}`, async (route) => {
      if (route.request().method() === 'PATCH') await held;
      await route.continue();
    });
    const sent = page.waitForRequest((call) => call.method() === 'PATCH');
    const saved = page.waitForResponse((reply) => reply.request().method() === 'PATCH');
    await pane(page).getByTestId('inline-field-title').first().click();
    await pane(page).getByRole('textbox', { name: 'title' }).fill('Alpha 2');
    await next(page).click();
    await sent;
    await expect(question(page)).toHaveCount(0);
    await expect(position(page), 'the step waits').toHaveText('1 of 6');
    release();
    expect((await saved).status()).toBe(200);
    await expect(position(page)).toHaveText('2 of 6');
    await expect(pane(page).getByTestId('record-detail')).toContainText('Beta');
    await expect(question(page)).toHaveCount(0);
    await expect(row(page, 'Alpha 2')).toBeVisible();
    const read = await api(request, 'GET', `/api/${collection.name}/${ids.Alpha}`);
    expect(((read.body.data as Json).attributes as Json).title).toBe('Alpha 2');
  });

  // R30: the record a write takes out of the filter stays shown until the user moves.
  test('a record that leaves the list stays until Next', async ({ page, request }) => {
    const filter = encodeURIComponent(JSON.stringify([{ field: 'stage', op: 'eq', value: 'open' }]));
    await signIn(page);
    await page.goto(listPath(`?mode=split&filter=${filter}&sort=amount&row=${ids.Alpha}`));
    await expect(position(page)).toHaveText('1 of 2');
    const moved = await api(request, 'PATCH', `/api/${collection.name}/${ids.Alpha}`,
      jsonapi(collection.name, { stage: 'won' }, undefined, String(ids.Alpha)));
    expect(moved.status, JSON.stringify(moved.body)).toBe(200);
    await expect(row(page, 'Alpha')).toHaveCount(0, { timeout: 15_000 });
    await expect(pane(page).getByTestId('record-detail')).toContainText('Alpha');
    await expect(position(page)).toHaveText('— of 1');
    await next(page).click();
    await expect(pane(page).getByTestId('record-detail')).toContainText('Beta');
  });
});
