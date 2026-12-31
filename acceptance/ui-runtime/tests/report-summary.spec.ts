/**
 * Kn-dev spec p11/03 R36, R43: the summary on a report's page and What changed in its drill drawer.
 * The words are given at the page (support/report-ai.ts); the runs, the drill and the drivers are the
 * server's.
 */
import type { Page } from '@playwright/test';
import { forSlice } from '../support/slices';
import { expect, signIn, test, type Json } from '../support/runtime';
import { unique, type OwnedCollection } from '../support/config';
import { axeFindings, byRegion, dropDeals, dropReports, makeDeals, reportPath, saveReport } from '../support/reports';
import { options, summaries } from '../support/report-ai';

const LABEL = 'Written by AI from the figures on this page. Every number is taken from the report.';
const PARTIAL = 'It covers only the parts you can see.';
const WORDS: Json = { language: 'en', partial: false, parts: [{ text: 'North is the larger region.' }] };

test.describe('P11.03 the summary of a report', forSlice('p11/03'), () => {
  let deals: OwnedCollection;
  let report = '';

  test.beforeAll(async ({ playwright }) => {
    test.setTimeout(180_000);
    const request = await playwright.request.newContext();
    deals = await makeDeals(request);
    const definition = byRegion(deals);
    // Compared with last year, when there was no deal: every figure changed, so its change has parts.
    for (const dataset of definition.datasets as { filter: { all: Json[] }; compare?: string }[]) {
      dataset.filter.all.push({ field: 'createdAt', op: 'within', value: { preset: 'this-year' } });
      dataset.compare = 'previous';
    }
    definition.summary = { enabled: true };
    report = await saveReport(request, unique('Deals'), definition);
    await request.dispose();
  });
  test.afterAll(async ({ playwright }) => {
    const request = await playwright.request.newContext();
    if (report !== '') await dropReports(request, [report]);
    if (deals !== undefined) await dropDeals(request, deals);
    await request.dispose();
  });

  const section = (page: Page) => page.getByRole('region', { name: 'Summary' });

  test('section and label', async ({ page }) => {
    await options(page, { ask: true, summaries: true });
    const runs = await summaries(page, WORDS);
    await signIn(page);
    await page.goto(reportPath(report));
    // The figures do not wait for the words.
    await expect(page.getByTestId('view-node-total')).toContainText('35');
    await expect(section(page)).toContainText('North is the larger region.');
    await expect(section(page).getByTestId('kn-report-summary-label')).toHaveText(LABEL);
    await expect(section(page).getByTestId('kn-report-summary-text')).toHaveAttribute('lang', 'en');
    await expect(page.getByText('and its totals with the names of their groups', { exact: false })).toBeVisible();
    // Other choices are summarized when asked, not on their own.
    await page.getByTestId('kn-report-parameters').getByRole('combobox', { name: 'Stage' }).selectOption('won');
    await expect(page.getByTestId('view-node-total')).toContainText('20');
    await expect(section(page)).toHaveCount(0);
    await page.getByRole('button', { name: 'Summarize these figures' }).click();
    await expect(section(page)).toContainText('North is the larger region.');
    expect(runs.map((run) => run.summary === true)).toEqual([true, false, true]);
    for (const colorScheme of ['light', 'dark'] as const) {
      await page.emulateMedia({ colorScheme });
      expect(await axeFindings(page)).toEqual([]);
    }
  });

  test('hidden parts', async ({ page }) => {
    await options(page, { ask: false, summaries: true });
    await summaries(page, { ...WORDS, partial: true });
    await signIn(page);
    await page.goto(reportPath(report));
    await expect(section(page).getByTestId('kn-report-summary-label')).toHaveText(`${LABEL} ${PARTIAL}`);
  });

  test('off', async ({ page }) => {
    await options(page, { ask: false, summaries: false });
    const runs = await summaries(page, WORDS);
    await signIn(page);
    await page.goto(reportPath(report));
    await expect(page.getByTestId('view-node-total')).toContainText('35');
    await expect(section(page)).toHaveCount(0);
    await expect(page.getByTestId('kn-report-summarize')).toHaveCount(0);
    expect(runs.some((run) => run.summary === true)).toBe(false);
  });

  test('what changed', async ({ page }) => {
    await signIn(page);
    await page.goto(reportPath(report));
    const grid = page.getByRole('grid', { name: 'Deals by region' });
    // The total of a region: its stages are left to split it by.
    await grid.getByRole('row').filter({ hasText: 'North' }).getByTestId('kn-pivot-cell').last().focus();
    await page.keyboard.press('Enter');
    const drawer = page.getByTestId('kn-report-drill');
    await drawer.getByRole('button', { name: 'What changed' }).click();
    const changed = drawer.getByTestId('kn-report-changed');
    await expect(changed.getByRole('table')).toBeVisible();
    await expect(changed.getByTestId('kn-report-changed-bar').first()).toBeVisible();
    expect(await changed.getByTestId('kn-report-changed-row').count()).toBeGreaterThan(0);
    expect(await axeFindings(page)).toEqual([]);
  });
});
