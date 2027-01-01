/**
 * Kn-dev spec p11/05 R1, R26–R29: the Download menu of a report's page and the builder's PDF screen,
 * in the real shell with files the server makes. What is in a file is acceptance/api's `files.spec.ts`.
 */
import { readFile } from 'node:fs/promises';
import type { APIRequestContext, Page } from '@playwright/test';
import { forSlice } from '../support/slices';
import { api, expect, resource, signIn, test, type Json } from '../support/runtime';
import { unique, type OwnedCollection } from '../support/config';
import { axeFindings, byRegion, dropDeals, dropReports, makeDeals, reportPath, saveReport, shareWithMember } from '../support/reports';
import { Builder, editReport } from '../support/report-builder';

test.describe('P11.05 a report as a file', forSlice('p11/05'), () => {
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

  async function saved(request: APIRequestContext, definition: Json): Promise<string> {
    const id = await saveReport(request, unique('Printed'), definition);
    reports.push(id);
    return id;
  }
  const menu = (page: Page) => page.getByTestId('kn-report-download');
  const item = (page: Page, key: string) => page.getByTestId(`kn-report-download-${key}`);
  const notice = (page: Page) => page.locator('[data-testid="kn-report-notice"][data-key="file"]');
  /** The body of each request that asks for a file or changes one. */
  function asked(page: Page): Json[] {
    const sent: Json[] = [];
    page.on('request', (request) => {
      if (!/\/api\/report-files(\/[^/]+)?$/.test(new URL(request.url()).pathname) || request.method() === 'GET') return;
      sent.push({ method: request.method(), ...(request.postDataJSON() as { data?: { attributes: Json } } | null)?.data?.attributes });
    });
    return sent;
  }

  test('the menu, by permission, slow becomes mail', async ({ page, request }) => {
    test.setTimeout(120_000);
    const definition = byRegion(deals);
    (definition.datasets as Json[]).push({ key: 'each', title: 'Each deal', collection: deals.name, kind: 'records', fields: [{ key: 'title', field: 'title' }] });
    const id = await saved(request, definition);
    await shareWithMember(request, id);
    const sent = asked(page);
    await signIn(page, true);
    await page.goto(reportPath(id));
    await expect(page.getByTestId('view-node-total')).toContainText('35');
    await page.getByTestId('kn-report-parameters').getByRole('combobox', { name: 'Stage' }).selectOption('won');
    await expect(page.getByTestId('view-node-total')).toContainText('20');

    // The member may not export records: the list has no CSV, and the menu says why.
    await menu(page).click();
    await expect(item(page, 'csv:each')).toHaveAttribute('aria-disabled', 'true');
    await expect(item(page, 'csv:each')).toContainText('You need permission to export records.');
    // An open menu hides the rest of the page, so what is checked is the menu.
    expect(await axeFindings(page, '[role="menu"]')).toEqual([]);
    const download = page.waitForEvent('download');
    await item(page, 'csv:deals').click();
    const file = await download;
    expect(file.suggestedFilename()).toMatch(/^Printed.* \d{4}-\d{2}-\d{2}\.csv$/);
    // What was chosen on the page is what the file is of.
    const text = await readFile((await file.path()) as string, 'utf8');
    expect(text).toContain('North');
    expect(text).not.toContain('South');
    expect(sent[0]).toMatchObject({ method: 'POST', format: 'csv', dataset: 'deals', parameters: { stage: 'won' } });

    // One that takes longer than ten seconds is mailed, unless the reader stays.
    let slow = true;
    await page.route(/\/api\/report-files\/[^/]+$/, async (route) => {
      if (!slow) return route.continue();
      const reply = await route.fetch();
      const body = (await reply.json().catch(() => null)) as { data?: { attributes: Json } } | null;
      if (body?.data === undefined) return route.fulfill({ response: reply });
      const { name: _name, bytes: _bytes, ...attributes } = body.data.attributes;
      const text = JSON.stringify({ ...body, data: { ...body.data, attributes: { ...attributes, status: 'running', mailed: false } } });
      return route.fulfill({ response: reply, body: text, headers: { ...reply.headers(), 'content-length': String(Buffer.byteLength(text)) } });
    });
    sent.length = 0;
    await menu(page).click();
    await item(page, 'pdf').click();
    await expect(notice(page)).toContainText('Making your file…');
    await expect(notice(page)).toContainText("Still working. We'll email it to you.", { timeout: 20_000 });
    expect(sent.map(({ method, emailMe }) => [method, emailMe])).toEqual([['POST', undefined], ['PATCH', true]]);
    await notice(page).getByRole('button', { name: 'Wait here instead' }).click();
    await expect(notice(page)).toContainText('Making your file…');
    await expect.poll(() => sent.at(-1)).toMatchObject({ method: 'PATCH', emailMe: false });

    // Who may not export has no menu, and no line about it after a print.
    slow = false;
    await page.route(/\/api\/me\?/, async (route) => {
      const reply = await route.fetch();
      const text = (await reply.text()).replace(/"EXPORT_REPORTS":\s*true/g, '"EXPORT_REPORTS":false');
      return route.fulfill({ response: reply, body: text, headers: { ...reply.headers(), 'content-length': String(Buffer.byteLength(text)) } });
    });
    await page.goto(reportPath(id));
    await expect(page.getByTestId('view-node-total')).toContainText('35');
    await expect(menu(page)).toHaveCount(0);
    await page.evaluate(() => window.dispatchEvent(new Event('beforeprint')));
    await expect(page.getByTestId('kn-report-print')).toHaveCount(0);
  });

  test('a mailed link offers the file, and email only says so', async ({ page, request }) => {
    const id = await saved(request, byRegion(deals));
    const sent = asked(page);
    await signIn(page);
    await page.goto(reportPath(id));
    await menu(page).click();
    await item(page, 'email').click();
    await expect(notice(page)).toContainText("Making the PDF. We'll email it to you.");
    expect(sent[0]).toMatchObject({ method: 'POST', format: 'pdf', emailMe: true });

    const made = await api(request, 'POST', '/api/report-files', { data: {
      type: 'report-files', attributes: { format: 'xlsx' }, relationships: { report: { data: { type: 'reports', id } } },
    } });
    expect(made.status, JSON.stringify(made.body)).toBe(202);
    await page.goto(reportPath(id, `?file=${String(resource(made.body).id)}`));
    await expect(notice(page)).toContainText('is ready.', { timeout: 30_000 });
    const download = page.waitForEvent('download');
    await notice(page).getByRole('button', { name: 'Download' }).click();
    expect((await download).suggestedFilename()).toMatch(/\.xlsx$/);
  });

  test('the PDF tab', async ({ page, request }) => {
    test.setTimeout(120_000);
    const id = await saved(request, byRegion(deals));
    await signIn(page);
    await page.goto(editReport(id));
    const builder = new Builder(page);
    await builder.opened();
    await page.getByRole('tab', { name: 'PDF' }).click();
    const pages = builder.part('pdf-pages').getByRole('img');
    await expect(pages).toHaveCount(1, { timeout: 30_000 });
    const shape = () => pages.first().evaluate((image: HTMLImageElement) => image.naturalWidth > image.naturalHeight);
    expect(await shape()).toBe(false);
    await builder.part('pdf-orientation').selectOption({ label: 'Landscape' });
    await expect.poll(shape, { timeout: 30_000 }).toBe(true);
    await builder.part('pdf-size').selectOption({ label: 'A3' });

    // The second block starts a page of its own: two pages.
    const second = builder.outline().nth(1);
    const name = (await second.innerText()).split('\n')[0] as string;
    await second.locator('xpath=..').getByRole('button').last().click();
    await page.getByTestId('kn-report-builder-outline-break').click();
    await builder.said(`${name} starts on a new page`);
    await expect(builder.part('break')).toHaveCount(1);
    await expect(pages).toHaveCount(2, { timeout: 30_000 });
    for (const colorScheme of ['light', 'dark'] as const) {
      await page.emulateMedia({ colorScheme });
      expect(await axeFindings(page)).toEqual([]);
    }
    await builder.save();
    const definition = (resource((await api(request, 'GET', `/api/reports/${id}`)).body).attributes as Json).definition as { paper?: Json };
    expect(definition.paper).toMatchObject({ size: 'A3', orientation: 'landscape' });
    expect((definition.paper?.breakBefore as string[]).length).toBe(1);
  });
});
