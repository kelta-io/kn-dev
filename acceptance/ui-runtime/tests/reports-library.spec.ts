/** Kn-dev spec p11/02 R33: the library of saved reports, a seeded view over `reports`. No mocked replies. */
import AxeBuilder from '@axe-core/playwright';
import { forSlice } from '../support/slices';
import { api, expect, signIn, test } from '../support/runtime';
import { createRow, dropRow, unique, type OwnedCollection } from '../support/config';
import { byRegion, dropDeals, dropReports, makeDeals, saveReport, shareWithMember } from '../support/reports';
import { shellPath } from '../support/routing';

test.describe('P11.02 the report library', forSlice('p11/02'), () => {
  let deals: OwnedCollection;
  let folder = '';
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
    if (folder !== '') await dropRow(request, `/api/report-folders/${folder}`);
    if (deals !== undefined) await dropDeals(request, deals);
    await request.dispose();
  });

  test('tabs, search, folders, empty', async ({ page, request }) => {
    const [first, second, folderName] = [unique('Alpha'), unique('Beta'), unique('Quarter')];
    folder = await createRow(request, '/api/report-folders', 'report-folders', { name: folderName.toLowerCase().replaceAll('-', '_'), displayName: folderName });
    reports.push(await saveReport(request, first, byRegion(deals), { folder: { data: { type: 'report-folders', id: folder } } }));
    reports.push(await saveReport(request, second, byRegion(deals)));
    await shareWithMember(request, reports[1] as string);

    await signIn(page);
    await page.goto(shellPath('/app/home'));
    await page.getByRole('link', { name: 'Reports', exact: true }).first().click();
    await expect(page).toHaveURL(/\/app\/reports$/);
    await expect(page.getByRole('heading', { level: 1, name: 'Reports' })).toBeVisible();
    for (const tab of ['All', 'Mine', 'Shared with me', 'Everyone']) await expect(page.getByRole('tab', { name: tab, exact: true })).toBeVisible();
    for (const column of ['Report', 'Owner', 'Who can open it', 'Last run']) {
      await expect(page.getByRole('columnheader', { name: column })).toBeVisible();
    }

    await page.getByRole('tab', { name: 'Mine', exact: true }).click();
    await expect(page.getByRole('row').filter({ hasText: first })).toContainText('Only you');
    await expect(page.getByRole('row').filter({ hasText: second })).toContainText('People chosen by the owner');

    await page.getByRole('searchbox').first().fill(second);
    await expect(page.getByText(first)).toHaveCount(0);
    await expect(page.getByText(second)).toBeVisible();
    await page.getByRole('searchbox').first().fill('');
    await page.getByRole('combobox', { name: 'Folder' }).selectOption({ label: folderName });
    await expect(page.getByText(first)).toBeVisible();
    await expect(page.getByText(second)).toHaveCount(0);

    await page.getByRole('tab', { name: 'Shared with me', exact: true }).click();
    await expect(page.getByText(first)).toHaveCount(0);
    // Nobody shares with the fixture's administrator, who may create reports: the hint is theirs.
    await expect(page.getByText('No reports yet')).toBeVisible();
    await expect(page.getByText('Build one with New report on a wide screen, or ask a connected assistant for one.')).toBeVisible();
    const axe = await new AxeBuilder({ page }).analyze();
    expect(axe.violations.filter((each) => each.impact === 'serious' || each.impact === 'critical')).toEqual([]);

    await page.getByRole('tab', { name: 'Mine', exact: true }).click();
    await page.getByRole('combobox', { name: 'Folder' }).selectOption({ index: 0 });
    await page.getByRole('searchbox').first().fill(second);
    await page.getByText(second).click();
    await expect(page).toHaveURL(new RegExp(`/app/reports/${reports[1]}`));
  });

  test('a member finds what was shared with them, and no other', async ({ page, request }) => {
    const [shared, own] = [unique('Shared'), unique('Private')];
    reports.push(await saveReport(request, shared, byRegion(deals)), await saveReport(request, own, byRegion(deals)));
    await shareWithMember(request, reports.at(-2) as string);
    await signIn(page, true);
    await page.goto(shellPath('/app/reports'));
    await page.getByRole('tab', { name: 'Shared with me', exact: true }).click();
    await expect(page.getByText(shared)).toBeVisible();
    await expect(page.getByText(own)).toHaveCount(0);
    expect((await api(request, 'GET', `/api/reports/${reports.at(-1)}`)).status).toBe(200);
  });
});
