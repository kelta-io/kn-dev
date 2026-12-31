/** Kn-dev spec p11/02 R40: who can open a report, chosen in a dialog that saves each change. No mocked replies. */
import type { APIRequestContext, Page } from '@playwright/test';
import { forSlice } from '../support/slices';
import { api, attributes, expect, required, signIn, test } from '../support/runtime';
import { attrs, memberToken, rows, unique, type OwnedCollection } from '../support/config';
import { byRegion, dropDeals, dropReports, makeDeals, reportPath, saveReport, shareWithMember } from '../support/reports';

test.describe('P11.02 sharing a report', forSlice('p11/02'), () => {
  let deals: OwnedCollection;
  const reports: string[] = [];

  test.beforeAll(async ({ playwright }) => {
    test.setTimeout(180_000);
    const request = await playwright.request.newContext();
    deals = await makeDeals(request);
    await request.dispose();
  });
  test.afterAll(async ({ playwright }) => {
    const request = await playwright.request.newContext();
    await dropReports(request, reports);
    if (deals !== undefined) await dropDeals(request, deals);
    await request.dispose();
  });

  async function save(request: APIRequestContext): Promise<string> {
    const id = await saveReport(request, unique('Shared'), byRegion(deals));
    reports.push(id);
    return id;
  }
  async function openDialog(page: Page, id: string) {
    await page.goto(reportPath(id, '?p.stage=won'));
    await page.getByRole('button', { name: 'Share', exact: true }).click();
    const dialog = page.getByTestId('kn-report-share');
    await expect(dialog).toContainText('Sharing gives away the report, not your data.');
    return dialog;
  }
  const visibility = async (request: APIRequestContext, id: string) =>
    attributes((await api(request, 'GET', `/api/reports/${id}`)).body).visibility;
  const shares = async (request: APIRequestContext, id: string) =>
    rows((await api(request, 'GET', `/api/report-shares?filter[report][eq]=${id}`)).body);

  test('the three choices', async ({ page, request }) => {
    const id = await save(request);
    await shareWithMember(request, id);
    await signIn(page);
    const dialog = await openDialog(page, id);
    await expect(dialog.getByRole('radio')).toHaveCount(3);
    await expect(dialog.getByRole('radio', { name: /People I choose/ })).toBeChecked();
    // To no one: it says who loses it, and asks.
    await dialog.getByRole('radio', { name: /Only me/ }).click();
    await dialog.getByTestId('kn-report-share-confirm-submit').click();
    await expect.poll(() => visibility(request, id)).toBe('private');
    // To everyone: the report changes hands, so it asks first, and Cancel changes nothing.
    await dialog.getByRole('radio', { name: /Everyone/ }).click();
    const confirm = dialog.getByTestId('kn-report-share-confirm');
    await expect(confirm).toContainText('workspace');
    await confirm.getByRole('button', { name: 'Cancel' }).click();
    expect(await visibility(request, id)).toBe('private');
    await dialog.getByRole('radio', { name: /Everyone/ }).click();
    await dialog.getByTestId('kn-report-share-confirm-submit').click();
    await expect.poll(() => visibility(request, id)).toBe('workspace');
    await expect(page.getByTestId('kn-report-audience')).toHaveText('Everyone can open it');
  });

  test('each change saves', async ({ page, request, context }) => {
    const id = await save(request);
    const member = attributes((await api(request, 'GET', '/api/me', undefined, { token: memberToken() })).body);
    await signIn(page);
    const dialog = await openDialog(page, id);
    await dialog.getByRole('radio', { name: /People I choose/ }).click();
    await dialog.getByTestId('kn-report-share-search').fill(String(member.email));
    await dialog.getByTestId('kn-report-share-result').first().click();
    await expect(dialog.getByTestId('kn-report-share-person')).toHaveCount(1);
    await expect.poll(async () => (await shares(request, id)).map((row) => attrs(row).access)).toEqual(['open']);
    expect((await api(request, 'GET', `/api/reports/${id}`, undefined, { token: memberToken() })).status).toBe(200);
    await dialog.getByTestId('kn-report-share-person').getByRole('combobox').selectOption('edit');
    await expect.poll(async () => (await shares(request, id)).map((row) => attrs(row).access)).toEqual(['edit']);
    await context.grantPermissions(['clipboard-read', 'clipboard-write']);
    await dialog.getByTestId('kn-report-share-copy').click();
    await expect.poll(() => page.evaluate(() => navigator.clipboard.readText()))
      .toBe(`${new URL(required('UI_BASE_URL')).origin}${reportPath(id)}`);
    await dialog.getByTestId('kn-report-share-person').getByRole('button', { name: /^Remove/ }).click();
    await expect(dialog.getByTestId('kn-report-share-person')).toHaveCount(0);
    await expect.poll(async () => (await shares(request, id)).length).toBe(0);
    expect((await api(request, 'GET', `/api/reports/${id}`, undefined, { token: memberToken() })).status).toBe(404);
  });
});
