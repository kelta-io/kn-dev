/** Draft P8.32 nested create: a parent and its lines saved in one request (specs/p8/32-nested-create.md, R4a-R18). No mocked replies. */
import type { APIRequestContext, Page } from '@playwright/test';
import { forSlice } from '../support/slices';
import { api, attributes, definition, expect, object, path, signIn, test, type Json } from '../support/runtime';
import { Owned, makeRecord, makeView, shellPath, update } from '../support/routing';

/**
 * An order (`subject`, one record) and its lines: `parent` points at the order, `under` at a line
 * above, `subject` is required and `code` unique, so only the server can refuse a repeated code.
 * The order's `relatedLists` marks the lines for the create page.
 */
async function orderWithLines(request: APIRequestContext, owned: Owned) {
  const parent = await makeRecord(request, owned);
  const child = await makeRecord(request, owned);
  const field = async (values: Json, target?: string) => {
    const reply = await api(request, 'POST', '/api/fields', { data: { type: 'fields', attributes: values,
      relationships: { collectionId: { data: { type: 'collections', id: child.collectionId } },
        ...(target === undefined ? {} : { referenceCollectionId: { data: { type: 'collections', id: target } } }) } } },
      { timeout: 30_000 });
    expect(reply.status, JSON.stringify(reply.body)).toBe(201);
  };
  await field({ name: 'parent', displayName: 'Parent', fieldType: 'LOOKUP' }, parent.collectionId);
  await field({ name: 'under', displayName: 'Under', fieldType: 'LOOKUP' }, child.collectionId);
  await field({ name: 'code', displayName: 'Code', fieldType: 'STRING', uniqueConstraint: true });
  const marked = await api(request, 'PATCH', `/api/collections/${parent.collectionId}`, { data: { type: 'collections',
    id: parent.collectionId, attributes: { relatedLists: [{ collection: child.collection, field: 'parent', label: 'Lines',
      columns: ['subject', 'code'], onCreate: true, edit: { create: true, delete: true, parentField: 'under' } }] } } },
    { timeout: 30_000 });
  expect(marked.status, JSON.stringify(marked.body)).toBe(200);
  // The list names the child, which restricts its delete.
  owned.undo(async () => {
    const cleared = await update(request, 'collections', parent.collectionId, { relatedLists: null });
    expect(cleared.status, JSON.stringify(cleared.body)).toBe(200);
  });
  return { parent, child };
}

type Family = Awaited<ReturnType<typeof orderWithLines>>;

const createUrl = (family: Family, query = '') => shellPath(`/app/o/${family.parent.collection}/new${query}`);
const recordUrl = (collection: string, id: string) => shellPath(`/app/o/${collection}/${id}`);

/** The rows of a collection whose `subject` is `subject`, as the API serves them. */
async function bySubject(request: APIRequestContext, collection: string, subject: string): Promise<Json[]> {
  const reply = await api(request, 'GET', `/api/${collection}?filter[subject][eq]=${encodeURIComponent(subject)}`);
  expect(reply.status, JSON.stringify(reply.body)).toBe(200);
  return (reply.body.data as Json[]).filter(object);
}

const grid = (page: Page) => page.getByTestId('view-node-related-list-0');

/** Types one line: `Add` at the roots, or the open row's controls. */
async function typeLine(page: Page, row: number, subject: string, code: string) {
  const cells = grid(page).getByTestId(`related-row-${row}`);
  await cells.getByTestId('field-subject').fill(subject);
  await cells.getByTestId('field-code').fill(code);
}

/** The order's own `subject` control, not a line's. */
const orderSubject = (page: Page) => page.locator('#record-field-subject');

test.describe('P8.32 nested create', forSlice('p8/32'), () => {
  let owned: Owned;
  test.beforeEach(({ request }) => { owned = new Owned(request); });
  test.afterEach(async () => { await owned.drop(); });

  // R4a: the same marked list is editable on the saved record's page.
  test("the record page's marked list adds rows", async ({ page, request }) => {
    const family = await orderWithLines(request, owned);
    await signIn(page);
    await page.goto(recordUrl(family.parent.collection, family.parent.record));
    await page.getByRole('tab', { name: /Lines/ }).click();
    await page.getByTestId('related-add').click();
    await page.getByTestId('related-row-0').getByTestId('field-subject').fill('Added on the page');
    await page.getByTestId('related-save-0').click();
    await expect.poll(async () => (await bySubject(request, family.child.collection, 'Added on the page')).length).toBe(1);
  });

  // R4b, R4c, R18: the web create route opens the core's page, and the limit is served to the client.
  test('the default create page offers marked lists', async ({ page, request }) => {
    const family = await orderWithLines(request, owned);
    const settings = await api(request, 'GET', '/api/me/settings?filter[key][in]=atomic.max-operations');
    expect(settings.status, JSON.stringify(settings.body)).toBe(200);
    expect(JSON.stringify(settings.body)).toContain('atomic.max-operations');
    await signIn(page);
    await page.goto(createUrl(family));
    await expect(page.getByTestId('record-form')).toBeVisible();
    await expect(grid(page).getByTestId('related-add')).toBeVisible();
  });

  // R13, p8/23 R12: `returnTo` still wins over the new record's page.
  test('returnTo still returns to the parent', async ({ page, request }) => {
    const family = await orderWithLines(request, owned);
    const back = { collection: family.parent.collection, id: family.parent.record };
    await signIn(page);
    await page.goto(createUrl(family, `?returnTo=${encodeURIComponent(JSON.stringify(back))}`));
    await orderSubject(page).fill('Returns');
    await grid(page).getByTestId('related-add').click();
    await typeLine(page, 0, 'Returned line', 'R1');
    await page.getByTestId('save-button').click();
    await expect(page).toHaveURL(new RegExp(`${family.parent.record}$`));
  });

  // R11-R13: one request, the lines linked to the order and to each other.
  test('an order with nested lines saves once', async ({ page, request }) => {
    const family = await orderWithLines(request, owned);
    const writes: string[] = [];
    page.on('request', (sent) => {
      if (sent.method() === 'POST' && /\/api\//.test(sent.url())) writes.push(new URL(sent.url()).pathname);
    });
    await signIn(page);
    await page.goto(createUrl(family));
    await orderSubject(page).fill('Nested order');
    await grid(page).getByTestId('related-add').click();
    await typeLine(page, 0, 'Top line', 'N1');
    await grid(page).getByTestId('related-save-0').click();
    await grid(page).getByTestId('related-row-menu-0').click();
    await page.getByRole('menuitem', { name: 'Add under' }).click();
    await typeLine(page, 1, 'Sub line', 'N2');
    await page.getByTestId('save-button').click();
    await expect(page.getByTestId('record-detail')).toBeVisible();
    expect(writes.filter((path) => path.endsWith('/api/operations'))).toHaveLength(1);
    expect(writes.filter((path) => path.endsWith(`/api/${family.parent.collection}`) || path.endsWith(`/api/${family.child.collection}`))).toEqual([]);

    const [order] = await bySubject(request, family.parent.collection, 'Nested order');
    const [top] = await bySubject(request, family.child.collection, 'Top line');
    const [sub] = await bySubject(request, family.child.collection, 'Sub line');
    const linked = (row: Json | undefined, name: string) =>
      ((row?.relationships as Record<string, { data: { id: string } | null }> | undefined)?.[name]?.data ?? null)?.id;
    expect(linked(top, 'parent')).toBe(order?.id);
    expect(linked(sub, 'parent')).toBe(order?.id);
    expect(linked(sub, 'under')).toBe(top?.id);
  });

  // R14, R15: all or none; the server's refusal lands on the line it names.
  test('one bad line saves nothing and marks the cell', async ({ page, request }) => {
    const family = await orderWithLines(request, owned);
    await signIn(page);
    await page.goto(createUrl(family));
    await orderSubject(page).fill('Refused order');
    await grid(page).getByTestId('related-add').click();
    await typeLine(page, 0, 'First copy', 'SAME');
    await grid(page).getByTestId('related-save-0').click();
    await grid(page).getByTestId('related-add').click();
    await typeLine(page, 1, 'Second copy', 'SAME');
    await page.getByTestId('save-button').click();
    // The second line's `code` cell says why (the server's own words); the first was not refused.
    await expect(grid(page).getByTestId('related-cell-1-code').getByText(/unique|already|taken/i)).toBeVisible();
    await expect(grid(page).getByTestId('related-row-0')).toBeVisible();
    expect(await bySubject(request, family.parent.collection, 'Refused order')).toEqual([]);
    expect(await bySubject(request, family.child.collection, 'First copy')).toEqual([]);
  });

  // R16: an unknown outcome is sent again under the same key, so there is one order.
  test('retry after a dropped answer creates one order', async ({ page, request }) => {
    const family = await orderWithLines(request, owned);
    const keys: (string | undefined)[] = [];
    await signIn(page);
    await page.route('**/api/operations', async (route) => {
      keys.push(route.request().headers()['idempotency-key']);
      if (keys.length === 1) {
        // The server commits; the page never hears of it.
        await route.fetch();
        await route.abort();
        return;
      }
      await route.continue();
    });
    await page.goto(createUrl(family));
    await orderSubject(page).fill('Retried order');
    await grid(page).getByTestId('related-add').click();
    await typeLine(page, 0, 'Retried line', 'T1');
    await page.getByTestId('save-button').click();
    await expect.poll(() => keys.length).toBe(1);
    await expect(page.getByTestId('save-button')).toBeEnabled();
    await page.getByTestId('save-button').click();
    await expect(page.getByTestId('record-detail')).toBeVisible();
    expect(keys[1]).toBe(keys[0]);
    const orders = await bySubject(request, family.parent.collection, 'Retried order');
    expect(orders).toHaveLength(1);
    expect(attributes({ data: orders[0] }).subject).toBe('Retried order');
    expect(await bySubject(request, family.child.collection, 'Retried line')).toHaveLength(1);
  });
});

test.describe('P8.36 the summary of an order with lines', forSlice('p8/36'), () => {
  let owned: Owned;
  test.beforeEach(({ request }) => { owned = new Owned(request); });
  test.afterEach(async () => { await owned.drop(); });

  // R43: the card repeats the draft grid's totals, live.
  test('the summary repeats the line totals', async ({ page, request }) => {
    const parent = await makeRecord(request, owned);
    const child = await makeRecord(request, owned);
    for (const [attributes, target] of [
      [{ name: 'parent', displayName: 'Parent', fieldType: 'LOOKUP' }, parent.collectionId],
      [{ name: 'qty', displayName: 'Quantity', fieldType: 'INTEGER' }, undefined],
    ] as const) {
      const made = await api(request, 'POST', '/api/fields', { data: { type: 'fields', attributes, relationships: {
        collectionId: { data: { type: 'collections', id: child.collectionId } },
        ...(target === undefined ? {} : { referenceCollectionId: { data: { type: 'collections', id: target } } }) } } }, { timeout: 30_000 });
      expect(made.status, JSON.stringify(made.body)).toBe(201);
    }
    const component = (id: string, type: string, componentVersion: string, props: Json, slots: Json = {}): Json =>
      ({ kind: 'component', id, type, componentVersion, props, slots, events: {} });
    const view = await makeView(request, owned, definition([component('form', 'kn.record-form', '1.7.0',
      { collection: parent.collection, routes: { list: 'core.app.records', detail: 'core.app.record' }, summaryFields: ['subject'] },
      { lines: [component('lines', 'kn.related-list', '1.0.0', { collection: child.collection, field: 'parent', title: 'Lines',
        columns: ['subject', 'qty'], create: true, delete: true, totals: [{ measure: 'sum', field: 'qty' }, { measure: 'count' }] })] })]));
    await signIn(page);
    await page.goto(path(view.name));
    const card = page.getByTestId('form-summary-card');
    await orderSubject(page).fill('Summed order');
    await expect(card.getByTestId('form-summary-subject')).toContainText('Summed order');
    for (const [index, qty] of [[0, '2'], [1, '3']] as const) {
      await page.getByTestId('related-add').click();
      const line = page.getByTestId(`related-row-${index}`);
      await line.getByTestId('field-subject').fill(`Line ${index}`);
      await line.getByTestId('field-qty').fill(qty);
      await page.getByTestId(`related-save-${index}`).click();
    }
    await expect(card).toContainText('Lines');
    await expect(card).toContainText('2 rows');
    await expect(card.getByTestId('form-summary-totals')).toContainText('5');
  });
});
