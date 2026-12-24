/** Draft P8.30 `kn.record-pager` (specs/p8/30-record-queue-pager.md, R4-R8, R14-R17). No mocked replies. */
import type { APIRequestContext, Page } from '@playwright/test';
import { forSlice } from '../support/slices';
import { definition, expect, path, resource, signIn, test, type Json } from '../support/runtime';
import { Owned, key, makeRecord, makeView, update, write } from '../support/routing';
import { makeRows } from '../support/selection';

const node = (id: string, type: string, props: Json, slots: Json = {}): Json => ({
  kind: 'component', id, type, componentVersion: '1.0.0', props, slots, events: {} });
const picked = (): Json => ({ schema: { type: ['string', 'null'], maxLength: 64 }, default: null });

/** A queue of the records whose `subject` is not `Done`, by subject, beside the chosen one and its pager. */
function queueView(collection: string, detail: Json): Json {
  return {
    ...definition([
      node('split', 'kn.split-view', { selectionState: 'picked' }, {
        primary: [node('list', 'kn.record-list', { collection, selectState: 'picked', defaultSort: 'subject',
          fixedFilters: [{ field: 'subject', op: 'neq', value: 'Done' }],
          routes: { list: 'core.app.records', detail: 'core.app.record' } })],
        detail: [node('pager', 'kn.record-pager', { selectionState: 'picked' }), detail],
      }),
    ]),
    state: { picked: picked() },
  };
}

/** Records `Row 00`…`Row 02`, the one `makeRecord` made renamed out of the queue. */
async function queue(request: APIRequestContext, owned: Owned) {
  const fixture = await makeRecord(request, owned);
  const renamed = await update(request, fixture.collection, fixture.record, { subject: 'Done' });
  expect(renamed.status, JSON.stringify(renamed.body)).toBe(200);
  return { ...fixture, rows: await makeRows(request, fixture.collection, 3) };
}

const position = (page: Page) => page.getByTestId('kn-record-pager-position');
const next = (page: Page) => page.getByTestId('kn-record-pager-next');

test.describe('P8.30 record queue pager', forSlice('p8/30'), () => {
  let owned: Owned;
  test.beforeEach(({ request }) => { owned = new Owned(request); });
  test.afterEach(async () => { await owned.drop(); });

  // R4-R6, R15, R16: the record an action takes out of the list leaves the queue, and Next shows the one that moved up.
  test('mark one done, it leaves the queue, Next shows the one that moved up', async ({ page, request }) => {
    const fixture = await queue(request, owned);
    const action = await write(request, 'ui-record-actions', {
      name: `tenant.${key().slice('tenant.'.length)}`, collection: fixture.collection, label: 'Mark done', kind: 'update',
      config: { set: { subject: 'Done' } }, placement: 'primary', active: true } as Json);
    expect(action.status, JSON.stringify(action.body)).toBe(201);
    owned.add('ui-record-actions', String(resource(action.body).id));
    const detail = node('record', 'kn.record-detail', { collection: fixture.collection, id: { $state: 'picked' } });
    const view = await makeView(request, owned, queueView(fixture.collection, detail));
    await signIn(page);
    await page.setViewportSize({ width: 1280, height: 800 });
    await page.goto(path(view.name));
    await page.getByText('Row 00').click();
    await expect(position(page)).toHaveText('1 of 3');
    await next(page).press('j');
    await expect(position(page)).toHaveText('2 of 3');
    await page.getByRole('button', { name: 'Mark done' }).click();
    await expect(position(page)).toHaveText('— of 2');
    await next(page).click();
    await expect(position(page)).toHaveText('2 of 2');
    await expect(page.getByTestId('kn-split-view-detail')).toContainText('Row 02');
  });

  // R14: a step over unsaved input asks; Keep leaves the record and the edit, Discard steps.
  test('keep leaves the edit', async ({ page, request }) => {
    const fixture = await queue(request, owned);
    const form = node('edit', 'kn.record-form', { collection: fixture.collection, id: { $state: 'picked' } });
    const view = await makeView(request, owned, queueView(fixture.collection, form));
    await signIn(page);
    await page.setViewportSize({ width: 1280, height: 800 });
    await page.goto(path(view.name));
    await page.getByText('Row 00').click();
    const field = page.getByTestId('kn-split-view-detail').getByLabel('Subject');
    await expect(field).toHaveValue('Row 00');
    await field.fill('Changed');
    // `j` while typing is text, not a step.
    await field.press('j');
    await expect(field).toHaveValue('Changedj');
    await expect(position(page)).toHaveText('1 of 3');
    await next(page).click();
    await page.getByRole('dialog', { name: 'Discard unsaved changes?' }).getByRole('button', { name: 'Keep editing' }).click();
    await expect(field).toHaveValue('Changedj');
    await expect(position(page)).toHaveText('1 of 3');
    await next(page).click();
    await page.getByRole('dialog', { name: 'Discard unsaved changes?' }).getByRole('button', { name: 'Discard' }).click();
    await expect(position(page)).toHaveText('2 of 3');
    await expect(field).toHaveValue('Row 01');
  });

  // R17: compact steps in the detail pane with no history entry; Back returns to the list on the last row.
  test('compact: step in the detail pane, Back to the list', async ({ page, request }) => {
    const fixture = await queue(request, owned);
    const detail = node('record', 'kn.record-detail', { collection: fixture.collection, id: { $state: 'picked' } });
    const view = await makeView(request, owned, queueView(fixture.collection, detail));
    await signIn(page);
    await page.setViewportSize({ width: 390, height: 800 });
    await page.goto(path(view.name));
    await page.getByText('Row 00').click();
    await expect(position(page)).toHaveText('1 of 3');
    const entries = await page.evaluate(() => window.history.length);
    await next(page).click();
    await expect(position(page)).toHaveText('2 of 3');
    expect(await page.evaluate(() => window.history.length)).toBe(entries);
    await page.getByTestId('kn-split-view-back').click();
    await expect(page.getByTestId('kn-split-view-detail')).toHaveCount(0);
    await expect(page.locator(`[data-record-key="${fixture.rows[1]}"]`).locator('button, a').first()).toBeFocused();
  });
});
