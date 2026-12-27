/**
 * The default record page (kn-dev spec ops/ui-ledger R22–R24): a collection with no record page of
 * its own gets its status beside the title, its key fields under it, a stage path, a tab per related
 * list with its count, and a side column that wraps under the main column on a phone.
 * Environment: see ../support/ui.ts.
 */
import type { APIRequestContext, Page } from '@playwright/test';
import { api, type Collection, type DataFactory, expect, isRecord, requireSlices, test, uniqueName } from '../support/ui';
import { RecordDetailPage } from '../support/pages';

// A configured related list restricts deletion of its child collection (p8/23 R2).
let configuredDeals: string[];

/** A collection with a stage picklist, an opted-in key field and a related list. */
async function dealWithTasks(
  data: DataFactory,
  request: APIRequestContext,
): Promise<{ deal: Collection; tasks: Collection; id: string }> {
  const access = { recordAccess: { canRead: true, canCreate: true, canEdit: true } };
  const deal = await data.defineCollection(
    {
      displayField: 'title',
      fields: [
        { name: 'title', displayName: 'Title', type: 'STRING', required: true },
        { name: 'amount', displayName: 'Amount', type: 'INTEGER' },
        {
          name: 'stage',
          displayName: 'Stage',
          type: 'PICKLIST',
          picklist: {
            stage: true,
            values: [
              { value: 'open', label: 'Qualifying', tone: 'info' },
              { value: 'won', label: 'Won', tone: 'success' },
            ],
          },
        },
      ],
    },
    access,
  );
  const tasks = await data.defineCollection(
    {
      displayField: 'title',
      fields: [
        { name: 'title', displayName: 'Title', type: 'STRING', required: true },
        { name: 'deal', displayName: 'Deal', type: 'LOOKUP', referenceTarget: deal.name },
      ],
    },
    access,
  );
  configuredDeals.push(deal.id);
  const configured = await api(request, 'PATCH', `/api/collections/${deal.id}`, {
    data: { type: 'collections', id: deal.id, attributes: {
      keyFields: ['amount'],
      relatedLists: [{ collection: tasks.name, field: 'deal', label: tasks.displayName }],
    } },
  });
  expect(configured.status, configured.text.slice(0, 300)).toBe(200);
  await expect.poll(async () => {
    const reply = await api(request, 'GET', `/api/collection-definitions/${deal.name}`);
    return reply.status === 200 && isRecord(reply.body.data) ? reply.body.data.attributes : null;
  }, { timeout: 20_000 }).toMatchObject({
    keyFields: ['amount'],
    relatedLists: [{ collection: tasks.name, field: 'deal' }],
  });
  const made = await api(request, 'POST', `/api/${deal.name}`, {
    data: { type: deal.name, attributes: { title: uniqueName('Deal'), amount: 1250, stage: 'open' } },
  });
  expect(made.status, made.text.slice(0, 300)).toBe(201);
  const id = String((made.body.data as { id: string }).id);
  for (const title of ['Call', 'Send quote']) {
    const task = await api(request, 'POST', `/api/${tasks.name}`, {
      data: { type: tasks.name, attributes: { title }, relationships: { deal: { data: { type: deal.name, id } } } },
    });
    expect(task.status, task.text.slice(0, 300)).toBe(201);
  }
  return { deal, tasks, id };
}

async function openRecord(page: Page, collection: string, id: string): Promise<void> {
  await new RecordDetailPage(page).goto(collection, id);
  await expect(page.getByTestId('record-header')).toBeVisible();
}

test.describe('Ledger record page (ops/ui-ledger R22–R24)', () => {
  requireSlices('07');
  test.beforeEach(() => { configuredDeals = []; });
  test.afterEach(async ({ request }) => {
    for (const id of configuredDeals) {
      const cleared = await api(request, 'PATCH', `/api/collections/${id}`, {
        data: { type: 'collections', id, attributes: { relatedLists: [] } },
      });
      expect(cleared.status, 'clear the related list before deleting its child').toBe(200);
    }
  });

  test('default record page shows status and highlights', async ({ page, request, data }) => {
    const { deal, tasks, id } = await dealWithTasks(data, request);
    await openRecord(page, deal.name, id);

    // R22: the stage field's badge beside the title (outside the h1), with its tone; the key fields under it.
    const status = page.getByTestId('record-header-status');
    await expect(status).toContainText('Qualifying');
    await expect(status.locator('[data-tone="info"]').first()).toBeVisible();
    await expect(page.getByRole('heading', { level: 1 })).not.toContainText('Qualifying');
    const highlights = page.getByTestId('record-header-highlights');
    await expect(highlights.getByRole('term').filter({ hasText: /^Amount$/ })).toBeVisible();
    await expect(highlights).toContainText('1,250');

    // R23 and p8/23 R4–R5: one tab for each opted-in list, with its count shown once.
    await expect(page.getByTestId('kn-stage-path')).toBeVisible();
    await expect(page.getByTestId('field-values')).toBeVisible();
    const tabs = page.getByTestId('record-tabs');
    const related = tabs.getByRole('tab').filter({ hasText: tasks.displayName });
    await expect(related).toContainText('2');
    const rail = page.getByTestId('record-rail');
    await expect(rail.getByTestId('kn-stat').filter({ hasText: tasks.displayName })).toHaveCount(0);
    await expect(rail.getByTestId('record-field-createdAt')).toBeVisible();
    // Record info sits in the side column only: the Details list leaves the audit fields out.
    await expect(page.getByTestId('field-values')).not.toContainText(/^Created at/);
    await related.click();
    await expect(page.getByRole('tabpanel')).toContainText('Send quote');
  });

  test('side column wraps on a phone', async ({ page, request, data }) => {
    const { deal, id } = await dealWithTasks(data, request);
    await page.setViewportSize({ width: 375, height: 812 });
    await openRecord(page, deal.name, id);
    const main = await page.getByTestId('record-tabs').boundingBox();
    const rail = await page.getByTestId('record-rail').boundingBox();
    expect(main, 'the main column').not.toBeNull();
    expect(rail, 'the side column').not.toBeNull();
    // R24: below 960 px the side column sits under the main column, the full width.
    expect((rail?.y ?? 0) >= (main?.y ?? 0) + (main?.height ?? 0) - 1).toBe(true);
    expect(rail?.width ?? 0).toBeGreaterThan((main?.width ?? 0) - 2);
    // Nothing on the record page sticks at phone width.
    const stuck = await page
      .getByTestId('record-detail')
      .evaluate((root) =>
        [root, ...Array.from(root.querySelectorAll('*'))].filter((element) =>
          ['sticky', 'fixed'].includes(getComputedStyle(element).position),
        ).length,
      );
    expect(stuck).toBe(0);
    await page.setViewportSize({ width: 1280, height: 900 });
    const wideMain = await page.getByTestId('record-tabs').boundingBox();
    const wideRail = await page.getByTestId('record-rail').boundingBox();
    // From 960 px it sits beside the main column.
    expect((wideRail?.x ?? 0) > (wideMain?.x ?? 0) + (wideMain?.width ?? 0) - 1).toBe(true);
  });
});
