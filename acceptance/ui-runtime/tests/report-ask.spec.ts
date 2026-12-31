/**
 * Kn-dev spec p11/03 R40–R42: asking for a report from the library and from a report's page, and the
 * draft's page. The model's part is given at the page (support/report-ai.ts); the report, its
 * previews and its saves are the server's.
 */
import type { Page } from '@playwright/test';
import { forSlice } from '../support/slices';
import { api, expect, resource, signIn, test, type Json } from '../support/runtime';
import { unique, type OwnedCollection } from '../support/config';
import { axeFindings, byRegion, dropDeals, dropReports, makeDeals, reportPath, saveReport } from '../support/reports';
import { drafts, options, readReport } from '../support/report-ai';
import { shellPath } from '../support/routing';

const SENT = 'The model sees your question and the names, descriptions and choices of the fields you can open, not your records.';

test.describe('P11.03 asking for a report', forSlice('p11/03'), () => {
  let deals: OwnedCollection;
  let source = '';
  let own: { definition: Json; page: Json };
  const reports: string[] = [];

  test.beforeAll(async ({ playwright }) => {
    test.setTimeout(180_000);
    const request = await playwright.request.newContext();
    deals = await makeDeals(request);
    source = await saveReport(request, unique('Deals'), byRegion(deals));
    reports.push(source);
    own = await readReport(request, source);
    await request.dispose();
  });
  test.afterAll(async ({ playwright }) => {
    const request = await playwright.request.newContext();
    await dropReports(request, reports);
    if (deals !== undefined) await dropDeals(request, deals);
    await request.dispose();
  });

  const input = (page: Page) => page.getByTestId('kn-report-ask-input');
  const send = (page: Page) => page.getByTestId('kn-report-ask-submit').click();
  const draft = (page: Page) => page.getByTestId('kn-report-draft');
  const completed = (title: string, more: Json = {}): Json => ({
    status: 'completed', title, definition: own.definition, page: { ...own.page, title },
    reading: [{ dataset: 'deals', title: 'Deals by region', rows: [
      { kind: 'measure', text: 'Sum of size' }, { kind: 'split', text: 'Region' }, { kind: 'columns', text: 'Stage' },
    ] }],
    assumptions: ['Size means the size field.'], questions: [], suggestions: ['Only won deals'], ...more,
  });

  async function accessible(page: Page): Promise<void> {
    expect(await axeFindings(page)).toEqual([]);
  }

  test('from the library', async ({ page }) => {
    await options(page, { ask: true, summaries: false });
    const asked = await drafts(page, () => completed('Size by region'));
    await signIn(page);
    await page.goto(shellPath('/app/reports'));
    await expect(page.getByRole('textbox', { name: 'What do you want to know?' })).toBeVisible();
    await expect(page.getByText(SENT)).toBeVisible();
    await send(page);
    await expect(input(page)).toHaveAttribute('aria-invalid', 'true');
    expect(asked).toHaveLength(0);
    await input(page).fill('Size by region and stage');
    await page.keyboard.press('Enter');
    await expect(page).toHaveURL(/\/app\/report-drafts\/[0-9a-f-]+$/);
    await expect(page.getByTestId('kn-report-draft-progress')).toHaveText('Writing the report');
    await expect(page.getByTestId('kn-report-draft-stop')).toBeVisible();
    await expect(page.getByRole('heading', { level: 1, name: 'Size by region' })).toBeVisible();
    // The figures are the server's own preview.
    await expect(page.getByRole('grid', { name: 'Deals by region' })).toBeVisible();
    await expect(page.getByTestId('view-node-total')).toContainText('35');
    await expect(page.getByTestId('kn-report-reading')).toContainText('Sum of size');
    await expect(draft(page)).toContainText('Size means the size field.');
    expect(asked).toEqual([expect.objectContaining({ question: 'Size by region and stage', previous: null, report: null })]);
    for (const colorScheme of ['light', 'dark'] as const) {
      await page.emulateMedia({ colorScheme });
      await accessible(page);
    }
  });

  test('off, and what is missing for who can set it', async ({ page }) => {
    await options(page, { ask: false, summaries: false });
    await signIn(page);
    await page.goto(shellPath('/app/reports'));
    await expect(page.getByRole('heading', { level: 1, name: 'Reports' })).toBeVisible();
    await expect(input(page)).toHaveCount(0);
    await expect(page.getByTestId('kn-report-ask-setup')).toHaveCount(0);
    await options(page, { ask: false, summaries: false, missing: [{ code: 'MODEL_MISSING', by: 'workspace', setting: 'reports.ai.model' }] });
    await page.reload();
    await expect(page.getByTestId('kn-report-ask-setup')).toBeVisible();
    await expect(input(page)).toHaveCount(0);
  });

  test('change, answer, suggest', async ({ page }) => {
    await options(page, { ask: true, summaries: false });
    const asked = await drafts(page, (_, at) => at === 0
      ? { status: 'needsAnswer', questions: [{ question: 'Which stage?', answers: ['Open', 'Won'] }, { question: 'Which size?', answers: ['All', 'Over 10'] }] }
      : completed(`Version ${at}`));
    await signIn(page);
    await page.goto(reportPath(source));
    await page.getByRole('textbox', { name: 'Ask about this report, or change it' }).fill('Split it');
    await send(page);
    await page.getByRole('group', { name: 'Which stage?' }).getByRole('button', { name: 'Won' }).click();
    await expect(page.getByRole('button', { name: 'Won', pressed: true })).toBeVisible();
    expect(asked).toHaveLength(1);
    await page.getByRole('group', { name: 'Which size?' }).getByRole('button', { name: 'Over 10' }).click();
    await expect(page.getByRole('heading', { level: 1, name: 'Version 1' })).toBeVisible();
    await page.getByRole('button', { name: /^Change: .*Region$/ }).click();
    await expect(input(page)).toBeFocused();
    await expect(input(page)).toHaveValue(/Region/);
    await page.keyboard.type('Stage');
    await send(page);
    await expect(page.getByRole('heading', { level: 1, name: 'Version 2' })).toBeVisible();
    await page.getByRole('button', { name: 'Only won deals' }).click();
    await expect(page.getByRole('heading', { level: 1, name: 'Version 3' })).toBeVisible();
    expect(asked.map((each) => each.previous)).toEqual([null, asked[0]?.id, asked[1]?.id, asked[2]?.id]);
    expect(asked[0]?.report).toBe(source);
    expect(asked[3]?.question).toBe('Only won deals');
  });

  test('stop, and a draft that failed', async ({ page }) => {
    await options(page, { ask: true, summaries: false });
    await drafts(page, (_, at) => at === 0 ? { status: 'running' } : { status: 'failed', reason: 'NOT_UNDERSTOOD' });
    await signIn(page);
    await page.goto(shellPath('/app/reports'));
    await input(page).fill('Everything');
    await send(page);
    await page.getByTestId('kn-report-draft-stop').click();
    await expect(draft(page)).toHaveAttribute('data-status', 'cancelled');
    await input(page).fill('Something');
    await send(page);
    await expect(page.getByTestId('kn-report-draft-message')).toHaveAttribute('data-tone', 'danger');
    await expect(input(page)).toBeEnabled();
  });

  test('save', async ({ page, request }) => {
    const title = unique('Asked');
    await options(page, { ask: true, summaries: false });
    await drafts(page, () => completed('Size by region'));
    await signIn(page);
    await page.goto(shellPath('/app/reports'));
    await input(page).fill('Size by region');
    await send(page);
    await page.getByRole('button', { name: 'Save as private' }).click();
    const name = page.getByTestId('kn-report-dialog-input');
    await expect(name).toHaveValue('Size by region');
    await name.fill(title);
    await page.getByTestId('kn-report-dialog-submit').click();
    await expect(page).toHaveURL(/\/app\/reports\/[^/?]+/);
    await expect(page.getByRole('heading', { level: 1, name: title })).toBeVisible();
    await expect(page.getByTestId('kn-report-audience')).toHaveText('Only you can open it');
    const id = new URL(page.url()).pathname.split('/').at(-1) as string;
    reports.push(id);
    const saved = resource((await api(request, 'GET', `/api/reports/${id}`)).body).attributes as Json;
    expect(saved.visibility).toBe('private');
  });

  test('back', async ({ page }) => {
    await options(page, { ask: true, summaries: false });
    await drafts(page, (_, at) => completed(`Version ${at + 1}`));
    await signIn(page);
    await page.goto(shellPath('/app/reports'));
    await input(page).fill('Size by region');
    await send(page);
    await expect(page.getByRole('heading', { level: 1, name: 'Version 1' })).toBeVisible();
    await input(page).fill('By stage');
    await send(page);
    await expect(page.getByRole('heading', { level: 1, name: 'Version 2' })).toBeVisible();
    await page.goBack();
    await expect(page.getByRole('heading', { level: 1, name: 'Version 1' })).toBeVisible();
    await page.goBack();
    await expect(page).toHaveURL(/\/app\/reports$/);
  });

  test('compact', async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await options(page, { ask: true, summaries: false });
    await drafts(page, () => completed('Size by region'));
    await signIn(page);
    await page.goto(shellPath('/app/reports'));
    await input(page).fill('Size by region');
    await send(page);
    const outline = page.getByTestId('kn-pivot-outline');
    await expect(outline).toBeVisible();
    // The report is under the conversation.
    const [talk, figures] = [await draft(page).boundingBox(), await outline.boundingBox()];
    expect((talk?.y ?? 0) + (talk?.height ?? 0)).toBeLessThanOrEqual(figures?.y ?? 0);
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
    await accessible(page);
  });
});
