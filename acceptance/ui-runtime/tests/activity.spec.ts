/** Draft P8.23 a working activity feed (specs/p8/23-record-page-work-surface.md, R22-R24). No mocked replies. */
import { forSlice } from '../support/slices';
import { api, expect, required, signIn, test } from '../support/runtime';
import { Owned, makeRecord, shellPath } from '../support/routing';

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
