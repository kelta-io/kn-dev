/**
 * P8.33 view templates (specs/p8/33-page-templates.md, R10, R12-R18): New view and a collection's
 * Record page step fill the two shipped templates, and the filled pages work. No mocked replies.
 */
import type { APIRequestContext, Page } from '@playwright/test';
import { forSlice } from '../support/slices';
import { reset } from '../support/admin';
import { api, attributes, expect, resource, signIn, test, type Json } from '../support/runtime';
import { Owned, key, makeRecord, makeSlot, shellPath, update } from '../support/routing';

const QUEUE = 'core.templates.work-queue';
const SUMMARY = 'core.templates.record-summary';

/** One row by name, its id and attributes. */
async function named(request: APIRequestContext, type: string, name: string): Promise<{ id: string; attributes: Json }> {
  const reply = await api(request, 'GET', `/api/${type}?filter[name][eq]=${encodeURIComponent(name)}`);
  expect(reply.status).toBe(200);
  const [row] = reply.body.data as { id: string; attributes: Json }[];
  expect(row, `${type} ${name}`).toBeDefined();
  return row as { id: string; attributes: Json };
}

/** New view from `template` over `collection`, left unpublished; answers the view's name. */
async function newView(page: Page, request: APIRequestContext, owned: Owned, template: string, collection: string) {
  const name = key();
  await page.goto(shellPath('/views/new'));
  await page.getByTestId(`template-${template}`).check();
  await page.getByTestId('view-new-collection').selectOption(collection);
  await page.getByLabel('Display name').fill('From a template');
  await page.getByLabel(/^Name\b/).fill(name);
  await page.getByRole('button', { name: 'Create' }).click();
  await expect(page).toHaveURL(new RegExp(`${name.replaceAll('.', '\\.')}/edit$`));
  const row = await named(request, 'ui-views', name);
  owned.add('ui-views', row.id);
  return { name, ...row };
}

async function publish(request: APIRequestContext, id: string) {
  const reply = await update(request, 'ui-views', id, { published: true });
  expect(reply.status, JSON.stringify(reply.body)).toBe(200);
}

/** The name the Record page step gives a collection's view: the config-item grammar has no `_`. */
const recordPageName = (collection: string) => `tenant.record-page.${collection.replaceAll('_', '-')}`;
const viewPath = (name: string) => shellPath(`/app/views/${encodeURIComponent(name)}`);

test.describe('P8.33 view templates', forSlice('p8/33'), () => {
  let owned: Owned;
  test.beforeEach(({ request }) => { owned = new Owned(request); });
  test.afterEach(async () => { await owned.drop(); });

  // R10, R17, R18: a collection with one field, no stage field and no related list.
  test('both templates save for a one-field collection', async ({ page, request }) => {
    const { collection, collectionId } = await makeRecord(request, owned);
    await signIn(page);
    const queue = await newView(page, request, owned, QUEUE, collection);
    expect(JSON.stringify(queue.attributes.definition)).not.toContain('$fill');
    await page.goto(shellPath(`/collections/${collectionId}/record-page`));
    await page.getByTestId(`template-${SUMMARY}`).check();
    await page.getByRole('button', { name: 'Create record page' }).click();
    await expect(page).toHaveURL(/record-page\..*\/edit$/);
    const summary = await named(request, 'ui-views', recordPageName(collection));
    owned.add('ui-views', summary.id);
    expect(JSON.stringify(summary.attributes.definition)).not.toContain('$fill');
  });

  // R12, R14, R17.
  test('new view from the work queue: pick, omissions, publish, open, select a row', async ({ page, request }) => {
    const { collection } = await makeRecord(request, owned);
    await signIn(page);
    await page.goto(shellPath('/views/new'));
    await page.getByTestId(`template-${QUEUE}`).check();
    await page.getByTestId('view-new-collection').selectOption(collection);
    await expect(page.getByTestId('template-omissions')).toBeVisible();
    const view = await newView(page, request, owned, QUEUE, collection);
    await publish(request, view.id);
    await page.goto(viewPath(view.name));
    await page.getByText('Acceptance subject').click();
    await expect(page.getByTestId('kn-split-view-detail')).toContainText('Acceptance subject');
  });

  // R13, R14, R18.
  test('record page from the summary template, assigned and drawn; a second start makes no second view', async ({
    page,
    request,
  }) => {
    const { collection, collectionId, record } = await makeRecord(request, owned);
    await signIn(page);
    const step = shellPath(`/collections/${collectionId}/record-page`);
    await page.goto(step);
    await expect(page.getByTestId('template-builtin')).toBeChecked();
    await page.getByTestId(`template-${SUMMARY}`).check();
    await page.getByRole('button', { name: 'Create record page' }).click();
    const name = recordPageName(collection);
    await expect(page).toHaveURL(new RegExp(`${name.replaceAll('.', '\\.')}/edit$`));
    const view = await named(request, 'ui-views', name);
    owned.add('ui-views', view.id);
    await publish(request, view.id);
    await makeSlot(request, owned, { slot: 'detail.page', collection, target: { kind: 'view', ref: name } });
    await page.goto(shellPath(`/app/o/${collection}/${record}`));
    await expect(page.getByTestId('record-detail')).toContainText('Acceptance subject');
    await page.goto(step);
    await expect(page).toHaveURL(new RegExp(`${name.replaceAll('.', '\\.')}/edit$`));
    const all = await api(request, 'GET', `/api/ui-views?filter[name][contains]=${encodeURIComponent(name)}`);
    expect((all.body.data as unknown[]).length).toBe(1);
  });

  // R15, R16.
  test('editing a template leaves the filled view alone; reset restores the shipped row', async ({ page, request }) => {
    const { collection } = await makeRecord(request, owned);
    await signIn(page);
    const view = await newView(page, request, owned, QUEUE, collection);
    const template = await named(request, 'ui-view-templates', QUEUE);
    try {
      const edited = await update(request, 'ui-view-templates', template.id, { label: 'Edited queue', sortOrder: 90 });
      expect(edited.status, JSON.stringify(edited.body)).toBe(200);
      const after = attributes((await api(request, 'GET', `/api/ui-views/${view.id}`)).body);
      expect(after.definition).toEqual(view.attributes.definition);
    } finally {
      expect((await reset(request, { configType: 'ui-view-templates', key: QUEUE })).status).toBe(201);
    }
    const restored = resource((await api(request, 'GET', `/api/ui-view-templates/${template.id}`)).body);
    expect(restored.attributes).toMatchObject({
      label: template.attributes.label,
      sortOrder: template.attributes.sortOrder,
    });
  });

  // R17: no selection reads no record; compact shows one pane at a time.
  test('the queue reads nothing with no selection; compact shows one pane and Back', async ({ page, request }) => {
    const { collection, record } = await makeRecord(request, owned);
    await signIn(page);
    const view = await newView(page, request, owned, QUEUE, collection);
    await publish(request, view.id);
    const reads: string[] = [];
    page.on('request', (sent) => {
      if (new URL(sent.url()).pathname.endsWith(`/api/${collection}/${record}`)) reads.push(sent.url());
    });
    await page.setViewportSize({ width: 390, height: 800 });
    await page.goto(viewPath(view.name));
    await expect(page.getByText('Acceptance subject')).toBeVisible();
    await expect(page.getByTestId('kn-split-view-detail')).toHaveCount(0);
    expect(reads).toEqual([]);
    await page.getByText('Acceptance subject').click();
    await expect(page.getByTestId('kn-split-view-detail')).toContainText('Acceptance subject');
    await page.getByTestId('kn-split-view-back').click();
    await expect(page.getByTestId('kn-split-view-detail')).toHaveCount(0);
  });
});
