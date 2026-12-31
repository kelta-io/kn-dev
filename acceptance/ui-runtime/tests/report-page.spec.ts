/**
 * Kn-dev spec p11/02 R29, R34–R39, R42: a saved report's page in the real shell. Real replies, but
 * for the stops of R36 that no small fixture reaches (`every message`), which are answers of the
 * same contract given in the run's place.
 */
import AxeBuilder from '@axe-core/playwright';
import type { Page } from '@playwright/test';
import { forSlice } from '../support/slices';
import { expect, object, signIn, test, type Json } from '../support/runtime';
import { unique, type OwnedCollection } from '../support/config';
import { byRegion, dropDeals, dropReports, makeDeals, reportPath, runsOf, saveReport, shareWithMember } from '../support/reports';

const RUNS = '**/api/report-runs';

/** Answers every live run as the server does, with the one dataset replaced by `dataset`. */
async function answerWith(page: Page, dataset: Json): Promise<void> {
  await page.unroute(RUNS);
  await page.route(RUNS, async (route) => {
    const body = route.request().postDataJSON() as { data?: { attributes?: Json } } | null;
    if (route.request().method() !== 'POST' || body?.data?.attributes?.mode === 'background') return route.continue();
    const reply = await route.fetch();
    const document = (await reply.json()) as { included: { attributes: { datasets: Json[] } }[] };
    for (const result of document.included) result.attributes.datasets = result.attributes.datasets.map((each) => ({ key: each.key, title: each.title, kind: each.kind, ...dataset }));
    // The answer's own length no longer holds, and the client refuses an answer cut short of it.
    const { 'content-length': _length, ...headers } = reply.headers();
    await route.fulfill({ status: reply.status(), headers, body: JSON.stringify(document) });
  });
}

test.describe('P11.02 a report page', forSlice('p11/02'), () => {
  let deals: OwnedCollection;
  let report = '';
  const title = unique('Deals');

  test.beforeAll(async ({ playwright }) => {
    test.setTimeout(180_000);
    const request = await playwright.request.newContext();
    deals = await makeDeals(request);
    report = await saveReport(request, title, byRegion(deals));
    await shareWithMember(request, report);
    await request.dispose();
  });
  test.afterAll(async ({ playwright }) => {
    const request = await playwright.request.newContext();
    if (report !== '') await dropReports(request, [report]);
    if (deals !== undefined) await dropDeals(request, deals);
    await request.dispose();
  });

  const grid = (page: Page) => page.getByRole('grid', { name: 'Deals by region' });
  const parameters = (page: Page) => page.getByTestId('kn-report-parameters');

  test('the address keeps parameters', async ({ page }) => {
    await signIn(page);
    await page.goto(reportPath(report));
    await expect(grid(page)).toBeVisible();
    await parameters(page).getByRole('combobox', { name: 'Stage' }).selectOption('won');
    await expect(page).toHaveURL(/[?&]p\.stage=won/);
    await expect(page.getByTestId('view-node-total')).toContainText('20');
    await page.reload();
    await expect(page.getByTestId('view-node-total')).toContainText('20');
    await expect(parameters(page).getByRole('combobox', { name: 'Stage' })).toHaveValue('won');
    await parameters(page).getByRole('combobox', { name: 'Stage' }).selectOption('open');
    await expect(page.getByTestId('view-node-total')).toContainText('15');
    await page.goBack();
    await expect(page).toHaveURL(/p\.stage=won/);
    await expect(page.getByTestId('view-node-total')).toContainText('20');
    // A value the report does not take is left out, and the page says so (R29).
    await page.goto(reportPath(report, '?p.stage=lost'));
    await expect(page.getByTestId('kn-report-notice')).toContainText('was left out');
    await expect(page.getByTestId('view-node-total')).toContainText('35');
  });

  test('one run per page, the last change wins', async ({ page }) => {
    const runs = runsOf(page);
    await signIn(page);
    await page.goto(reportPath(report));
    await expect(grid(page)).toBeVisible();
    await expect(page.getByTestId('view-node-total')).toContainText('35');
    expect(runs).toHaveLength(1);
    // The next answer is held until a later change has its own: it must not be drawn.
    let release = (): void => undefined;
    const held = new Promise<void>((resolve) => { release = resolve; });
    let first = true;
    await page.route(RUNS, async (route) => {
      if (route.request().method() === 'POST' && first) { first = false; await held; }
      await route.continue().catch(() => undefined);
    });
    const stage = parameters(page).getByRole('combobox', { name: 'Stage' });
    await stage.selectOption('open');
    await expect.poll(() => runs.length).toBe(2);
    await stage.selectOption('won');
    await expect(page.getByTestId('view-node-total')).toContainText('20');
    release();
    await page.waitForTimeout(1000);
    await expect(page.getByTestId('view-node-total')).toContainText('20');
    expect(runs.map((run) => (object(run.parameters) ? run.parameters.stage : undefined))).toEqual([undefined, 'open', 'won']);
    // Quick changes are one run (R34: 300 ms).
    await stage.selectOption('open');
    await stage.selectOption('won');
    await stage.selectOption('open');
    await expect(page.getByTestId('view-node-total')).toContainText('15');
    expect(runs).toHaveLength(4);
  });

  test('header and actions by role', async ({ page, browser }) => {
    await signIn(page);
    await page.goto(reportPath(report));
    await expect(page.getByRole('heading', { level: 1, name: title })).toBeVisible();
    await expect(page.getByTestId('kn-report-audience')).toHaveText('The people you chose can open it');
    await expect(page.getByTestId('kn-report-built')).toHaveText('Built just now from the records you can open.');
    for (const action of ['Refresh', 'Share', 'Save a copy']) await expect(page.getByRole('button', { name: action, exact: true })).toBeVisible();
    await page.getByRole('button', { name: 'More actions' }).click();
    for (const entry of ['Rename', 'Move to folder', 'Make a workspace report', 'Delete']) {
      await expect(page.getByRole('menuitem', { name: entry })).toBeVisible();
    }
    const context = await browser.newContext();
    const reader = await context.newPage();
    await signIn(reader, true);
    await reader.goto(reportPath(report));
    await expect(reader.getByRole('heading', { level: 1, name: title })).toBeVisible();
    await expect(reader.getByTestId('kn-report-audience')).toContainText('Shared by');
    await expect(reader.getByRole('button', { name: 'Refresh', exact: true })).toBeVisible();
    await expect(reader.getByRole('button', { name: 'Share', exact: true })).toHaveCount(0);
    await expect(reader.getByRole('button', { name: 'More actions' })).toHaveCount(0);
    await context.close();
  });

  test('every message', async ({ page }) => {
    await signIn(page);
    await page.goto(reportPath(report));
    await expect(grid(page)).toBeVisible();
    const cross = page.getByTestId('view-node-cross-stopped');
    for (const [status, words] of [
      ['noAccess', "You don't have access to this data"],
      ['refused', "This part needs a field you can't see, so it isn't shown"],
      ['tooLarge', 'Too many groups. Choose a shorter period or a larger step.'],
      ['timedOut', 'This took too long.'],
    ] as const) {
      await answerWith(page, { status });
      await page.getByRole('button', { name: 'Refresh', exact: true }).click();
      await expect(cross).toContainText(words);
    }
    // The last stop can go on in the background, and its result opens from a notice.
    await cross.getByRole('button', { name: 'Run in the background' }).click();
    const notice = page.getByTestId('kn-report-notice').filter({ hasText: 'Your report is ready.' });
    await expect(notice).toBeVisible({ timeout: 60_000 });
    await notice.getByRole('button', { name: 'Open' }).click();
    await expect(grid(page)).toBeVisible();
    await expect(page.getByTestId('view-node-total')).toContainText('35');
  });

  test('compact', async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await signIn(page);
    await page.goto(reportPath(report));
    const outline = page.getByTestId('kn-pivot-outline');
    await expect(outline).toBeVisible();
    await expect(page.getByRole('grid')).toHaveCount(0);
    await page.getByTestId('kn-report-chip').first().click();
    const sheet = page.getByTestId('kn-report-sheet');
    await sheet.getByRole('combobox', { name: 'Stage' }).selectOption('won');
    await sheet.getByRole('button', { name: 'Done' }).click();
    await expect(sheet).toHaveCount(0);
    await expect(page.getByTestId('kn-report-chip').first()).toContainText('Won');
    await expect(outline).toContainText('20');
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
  });

  test('drill in a drawer', async ({ page }) => {
    await signIn(page);
    await page.goto(reportPath(report));
    const cell = grid(page).getByRole('row').filter({ hasText: 'North' }).getByTestId('kn-pivot-cell').filter({ hasText: /^10$/ });
    await cell.focus();
    await page.keyboard.press('Enter');
    const drawer = page.getByTestId('kn-report-drill');
    await expect(drawer.getByTestId('kn-report-drill-figure')).toHaveText('10');
    await expect(drawer.getByTestId('kn-report-drill-row')).toHaveCount(1);
    await expect(drawer).toContainText('North open');
    await page.keyboard.press('Escape');
    await expect(drawer).toHaveCount(0);
    await expect(cell).toBeFocused();
    await page.keyboard.press('Enter');
    await drawer.getByTestId('kn-report-drill-list').click();
    await expect(page).toHaveURL(new RegExp(`/app/o/${deals.name}`));
    await expect(page.getByText('North open')).toBeVisible();
    await expect(page.getByText('South open')).toHaveCount(0);
  });

  test('200% zoom', async ({ page }) => {
    // 1280 by 1024 at 200%: half the CSS pixels each way.
    await page.setViewportSize({ width: 640, height: 512 });
    await signIn(page);
    for (const colorScheme of ['light', 'dark'] as const) {
      await page.emulateMedia({ colorScheme });
      await page.goto(reportPath(report));
      await expect(page.getByTestId('kn-pivot')).toBeVisible();
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
      const axe = await new AxeBuilder({ page }).analyze();
      expect(axe.violations.filter((each) => each.impact === 'serious' || each.impact === 'critical')).toEqual([]);
    }
  });
});
