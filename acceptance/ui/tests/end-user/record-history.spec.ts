/**
 * P2.30 — the record page's History tab and activity timeline (spec:
 * kn-dev/specs/p2/30-record-history.md). Keeps the jobs of kn-acceptance's retired
 * `ui/tests/end-user/record-history.spec.ts`. Kelta Next only.
 * Every case is tagged `@p2-30` and skips until the stack has slice p2/30. Environment: see
 * ../../support/ui.ts.
 */
import { api, expect, requireSlices, tenantPath, test, waitForContentReady, type Collection } from '../../support/ui';
import { RecordDetailPage } from '../../support/pages';
import { forSlice } from '../../support/slices';

test.describe('Record history', forSlice('p2/30'), () => {
  requireSlices();

  async function track(request: Parameters<typeof api>[0], collection: Collection): Promise<void> {
    const reply = await api(request, 'PATCH', `/api/collections/${collection.id}`, {
      data: { type: 'collections', id: collection.id, attributes: { trackHistory: true } },
    });
    expect(reply.status).toBe(200);
  }

  async function versioned(request: Parameters<typeof api>[0], data: { createRecord: (c: Collection, a: Record<string, unknown>) => Promise<string>; patchRecord: (c: Collection, id: string, a: Record<string, unknown>) => Promise<void> }, collection: Collection): Promise<string> {
    await track(request, collection);
    const id = await data.createRecord(collection, { title: 'First' });
    await expect.poll(async () => JSON.stringify((await api(request, 'GET', `/api/${collection.name}/${id}/_history`)).body)).toContain('CREATED');
    await data.patchRecord(collection, id, { title: 'Second' });
    return id;
  }

  test('versions show newest first and open a read-only detail', async ({ page, data, request }) => {
    const collection = await data.titledCollection({ canRead: true, canCreate: true, canEdit: true });
    const id = await versioned(request, data, collection);
    const detail = new RecordDetailPage(page);
    await detail.goto(collection.name, id);

    await page.getByRole('tab', { name: 'History' }).click();
    const rows = page.getByTestId('record-version-row');
    await expect(rows).toHaveCount(2);
    await expect(rows.first()).toContainText('v2');

    await rows.first().click();
    await expect(page.getByTestId('record-version-detail')).toContainText('Second');
    await expect(page.getByTestId('record-version-changed')).toHaveCount(1);
    await page.getByRole('button', { name: /back/i }).click();
    await expect(rows).toHaveCount(2);
  });

  test('a collection without tracking has no History tab', async ({ page, data }) => {
    const collection = await data.titledCollection({ canRead: true, canCreate: true });
    const id = await data.createRecord(collection, { title: 'Untracked' });
    const detail = new RecordDetailPage(page);
    await detail.goto(collection.name, id);
    await expect(page.getByRole('tab', { name: 'History' })).toHaveCount(0);
  });

  test('a version deep link opens it', async ({ page, data, request }) => {
    const collection = await data.titledCollection({ canRead: true, canCreate: true, canEdit: true });
    const id = await versioned(request, data, collection);
    await page.goto(tenantPath(`/app/o/${collection.name}/${id}?tab=history&version=1`));
    const version = page.getByTestId('record-version-detail');
    await waitForContentReady(page, version);
    await expect(version).toContainText('First');
  });

  test('the timeline links an update to its version', async ({ page, data, request }) => {
    const collection = await data.titledCollection({ canRead: true, canCreate: true, canEdit: true });
    const id = await versioned(request, data, collection);
    const detail = new RecordDetailPage(page);
    await detail.goto(collection.name, id);
    await detail.openActivity();

    const entry = page.getByTestId('activity-entry').filter({ hasText: 'Updated 1 field' });
    await expect(entry).toContainText('title');
    await entry.getByRole('link').click();
    await expect(page.getByTestId('record-version-detail')).toContainText('Second');
  });

  test('an untracked record shows its stamps', async ({ page, data }) => {
    const collection = await data.titledCollection({ canRead: true, canCreate: true });
    const id = await data.createRecord(collection, { title: 'Stamped' });
    const detail = new RecordDetailPage(page);
    await detail.goto(collection.name, id);
    await detail.openActivity();
    await expect(page.getByTestId('activity-entry').first()).toContainText(/created/i);
  });

  test('a member without VIEW_EMAIL_LOG sees no mail and no error', async ({ page, data, request }) => {
    // The saved admin holds the log permission through its profile; a restricted reader is the
    // same request answering 403, which the block must take as "not this reader's".
    await page.route('**/api/notify/email-messages**', (route) => route.fulfill({
      status: 403,
      contentType: 'application/vnd.api+json',
      body: JSON.stringify({ errors: [{ status: '403', code: 'FORBIDDEN', title: 'Forbidden' }] }),
    }));
    const collection = await data.titledCollection({ canRead: true, canCreate: true, canEdit: true });
    const id = await versioned(request, data, collection);
    const detail = new RecordDetailPage(page);
    await detail.goto(collection.name, id);
    await detail.openActivity();
    await expect(page.getByTestId('activity-entry').first()).toBeVisible();
    await expect(page.getByText('Some activity could not be loaded.')).toHaveCount(0);
  });
});
