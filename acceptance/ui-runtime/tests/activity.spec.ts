/** Draft P8.23 a working activity feed (specs/p8/23-record-page-work-surface.md, R22-R24). No mocked replies. */
import { forSlice } from '../support/slices';
import { api, expect, required, signIn, test } from '../support/runtime';
import { Owned, makeRecord, shellPath } from '../support/routing';
import { entryRows, enableComposer, makeEntry, storeFile } from '../support/entries';

const recordUrl = (collection: string, id: string) => shellPath(`/app/o/${collection}/${id}`);

test.describe('P8.23 activity feed', forSlice('p8/23'), () => {
  let owned: Owned;
  test.beforeEach(({ request }) => { owned = new Owned(request); });
  test.afterEach(async () => { await owned.drop(); });

  // R22: the email log takes the platform's record id as the activity source sends it.
  test('the email log filters on a prefixed record id', async ({ request }) => {
    const { collection, record } = await makeRecord(request, owned);
    const reply = await api(request, 'GET', `/api/notify/email-messages?filter[record]=${record}&filter[recordType]=${collection}`);
    expect(reply.status, JSON.stringify(reply.body)).toBe(200);
    const bad = await api(request, 'GET', '/api/notify/email-messages?filter[record]=not-an-id');
    expect(bad.status).toBe(400);
  });

  // R22-R24: the admin's page loads its activity without the failure banner.
  test('an admin\'s activity loads with no failure', async ({ page, request }) => {
    const { collection, record } = await makeRecord(request, owned);
    await signIn(page);
    await page.goto(recordUrl(collection, record));
    await page.getByRole('button', { name: /Activity/ }).first().click();
    await expect(page.getByTestId('record-activity')).toBeVisible();
    await expect(page.getByTestId('activity-failure')).toHaveCount(0);
    await expect(page.getByText('Some activity could not be loaded.')).toHaveCount(0);
  });

  // R23: the log answers a member `403` (the cause of the old red banner), and the page asks it only for a caller who
  // holds the gate: here the admin's page asks and is answered `200`. The member's page, which must not ask, is the
  // `RecordHistory.test.tsx` case "does not ask a source whose gate the caller lacks"; a signed-in member is not
  // available to this suite.
  test('the log is gated, and an admin\'s page asks it and is answered', async ({ page, request }) => {
    const { collection, record } = await makeRecord(request, owned);
    const direct = await api(request, 'GET', '/api/notify/email-messages', undefined, { token: required('MEMBER_TOKEN') });
    expect(direct.status).toBe(403);
    const answered = page.waitForResponse((reply) => new URL(reply.url()).pathname.endsWith('/api/notify/email-messages'));
    await signIn(page);
    await page.goto(recordUrl(collection, record));
    await page.getByRole('button', { name: /Activity/ }).first().click();
    expect((await answered).status()).toBe(200);
    await expect(page.getByTestId('activity-failure')).toHaveCount(0);
  });
});

// Kn-dev spec p8/25 R20-R26: the composer and the timeline in the record page's main column.
test.describe('P8.25 record notes and tasks', forSlice('p8/25'), () => {
  let owned: Owned;
  test.beforeEach(({ request }) => { owned = new Owned(request); });
  test.afterEach(async () => { await owned.drop(); });

  test('a task is completed from the timeline', async ({ page, request }) => {
    const fixture = await makeRecord(request, owned);
    await enableComposer(request, fixture.collectionId, ['note', 'task']);
    const task = await makeEntry(request, fixture, { entryType: 'task', title: 'Call them back' });
    await signIn(page);
    await page.goto(recordUrl(fixture.collection, fixture.record));
    const timeline = page.getByTestId('record-activity');
    await expect(timeline.getByText('Call them back')).toBeVisible();
    await timeline.getByTestId('activity-toggle-done').click();
    await expect.poll(async () => (await entryRows(request, fixture)).find((row) => row.id === task)?.attributes.status).toBe('done');
  });

  // The files source needs kn-files (spec p6/04). A stack without it cannot be made from here, so the silent
  // case is the core's (`models::activity` tests) and kn-ui-core's fixtures.
  test('attachments show with their author and page by cursor, no kn-files is silent', async ({ page, request }) => {
    test.setTimeout(180_000);
    const fixture = await makeRecord(request, owned);
    await enableComposer(request, fixture.collectionId, ['file']);
    // One more than a page of the feed.
    for (let index = 0; index < 21; index++) await storeFile(request, fixture, `file-${String(index).padStart(2, '0')}.txt`);
    await signIn(page);
    await page.goto(recordUrl(fixture.collection, fixture.record));
    const timeline = page.getByTestId('record-activity');
    const newest = timeline.getByTestId('activity-entry').filter({ hasText: 'file-20.txt' });
    await expect(newest).toBeVisible();
    await expect(newest.getByTestId('activity-download')).toBeVisible();
    await expect(newest).toContainText(required('UI_USERNAME'));
    await expect(timeline.getByText('file-00.txt')).toHaveCount(0);
    // Each press shows five more; the one past the first page's twenty reads the next page.
    const more = page.getByTestId('kn-timeline').getByRole('button', { name: 'Show more' });
    for (const next of ['file-11.txt', 'file-06.txt', 'file-01.txt', 'file-00.txt']) {
      await more.click();
      await expect(timeline.getByText(next)).toBeVisible();
    }
    await expect(timeline.getByText('file-20.txt')).toHaveCount(1);
    await expect(page.getByTestId('activity-failure')).toHaveCount(0);
  });

  test('own write shows at once, other\'s on refetch', async ({ page, request }) => {
    const fixture = await makeRecord(request, owned);
    await enableComposer(request, fixture.collectionId, ['note']);
    await signIn(page);
    await page.goto(recordUrl(fixture.collection, fixture.record));
    await page.getByTestId('composer-placeholder').focus();
    const composer = page.getByTestId('record-composer');
    await composer.locator('[contenteditable="true"]').fill('Written here');
    await composer.getByTestId('composer-submit').click();
    const timeline = page.getByTestId('record-activity');
    await expect(timeline.getByText('Written here')).toBeVisible();
    await makeEntry(request, fixture, { entryType: 'note', body: 'Written elsewhere' });
    await page.reload();
    await expect(timeline.getByText('Written elsewhere')).toBeVisible();
    await expect(timeline.getByText('Written here')).toBeVisible();
  });
});
