/**
 * Kn-dev spec p11/07 §6: reports on other pages, in the real shell: a block on a page, the Reports tab of a
 * record, Home for everyone, a report begun from a list, a figure saved as a metric, a copy of a workspace
 * report, the search dialog, the page Reporting and the audit filter. A person's own reports on Home are
 * `workspace-home.spec.ts`; the API is acceptance/api's `places.spec.ts`.
 */
import type { APIRequestContext, Browser, Locator, Page } from '@playwright/test';
import { onOwnProfile, type OwnProfile } from '../../support/own-profile';
import { forSlice } from '../support/slices';
import { api, attributes, definition, expect, object, required, resource, signIn, test, type Json } from '../support/runtime';
import { attrs, createCollection, createRecord, dropRow, memberToken, rows, unique, type OwnedCollection } from '../support/config';
import { Owned, makeRoute, makeView, routeRow, segment, shellPath } from '../support/routing';
import { axeFindings, byRegion, dropDeals, dropReports, makeDeals, publish, reportPath, runsOf, saveReport } from '../support/reports';
import { drafts, options } from '../support/report-ai';
import { Builder, bySize, editReport } from '../support/report-builder';

const all = { canRead: true, canCreate: true, canEdit: true, canDelete: true };
const node = (id: string, type: string, props: Json, children?: Json[]): Json => ({
  kind: 'component', id, type, componentVersion: '1.0.0', props, slots: children === undefined ? {} : { children }, events: {},
});
/** The regions named by a report, which hold it. */
const region = (page: Page, title: string): Locator => page.getByRole('region', { name: title, exact: true });
/** Each request's path and query, as it is sent. */
const asked = (page: Page): string[] => {
  const seen: string[] = [];
  page.on('request', (sent) => { const url = new URL(sent.url()); seen.push(`${url.pathname}${decodeURIComponent(url.search)}`); });
  return seen;
};
const total = (within: Locator): Locator => within.getByTestId('view-node-total');

test.describe('P11.07 reports in other places', forSlice('p11/07'), () => {
  let deals: OwnedCollection;
  let sites: OwnedCollection;
  let jobs: OwnedCollection;
  let north = '';
  let south = '';
  const reports: string[] = [];
  let owned: Owned;

  test.beforeAll(async ({ playwright }) => {
    test.setTimeout(240_000);
    const request = await playwright.request.newContext();
    deals = await makeDeals(request);
    sites = await createCollection(request, [{ name: 'name', type: 'STRING' }], all, { canRead: true });
    jobs = await createCollection(request, [
      { name: 'title', type: 'STRING' }, { name: 'site', type: 'LOOKUP', referenceCollectionId: sites.id },
    ], all, { canRead: true });
    // The list's search reads the field records are shown by.
    const shown = await api(request, 'PATCH', `/api/collections/${jobs.id}`, { data: { type: 'collections', id: jobs.id, attributes: {},
      relationships: { displayFieldId: { data: { type: 'fields', id: String(jobs.fields?.title) } } } } }, { timeout: 30_000 });
    expect(shown.status, JSON.stringify(shown.body)).toBe(200);
    north = await createRecord(request, sites.name, { name: 'North' });
    south = await createRecord(request, sites.name, { name: 'South' });
    for (const [title, site] of [['Anvil', north], ['Bellows', north], ['Chisel', south]] as const) {
      await createRecord(request, jobs.name, { title }, { site: { data: { type: sites.name, id: site } } });
    }
    await request.dispose();
  });
  test.afterAll(async ({ playwright }) => {
    test.setTimeout(120_000);
    const request = await playwright.request.newContext();
    await dropReports(request, reports);
    for (const each of [jobs, sites, deals]) if (each !== undefined) await dropDeals(request, each);
    await request.dispose();
  });
  test.beforeEach(({ request }) => { owned = new Owned(request); });
  test.afterEach(async () => { await owned.drop(); });

  /** A workspace report; its page name and its id. */
  async function workspace(request: APIRequestContext, title: string, shown: Json): Promise<{ id: string; name: string; title: string }> {
    const id = await saveReport(request, title, shown);
    reports.push(id);
    await publish(request, id);
    return { id, name: String(attributes((await api(request, 'GET', `/api/reports/${id}`)).body).name), title };
  }
  /** How many jobs a site has. */
  const ofSite = (label = 'Jobs'): Json => ({
    schemaVersion: 1,
    parameters: [{ key: 'site', type: 'reference', label: 'Site', collection: sites.name }],
    datasets: [{ key: 'd', title: label, collection: jobs.name, filter: { all: [{ field: 'site', op: 'eq', value: { param: 'site' } }] }, values: [{ key: 'n', fn: 'count' }] }],
    layout: { nodes: [{ kind: 'component', id: 'total', type: 'kn.stat', componentVersion: '1.0.0', props: { label, value: { $source: 'd', path: ['total', 'n'] } } }] },
  });
  async function pageOf(request: APIRequestContext, nodes: Json[]): Promise<string> {
    const view = await makeView(request, owned, definition([node('page', 'kn.page', {}, nodes)]));
    return shellPath((await makeRoute(request, owned, routeRow(`/app/${segment()}`, { kind: 'view', ref: view.name }))).path);
  }
  async function asMember(browser: Browser, use: (page: Page) => Promise<void>): Promise<void> {
    const context = await browser.newContext();
    const page = await context.newPage();
    await signIn(page, true);
    await use(page);
    await context.close();
  }

  test('a report on a page: two readers, two blocks, a missing route value, a portal user, a failed run', async ({ page, request, browser }) => {
    test.setTimeout(150_000);
    const [sizes, sited] = [await workspace(request, unique('Sizes'), byRegion(deals)), await workspace(request, unique('Of a site'), ofSite())];
    const path = await pageOf(request, [
      node('header', 'kn.page-header', { title: 'Numbers' }),
      node('whole', 'kn.report', { report: sizes.name }),
      node('won', 'kn.report', { report: sizes.name, parameters: { stage: 'won' }, blocks: ['total'] }),
      node('none', 'kn.report', { report: sited.name, parameters: { site: { $route: 'site' } } }),
    ]);
    const reads = asked(page);
    const runs = runsOf(page);
    await signIn(page);
    await page.goto(path);
    const blocks = region(page, sizes.title);
    await expect(blocks).toHaveCount(2, { timeout: 30_000 });
    await expect(total(blocks.first())).toContainText('35', { timeout: 30_000 });
    await expect(blocks.first().getByRole('grid')).toContainText('North');
    await expect(total(blocks.nth(1))).toContainText('20');
    await expect(blocks.nth(1).getByRole('grid')).toHaveCount(0);
    // Without its site it draws nothing, never every job.
    await expect(page.getByText(sited.title)).toHaveCount(0);
    expect(runs).toHaveLength(2);
    expect(runs.every((run) => run.maxAgeSeconds === 900 && run.summary === undefined)).toBe(true);
    expect(reads.filter((each) => each.includes('/api/reports?'))).toHaveLength(1);
    expect(reads.some((each) => /report-(options|files|subscriptions|summaries)/.test(each))).toBe(false);
    await expect(blocks.first().getByTestId('kn-report-embed-line')).toContainText('Updated');
    await expect(blocks.first().getByRole('button')).toHaveCount(0);
    expect(await axeFindings(page)).toEqual([]);
    await blocks.nth(1).getByTestId('kn-report-embed-open').click();
    await expect(page).toHaveURL(new RegExp(`/app/reports/${sizes.id}\\?.*stage=won`));

    // Another reader gets figures of their own.
    await asMember(browser, async (theirs) => {
      await theirs.goto(path);
      await expect(total(region(theirs, sizes.title).first())).toContainText('35', { timeout: 30_000 });
      // A run that fails says so, and can be tried again.
      await theirs.route('**/api/report-runs', (route) => route.fulfill({ status: 500, contentType: 'application/vnd.api+json', body: '{"errors":[{"status":"500","title":"x"}]}' }));
      await theirs.reload();
      const failed = region(theirs, sizes.title).first();
      await expect(failed.getByRole('alert')).toContainText("The report didn't load.", { timeout: 30_000 });
      await theirs.unroute('**/api/report-runs');
      await failed.getByRole('button', { name: /again|Retry/ }).click();
      await expect(total(failed)).toContainText('35', { timeout: 30_000 });
    });
    // What the block asks for first: for a portal user there is no such report (R3).
    const portal = await api(request, 'GET', `/api/reports?filter[name][eq]=${sizes.name}`, undefined, { token: required('PORTAL_TOKEN') });
    expect(portal.status === 403 || rows(portal.body).length === 0, JSON.stringify(portal.body)).toBe(true);
  });

  test('a record page with no report makes one request, the next one none', async ({ page, request }) => {
    const made = [await createRecord(request, deals.name, { title: 'x', region: 'North', stage: 'lost', size: 0 }),
      await createRecord(request, deals.name, { title: 'y', region: 'North', stage: 'lost', size: 0 })];
    const reads = asked(page);
    const near = (): string[] => reads.filter((each) => each.includes('filter[forCollection]'));
    const opened = async (id: string): Promise<void> => {
      await page.locator(`a[href$="/${id}"]`).first().click();
      await expect(page).toHaveURL(new RegExp(`/${id}$`));
      await expect(page.getByTestId('field-values')).toBeVisible({ timeout: 30_000 });
    };
    await signIn(page);
    await page.goto(shellPath(`/app/o/${deals.name}`));
    await opened(made[0]);
    await expect.poll(() => near().length).toBe(1);
    await expect(page.getByRole('tab', { name: 'Reports' })).toHaveCount(0);
    await page.goBack();
    await opened(made[1]);
    await page.waitForTimeout(1_000);
    expect(near()).toHaveLength(1);
    for (const id of made) await dropRow(request, `/api/${deals.name}/${id}`);
  });

  test('the tab, the report run last, others open filtered, ask does not send the record', async ({ page, request }) => {
    test.setTimeout(120_000);
    const [one, two] = [await workspace(request, unique('A first'), ofSite('First')), await workspace(request, unique('B second'), ofSite('Second'))];
    const run = await api(request, 'POST', '/api/report-runs', { data: { type: 'report-runs', attributes: {}, relationships: { report: { data: { type: 'reports', id: two.id } } } } });
    expect(run.status, JSON.stringify(run.body)).toBe(201);
    await options(page, { ask: true, summaries: false, missing: [] });
    const asked: Json[] = [];
    await drafts(page, () => ({ status: 'running' }));
    page.on('request', (sent) => {
      if (sent.method() === 'POST' && sent.url().includes('/api/report-drafts')) asked.push(sent.postDataJSON() as Json);
    });
    await signIn(page);
    await page.goto(shellPath(`/app/o/${sites.name}/${north}`));
    const tab = page.getByRole('tab', { name: 'Reports' });
    await expect(tab).toBeVisible({ timeout: 30_000 });
    // Last, and the page stays where it was.
    await expect(page.getByRole('tab').last()).toHaveText('Reports');
    await expect(page.getByRole('tab').first()).toHaveAttribute('aria-selected', 'true');
    await tab.click();
    const place = page.getByTestId('kn-record-reports');
    await expect(total(region(page, two.title))).toContainText('2', { timeout: 30_000 });
    expect(await axeFindings(page)).toEqual([]);
    const other = place.getByTestId('kn-record-reports-link').filter({ hasText: one.title });
    await expect(other).toHaveAttribute('href', new RegExp(`/app/reports/${one.id}\\?.*${north}`));
    await place.getByTestId('kn-report-ask-input').fill('How many jobs are late?');
    await place.getByTestId('kn-report-ask-submit').click();
    await expect(page).toHaveURL(/\/app\/report-drafts\//);
    expect((asked[0]?.data as Json).attributes).toMatchObject({ about: { collection: sites.name } });
    expect(JSON.stringify(asked)).not.toContain(north);
    // An address that names the tab waits for it.
    await page.goto(shellPath(`/app/o/${sites.name}/${south}?tab=reports`));
    await expect(total(page.getByTestId('kn-record-reports'))).toContainText('1', { timeout: 30_000 });
  });

  test('an administrator puts one on Home for everyone', async ({ page, request, browser }) => {
    const report = await workspace(request, unique('For everyone'), byRegion(deals));
    const view = await makeView(request, owned, definition([node('page', 'kn.page', {}, [
      node('header', 'kn.page-header', { title: 'Home' }), node('everyone', 'kn.report', { report: report.name, compact: true })])]));
    const seeded = rows((await api(request, 'GET', '/api/ui-routes?filter[name][eq]=core.app.home')).body)[0];
    expect(seeded).toBeDefined();
    const route = await makeRoute(request, owned, routeRow(`/app/${segment()}`, { kind: 'view', ref: view.name }));
    await signIn(page);
    await page.goto(shellPath(route.path));
    await expect(total(region(page, report.title))).toContainText('35', { timeout: 30_000 });
    await asMember(browser, async (theirs) => {
      await theirs.goto(shellPath(route.path));
      await expect(total(region(theirs, report.title))).toContainText('35', { timeout: 30_000 });
    });
  });

  test('from a list, an unsaved report is kept', async ({ page }) => {
    test.setTimeout(120_000);
    const builder = new Builder(page);
    await signIn(page);
    await page.goto(shellPath(`/app/o/${jobs.name}`));
    const begin = page.getByTestId('report-on-list');
    await expect(begin).toBeVisible({ timeout: 30_000 });
    await page.getByRole('searchbox').first().fill('Anvil');
    await expect(page.getByRole('row')).toHaveCount(2);
    // The words searched for are no part of a report, and it says so first.
    await begin.click();
    const left = page.getByTestId('report-left-out');
    await expect(left.getByRole('listitem')).toHaveText(['The search for “Anvil”']);
    await page.getByTestId('report-left-out-go').click();
    await builder.opened();
    await expect(await builder.settled()).toContainText('3');
    await expect(page).toHaveURL(/\/app\/reports\/new/);
    // Changed and left unsaved: the next one asks before it takes its place.
    await builder.field('title').click();
    await expect(builder.part('undo')).toBeEnabled();
    await page.waitForTimeout(1_500);
    await page.goto(shellPath(`/app/o/${deals.name}`));
    await begin.click();
    await expect(page.getByTestId('kn-edit-draft')).toBeVisible({ timeout: 30_000 });
  });

  test('save as metric', async ({ page, request }) => {
    const name = `acc_${unique('m').replaceAll('-', '_')}`.slice(0, 60);
    const id = await saveReport(request, unique('Metric'), bySize(deals));
    reports.push(id);
    await signIn(page);
    await page.goto(editReport(id));
    const builder = new Builder(page);
    await builder.opened();
    await builder.chips('values').first().click();
    await builder.part('save-metric').click();
    await builder.part('metric-label').fill('Deal size');
    await builder.part('metric-name').fill(name);
    await builder.part('metric-save').click();
    await builder.part('metric-use').click();
    await builder.save();
    const kept = attributes((await api(request, 'GET', `/api/reports/${id}`)).body).definition as Json;
    expect(JSON.stringify(kept)).toContain(`"metric":"${name}"`);
    const metric = rows((await api(request, 'GET', `/api/metrics?filter[name][eq]=${name}`)).body)[0];
    expect(attrs(metric as Json)).toMatchObject({ displayName: 'Deal size' });
    await dropReports(request, [id]);
    await dropRow(request, `/api/metrics/${String(metric?.id)}`);
  });

  test('save a copy of a workspace report', async ({ request, browser }) => {
    const report = await workspace(request, unique('Template'), byRegion(deals));
    await asMember(browser, async (page) => {
      await page.goto(reportPath(report.id));
      await expect(page.getByTestId('kn-report-title')).toHaveText(report.title, { timeout: 30_000 });
      const made = page.waitForResponse((reply) => reply.request().method() === 'POST' && /\/api\/report(s|-copies)$/.test(new URL(reply.url()).pathname));
      await page.getByRole('button', { name: 'Save a copy' }).click();
      const dialog = page.getByRole('dialog');
      if (await dialog.isVisible().catch(() => false)) await dialog.getByRole('button', { name: /Save/ }).click();
      const copy = resource((await (await made).json()) as Json);
      await expect(page.getByTestId('kn-report-title')).toContainText('Copy of');
      const theirs = await api(request, 'GET', `/api/reports/${String(copy.id)}`, undefined, { token: memberToken() });
      expect(attributes(theirs.body)).toMatchObject({ visibility: 'private' });
      expect((await api(request, 'DELETE', `/api/reports/${String(copy.id)}`, undefined, { token: memberToken() })).status).toBe(204);
    });
  });

  test('reports in the search dialog, mine and shared only', async ({ page, request, browser }) => {
    const word = unique('zebra');
    const open = await workspace(request, `${word} open`, byRegion(deals));
    const mine = await saveReport(request, `${word} mine`, byRegion(deals));
    reports.push(mine);
    const find = async (at: Page): Promise<void> => {
      await at.goto(shellPath('/app/home'));
      await expect(at.getByRole('heading', { level: 1 })).toBeVisible({ timeout: 30_000 });
      await at.keyboard.press('ControlOrMeta+k');
      await at.getByTestId('palette-input').fill(word.toUpperCase());
      await expect(at.getByTestId(`palette-option-report-${open.id}`)).toBeVisible();
    };
    await signIn(page);
    await find(page);
    await expect(page.getByTestId(`palette-option-report-${mine}`)).toBeVisible();
    await page.getByTestId(`palette-option-report-${mine}`).click();
    await expect(page).toHaveURL(new RegExp(`/app/reports/${mine}$`));
    await asMember(browser, async (theirs) => {
      await find(theirs);
      await expect(theirs.getByTestId('palette-group-reports').getByRole('option')).toHaveCount(1);
    });
  });

  test('the setup page saves, one refusal keeps the rest, controls I may not change are off', async ({ page, request, browser }) => {
    test.setTimeout(150_000);
    const made = await api(request, 'POST', '/api/profiles', { data: { type: 'profiles', attributes: { name: unique('Reporters') } } });
    expect(made.status, JSON.stringify(made.body)).toBe(201);
    const profile = String(resource(made.body).id);
    owned.add('profiles', profile);
    const label = String(attributes(made.body).name);
    await signIn(page);
    await page.goto(shellPath('/reporting'));
    const table = page.getByTestId('reporting-access-table');
    const mine = table.getByRole('row').filter({ hasText: label });
    await expect(mine).toBeVisible({ timeout: 30_000 });
    expect(await axeFindings(page)).toEqual([]);
    // A built-in profile is fixed.
    const builtIn = table.getByRole('row').filter({ hasText: 'Built in' }).first();
    await expect(builtIn.getByRole('checkbox').first()).toBeDisabled();
    await mine.getByRole('checkbox').nth(0).click();
    await mine.getByRole('checkbox').nth(3).click();
    // The second of the two is refused once.
    let writes = 0;
    await page.route('**/api/profile-system-permissions', async (route) => {
      if (route.request().method() !== 'POST') return route.continue();
      writes += 1;
      return writes === 2
        ? route.fulfill({ status: 409, contentType: 'application/vnd.api+json', body: '{"errors":[{"status":"409","title":"Refused","detail":"Not this one."}]}' })
        : route.continue();
    });
    await page.getByTestId('reporting-save').click();
    await expect(mine.getByRole('alert')).toContainText('Not this one.');
    const held = async (): Promise<unknown[]> => rows((await api(request, 'GET', `/api/profile-system-permissions?filter[profileId][eq]=${profile}`)).body).map((row) => attrs(row).permissionName);
    expect(await held()).toHaveLength(1);
    // Save tries only that one again.
    await page.getByTestId('reporting-save').click();
    await expect.poll(held).toHaveLength(2);
    expect(writes).toBe(3);
    for (const row of rows((await api(request, 'GET', `/api/profile-system-permissions?filter[profileId][eq]=${profile}`)).body)) {
      await dropRow(request, `/api/profile-system-permissions/${String(row.id)}`);
    }
    // Someone who may look and not change finds every control off.
    const admin = (method: 'GET' | 'POST' | 'PATCH' | 'DELETE', route: string, body?: Json) => api(request, method, route, body);
    const settle = async (_what: string, check: () => Promise<boolean>): Promise<void> => { await expect.poll(check, { timeout: 30_000 }).toBe(true); };
    let looker: OwnProfile | undefined;
    try {
      looker = await onOwnProfile(admin, (method, route, body) => api(request, method, route, body, { token: memberToken() }), settle, ['API_ACCESS', 'VIEW_SETUP']);
      await asMember(browser, async (theirs) => {
        await theirs.goto(shellPath('/reporting'));
        await expect(theirs.getByTestId('reporting')).toBeVisible({ timeout: 30_000 });
        await expect(theirs.getByTestId('reporting-save')).toBeDisabled();
        for (const control of await theirs.getByTestId('reporting').locator('input, textarea, [role="checkbox"], [role="switch"]').all()) await expect(control).toBeDisabled();
      });
    } finally {
      await looker?.back();
    }
  });

  test('the audit filter', async ({ page, request }) => {
    const report = await workspace(request, unique('Audited'), byRegion(deals));
    expect(report.id).not.toBe('');
    await expect.poll(async () => {
      const found = await api(request, 'GET', '/api/audit-events?filter[category][eq]=report&page[size]=5');
      return rows(found.body).filter(object).length;
    }, { timeout: 30_000 }).toBeGreaterThan(0);
    await signIn(page);
    await page.goto(shellPath('/security-audit'));
    const category = page.getByLabel('Category');
    await expect(category).toBeVisible({ timeout: 30_000 });
    const filtered = page.waitForResponse((reply) => decodeURIComponent(reply.url()).includes('filter[category][eq]=report'));
    await category.selectOption('report');
    expect((await filtered).status()).toBe(200);
    await expect(page.getByRole('row').nth(1)).toContainText('report.');
  });
});

