/**
 * Kn-dev spec p11/06 R13, R24, R27–R30: "Schedule and deliver", "Runs and deliveries" and the Scheduled
 * tab, in the real shell. Who gets what, and what a mail holds, are acceptance/api's
 * `schedules.spec.ts` and acceptance/automation's `report-delivery.spec.ts`.
 */
import type { APIRequestContext, Locator, Page } from '@playwright/test';
import { forSlice } from '../support/slices';
import { api, attributes, expect, signIn, test, type Json } from '../support/runtime';
import { idOf, jsonapi, memberToken, rows, unique, type OwnedCollection } from '../support/config';
import { axeFindings, byRegion, dropDeals, dropReports, makeDeals, memberId, reportPath, saveReport, shareWithMember } from '../support/reports';
import { shellPath } from '../support/routing';

const SCHEDULES = '/api/report-schedules';
/** Once in four years: nothing comes due while a case runs. */
const RARELY = { cron: '0 3 29 2 *', timeZone: 'Europe/Berlin' };

const part = (page: Page, name: string): Locator => page.getByTestId(`kn-report-schedule-${name}`);
const list = (page: Page, name: string): Locator => page.getByTestId(`kn-report-schedules-${name}`);
const schedulePath = (report: string) => reportPath(report, '/schedule');
const runsPath = (schedule: string) => shellPath(`/app/reports/schedules/${schedule}`);

/** Tabs until `target` has the focus, as a person does. */
async function tabTo(page: Page, target: Locator): Promise<void> {
  for (let n = 0; n < 120; n += 1) {
    if (await target.evaluate((element) => element === document.activeElement)) return;
    await page.keyboard.press('Tab');
  }
  throw new Error(`not in the tab order: ${String(target)}`);
}

test.describe('P11.06 a report on a schedule', forSlice('p11/06'), () => {
  let deals: OwnedCollection;
  const reports: string[] = [];
  const schedules: string[] = [];

  test.beforeAll(async ({ playwright }) => {
    test.setTimeout(180_000);
    const request = await playwright.request.newContext();
    deals = await makeDeals(request);
    await request.dispose();
  });
  test.afterAll(async ({ playwright }) => {
    const request = await playwright.request.newContext();
    for (const id of schedules) await api(request, 'DELETE', `${SCHEDULES}/${id}`);
    await dropReports(request, reports);
    if (deals !== undefined) await dropDeals(request, deals);
    await request.dispose();
  });

  async function saved(request: APIRequestContext, title = unique('Sent')): Promise<{ id: string; title: string }> {
    const id = await saveReport(request, title, byRegion(deals));
    reports.push(id);
    return { id, title };
  }
  async function scheduled(request: APIRequestContext, report: string, values: Json = {}): Promise<string> {
    const made = await api(request, 'POST', SCHEDULES, jsonapi('report-schedules', { ...RARELY, channels: ['in-app'], ...values },
      { report: { data: { type: 'reports', id: report } } }));
    expect(made.status, JSON.stringify(made.body)).toBe(201);
    schedules.push(idOf(made));
    return idOf(made);
  }
  const stored = async (request: APIRequestContext, id: string): Promise<Json> =>
    attributes((await api(request, 'GET', `${SCHEDULES}/${id}`)).body);

  test('a schedule by keyboard', async ({ page, request }) => {
    test.setTimeout(120_000);
    const { id, title } = await saved(request);
    await signIn(page);
    await page.goto(reportPath(id));
    const open = page.locator('[data-testid="kn-report-action"][data-key="schedule"]');
    await expect(open).toBeVisible({ timeout: 30_000 });
    await tabTo(page, open);
    await page.keyboard.press('Enter');

    // What a new one begins with: each Monday at eight, to oneself, by mail and in the inbox.
    await expect(part(page, 'next').getByRole('listitem')).toHaveCount(3, { timeout: 30_000 });
    await expect(part(page, 'at')).toHaveValue('08:00');
    await expect(part(page, 'weekday-1')).toHaveAttribute('aria-pressed', 'true');
    await expect(part(page, 'recipient')).toHaveCount(1);
    await expect(part(page, 'channel-email')).toBeChecked();
    await expect(part(page, 'channel-in-app')).toBeChecked();
    expect(await axeFindings(page)).toEqual([]);

    await tabTo(page, part(page, 'weekday-3'));
    await page.keyboard.press('Space');
    await expect(part(page, 'weekday-3')).toHaveAttribute('aria-pressed', 'true');
    await tabTo(page, part(page, 'start'));
    await page.keyboard.press('Enter');

    await expect(page).toHaveURL(/\/app\/reports\/schedules\/[^/]+$/);
    await expect(part(page, 'state')).toHaveText('On');
    const made = rows((await api(request, 'GET', `${SCHEDULES}?page[size]=100`)).body)
      .filter((row) => JSON.stringify(row.relationships).includes(id));
    expect(made).toHaveLength(1);
    schedules.push(String(made[0]?.id));
    expect(made[0]?.attributes).toMatchObject({ cron: '0 8 * * 1,3', active: true, data: 'own', channels: ['email', 'in-app'] });
    await expect(page.getByRole('heading', { level: 1 })).toContainText(title);
  });

  test('the picture and a test message', async ({ page, request }) => {
    test.setTimeout(120_000);
    const { id, title } = await saved(request);
    await signIn(page);
    await page.goto(schedulePath(id));
    const picture = part(page, 'picture');
    await expect(picture).toContainText(title, { timeout: 30_000 });
    // All deals, and the won ones once that is the value it is sent with.
    const total = picture.getByTestId('view-node-total');
    await expect(total).toContainText('35');
    await part(page, 'value-stage').selectOption({ label: 'Won' });
    await expect(total).toContainText('20');
    await part(page, 'file-pdf').check();
    await expect(part(page, 'attached')).toContainText('PDF');

    const sent = page.waitForResponse((reply) => reply.request().method() === 'POST' && new URL(reply.url()).pathname.endsWith('/api/report-schedule-runs'));
    await part(page, 'test').click();
    const answer = await sent;
    expect(answer.status(), await answer.text()).toBe(202);
    await expect(page.getByText('A test is on its way to you.')).toBeVisible();
    // A test makes no schedule.
    const all = rows((await api(request, 'GET', `${SCHEDULES}?page[size]=100`)).body);
    expect(all.filter((row) => JSON.stringify(row.relationships).includes(id))).toEqual([]);
  });

  test('runs and deliveries, send now, pause', async ({ page, request }) => {
    test.setTimeout(120_000);
    const { id } = await saved(request);
    const schedule = await scheduled(request, id);
    await signIn(page);
    await page.goto(runsPath(schedule));
    await expect(part(page, 'no-runs')).toBeVisible({ timeout: 30_000 });
    await part(page, 'send-now').click();
    const run = part(page, 'run');
    await expect(run).toHaveCount(1);
    await expect(run).toContainText('Done', { timeout: 60_000 });
    await run.getByRole('button').click();
    await expect(part(page, 'delivery')).toHaveCount(1);
    await expect(part(page, 'delivery')).toContainText('Sent', { timeout: 30_000 });
    expect(await axeFindings(page)).toEqual([]);

    await part(page, 'pause').click();
    await expect(part(page, 'state')).toHaveText('Paused');
    await expect(part(page, 'paused')).toContainText('You paused it.');
    expect(await stored(request, schedule)).toMatchObject({ active: false, pausedReason: 'byOwner' });
    await part(page, 'resume').click();
    await expect(part(page, 'state')).toHaveText('On');
    expect(await stored(request, schedule)).toMatchObject({ active: true });
  });

  test('the Scheduled tab: what I send, what I get, and Stop', async ({ page, browser, request }) => {
    test.setTimeout(120_000);
    const { id, title } = await saved(request);
    await shareWithMember(request, id);
    const schedule = await scheduled(request, id, { recipients: [{ kind: 'user', id: await memberId(request) }] });
    const scheduledTab = async (who: Page): Promise<void> => {
      await who.goto(shellPath('/app/reports'));
      await who.getByRole('tab', { name: 'Scheduled' }).click();
      await expect(who.getByTestId('kn-report-schedules')).toBeVisible({ timeout: 30_000 });
    };
    await signIn(page);
    await scheduledTab(page);
    await expect(list(page, 'row').filter({ hasText: title })).toHaveCount(1);
    expect(await axeFindings(page)).toEqual([]);

    const context = await browser.newContext();
    try {
      const theirs = await context.newPage();
      await signIn(theirs, true);
      await scheduledTab(theirs);
      const got = list(theirs, 'subscription').filter({ hasText: title });
      await expect(got).toHaveCount(1);
      await got.getByTestId('kn-report-schedules-stop').click();
      await expect(got).toHaveAttribute('data-stopped', 'true');
      await expect(got).toContainText('You stopped it.');
      const kept = rows((await api(request, 'GET', '/api/report-subscriptions', undefined, { token: memberToken() })).body);
      expect(kept.find((row) => row.id === schedule)?.attributes).toMatchObject({ stopped: true });
      expect(await axeFindings(theirs)).toEqual([]);
    } finally {
      await context.close();
    }
  });

  test('on a phone nothing scrolls sideways', async ({ page, request }) => {
    test.setTimeout(120_000);
    await page.setViewportSize({ width: 375, height: 812 });
    const { id, title } = await saved(request, `${unique('Sent')} with a title that needs more than one line of a phone`);
    const schedule = await scheduled(request, id, { attach: [{ format: 'pdf' }] });
    await signIn(page);
    const fits = async (): Promise<void> => {
      await expect.poll(() => page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth)).toBeLessThanOrEqual(0);
      expect(await axeFindings(page)).toEqual([]);
    };
    await page.goto(shellPath(`/app/reports/schedules/${schedule}/edit`));
    await expect(part(page, 'picture').getByTestId('view-node-total')).toContainText('35', { timeout: 30_000 });
    // Saving stays in reach however long the form is.
    await expect(part(page, 'start')).toBeInViewport();
    await fits();
    await page.goto(runsPath(schedule));
    await expect(part(page, 'words')).toBeVisible({ timeout: 30_000 });
    await fits();
    await page.goto(shellPath('/app/reports'));
    await page.getByRole('tab', { name: 'Scheduled' }).click();
    await expect(list(page, 'row').filter({ hasText: title })).toHaveCount(1, { timeout: 30_000 });
    await fits();
    await page.goto(shellPath('/app/reports/schedules'));
    await expect(list(page, 'registration').filter({ hasText: title })).toHaveCount(1, { timeout: 30_000 });
    await fits();
  });
});
