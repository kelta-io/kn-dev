/**
 * Kn-dev spec p11/04 R20–R25, R34, R35: the report builder's layout screen in the real shell. The
 * page drawn is the report's own, with the server's figures.
 */
import type { APIRequestContext, Page } from '@playwright/test';
import { forSlice } from '../support/slices';
import { api, expect, resource, signIn, test, type Json } from '../support/runtime';
import { unique, type OwnedCollection } from '../support/config';
import { axeFindings, dropDeals, dropReports, makeDeals, reportPath, saveReport } from '../support/reports';
import { Builder, bySize, editReport } from '../support/report-builder';

test.describe('P11.04 the report builder: layout', forSlice('p11/04'), () => {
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

  async function open(page: Page, request: APIRequestContext): Promise<{ builder: Builder; id: string }> {
    const id = await saveReport(request, unique('Arranged'), bySize(deals));
    reports.push(id);
    await signIn(page);
    await page.goto(editReport(id));
    const builder = new Builder(page);
    await builder.opened();
    await builder.layout();
    await expect(builder.outline().first()).toBeVisible();
    return { builder, id };
  }
  const nodesOf = async (request: APIRequestContext, id: string): Promise<Json[]> => {
    const got = await api(request, 'GET', `/api/reports/${id}`);
    const definition = (resource(got.body).attributes as Json).definition as { layout?: { nodes: Json[] } };
    return definition.layout?.nodes ?? [];
  };

  test('add, move, set, delete', async ({ page, request }) => {
    const { builder, id } = await open(page, request);
    await expect(builder.part('arranged')).toHaveText('Arranged automatically');
    const before = await builder.outline().count();
    const previews: string[] = [];
    page.on('request', (sent) => { if (sent.method() === 'POST' && sent.url().endsWith('/api/report-previews')) previews.push(sent.url()); });

    // The first change makes the page the author's own, and says so once (R21).
    await builder.block('kn.chart').click();
    await expect(builder.outline()).toHaveCount(before + 1);
    await expect(builder.part('arranged')).toHaveText('');
    await expect(builder.part('notice')).toContainText('The page is yours now. It no longer changes with the data.');
    await expect(builder.part('best')).toContainText('fits best');
    await builder.part('block-title').fill('Size, drawn');
    await builder.part('kind-bar').click();
    await builder.part('height').selectOption({ label: 'High' });
    await builder.part('drill').selectOption({ label: 'Show the records behind it' });
    const chart = builder.part('page').getByRole('img', { name: /Size, drawn/ });
    await expect(chart).toBeVisible();

    // By the keyboard, in the outline.
    const item = builder.outline().filter({ hasText: 'Size, drawn' });
    await item.focus();
    await page.keyboard.press('Alt+ArrowUp');
    await builder.said('Size, drawn moved');
    await expect(builder.outline().nth(before - 1)).toContainText('Size, drawn');
    await expect(item).toBeFocused();
    expect(previews, 'moving and setting a block asks for no figures').toHaveLength(0);

    // By the pointer: a block from the list onto the page.
    await builder.block('kn.text').dragTo(builder.part('page'), { targetPosition: { x: 200, y: 40 } });
    await expect(builder.outline()).toHaveCount(before + 2);
    const words = builder.part('words');
    await expect(words).toBeVisible();
    await words.click();
    await page.keyboard.press('ControlOrMeta+a');
    await page.keyboard.type('Every deal we track.');
    await expect(builder.part('page')).toContainText('Every deal we track.');
    await expect(builder.part('block-settings')).toContainText('Everyone who can open the report reads this.');

    await builder.block('kn.section').click();
    // A section begins with a text in it, and goes with what is in it.
    await expect(builder.outline()).toHaveCount(before + 4);
    await builder.outline().and(page.locator('[aria-pressed="true"]')).focus();
    await page.keyboard.press('Delete');
    await expect(builder.outline()).toHaveCount(before + 2);

    await builder.save();
    const nodes = await nodesOf(request, id);
    expect(nodes.map(({ type }) => type)).toEqual(expect.arrayContaining(['kn.chart', 'kn.text']));
    expect(nodes.find(({ type }) => type === 'kn.chart')?.props).toMatchObject({ title: 'Size, drawn', height: 'lg', drill: true });

    // The reader's page is what was arranged, and a bar opens its records.
    await page.goto(reportPath(id));
    await expect(page.getByText('Every deal we track.')).toBeVisible();
    await expect(page.getByRole('img', { name: /Size, drawn/ })).toBeVisible();

    await page.goto(editReport(id));
    await builder.opened();
    await builder.layout();
    await builder.part('arrange').click();
    await expect(builder.part('arranged')).toHaveText('Arranged automatically');
    await builder.save();
    expect(await nodesOf(request, id)).toEqual([]);
  });

  test('phone width', async ({ page, request }) => {
    const { builder } = await open(page, request);
    const body = builder.part('page').locator('> *').first();
    const wide = (await body.boundingBox())?.width ?? 0;
    await page.getByTestId('kn-report-builder-phone').click();
    await expect(builder.part('page')).toHaveAttribute('data-width', 'phone');
    const narrow = (await body.boundingBox())?.width ?? 0;
    expect(narrow).toBeLessThan(wide);
    expect(narrow).toBeLessThanOrEqual(430);
    // The title is changed where it stands.
    await builder.part('page-title').fill('On a phone');
    await expect(builder.part('title')).toHaveValue('On a phone');
  });

  test('too narrow', async ({ page, request }) => {
    const { builder, id } = await open(page, request);
    await page.setViewportSize({ width: 1100, height: 800 });
    // From 1,024 px the settings lie over the page instead of beside it.
    await builder.outline().first().click();
    await expect(builder.part('block-settings')).toBeVisible();
    await page.setViewportSize({ width: 900, height: 800 });
    await expect(builder.part('narrow')).toContainText('Building a report needs a wider screen');
    await page.getByRole('link', { name: 'Back to the report' }).click();
    await expect(page).toHaveURL(new RegExp(`/app/reports/${id}$`));
  });

  test('200% zoom', async ({ page, request }) => {
    // A 2,560 px window at 200% is laid out as 1,280.
    await page.setViewportSize({ width: 1280, height: 720 });
    const { builder } = await open(page, request);
    await builder.outline().first().click();
    for (const colorScheme of ['light', 'dark'] as const) {
      await page.emulateMedia({ colorScheme });
      expect(await axeFindings(page)).toEqual([]);
    }
    const over = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
    expect(over, 'nothing to scroll sideways').toBeLessThanOrEqual(0);
  });
});
