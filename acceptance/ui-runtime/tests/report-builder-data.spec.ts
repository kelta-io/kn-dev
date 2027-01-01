/**
 * Kn-dev spec p11/04 R1–R5, R9–R19 (K1, K2): the report builder's data screen in the real shell, over
 * the server's own checks, previews and saves. Only what a model answers is given at the page
 * (support/report-ai.ts).
 */
import type { APIRequestContext, Browser, Page } from '@playwright/test';
import { forSlice } from '../support/slices';
import { api, expect, object, resource, signIn, test, type Json } from '../support/runtime';
import { jsonapi, unique, type OwnedCollection } from '../support/config';
import { axeFindings, byRegion, dropDeals, dropReports, makeDeals, reportPath, saveReport, shareWithMember } from '../support/reports';
import { drafts, options, readReport } from '../support/report-ai';
import { Builder, bySize, editButton, editReport, newReport } from '../support/report-builder';

test.describe('P11.04 the report builder: data', forSlice('p11/04'), () => {
  let deals: OwnedCollection;
  const reports: string[] = [];

  async function saved(request: APIRequestContext, title: string, definition: Json): Promise<string> {
    const id = await saveReport(request, title, definition);
    reports.push(id);
    return id;
  }
  async function definitionOf(request: APIRequestContext, id: string): Promise<{ title: unknown; definition: Json }> {
    const got = await api(request, 'GET', `/api/reports/${id}`);
    expect(got.status, JSON.stringify(got.body)).toBe(200);
    const attributes = resource(got.body).attributes as Json;
    return { title: attributes.displayName, definition: attributes.definition as Json };
  }
  const first = (definition: Json): Json => (definition.datasets as Json[])[0] as Json;

  async function open(page: Page, path: string): Promise<Builder> {
    await page.goto(path);
    const builder = new Builder(page);
    await builder.opened();
    return builder;
  }
  async function asMember(browser: Browser, use: (page: Page) => Promise<void>): Promise<void> {
    const context = await browser.newContext();
    const page = await context.newPage();
    await signIn(page, true);
    await use(page);
    await context.close();
  }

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

  test('from a collection to a saved report', async ({ page, request }) => {
    const title = unique('Built');
    await signIn(page);
    await page.goto(newReport());
    const builder = new Builder(page);
    await expect(page.getByRole('heading', { name: 'What is it about?' })).toBeVisible();
    await builder.part('search').fill(deals.name);
    await page.locator(`[data-testid="kn-report-builder-source"][data-source="${deals.name}"]`).click();
    // It begins with something that already says a figure (R2).
    await builder.opened();
    await expect(await builder.settled()).toContainText('3');
    await builder.field('size').click();
    await builder.field('region').click();
    await expect(builder.chips('values')).toHaveCount(2);
    // The months it began with go by key.
    await expect(builder.chips('rows')).toHaveCount(2);
    await builder.chips('rows').first().focus();
    await page.keyboard.press('Delete');
    await expect(builder.chips('rows')).toHaveText(/region/i);
    const result = await builder.settled();
    await expect(result).toContainText('North');
    await expect(result).toContainText('30');
    await builder.status('Not saved yet');
    await builder.part('save').click();
    await builder.part('naming-title').fill(title);
    await builder.part('naming-save').click();
    await expect(page).toHaveURL(/\/app\/reports\/rpt_[^/]+\/edit$/);
    await builder.status(/^Saved/);
    const id = page.url().split('/').at(-2) ?? '';
    reports.push(id);
    const kept = await definitionOf(request, id);
    expect(kept.title).toBe(title);
    expect(first(kept.definition)).toMatchObject({ collection: deals.name, rows: [{ field: 'region' }], values: [{ fn: 'count' }, { fn: 'sum', field: 'size' }] });
    // The undo steps stay across the first save, which changed the address.
    await expect(builder.part('undo')).toBeEnabled();
    await page.goto(reportPath(id));
    await expect(page.getByRole('heading', { level: 1, name: title })).toBeVisible();
    await editButton(page).click();
    await builder.opened();
    for (const colorScheme of ['light', 'dark'] as const) {
      await page.emulateMedia({ colorScheme });
      await builder.settled();
      expect(await axeFindings(page)).toEqual([]);
    }
  });

  test('a hidden field is nowhere', async ({ page, browser, request }) => {
    const me = await api(request, 'GET', '/api/me', undefined, { token: process.env.MEMBER_TOKEN });
    const profile = resource(me.body).relationships as Json;
    const profileId = object(profile.profile) && object(profile.profile.data) ? String(profile.profile.data.id) : '';
    expect(profileId, JSON.stringify(me.body)).not.toBe('');
    const hidden = await api(request, 'POST', '/api/profile-field-permissions', jsonapi('profile-field-permissions', { visibility: 'HIDDEN' }, {
      profileId: { data: { type: 'profiles', id: profileId } }, fieldId: { data: { type: 'fields', id: String(deals.fields?.size) } },
    }));
    expect(hidden.status, JSON.stringify(hidden.body)).toBe(201);
    try {
      await signIn(page);
      const mine = await open(page, newReport(`?collection=${deals.name}`));
      await expect(mine.field('size')).toBeVisible();
      await asMember(browser, async (theirs) => {
        await expect(async () => {
          const builder = await open(theirs, newReport(`?collection=${deals.name}`));
          await expect(builder.field('region')).toBeVisible();
          await expect(builder.field('size')).toHaveCount(0);
        }).toPass({ timeout: 30_000 });
        const builder = new Builder(theirs);
        await builder.part('fields-search').fill('size');
        await expect(builder.part('fields')).toHaveCount(0);
        await expect(theirs.getByText('No field matches')).toBeVisible();
        await builder.part('fields-search').fill('');
        await builder.part('edit-filters').click();
        await expect(builder.part('filters')).not.toContainText(/size/i);
      });
    } finally {
      await api(request, 'DELETE', `/api/profile-field-permissions/${String(resource(hidden.body).id)}`);
    }
  });

  test('who sees Edit', async ({ page, browser, request }) => {
    const id = await saved(request, unique('Who edits'), bySize(deals));
    await shareWithMember(request, id, 'open');
    await signIn(page);
    await page.goto(reportPath(id));
    await expect(editButton(page)).toBeVisible();
    await asMember(browser, async (theirs) => {
      await theirs.goto(reportPath(id));
      await expect(theirs.getByRole('button', { name: 'Refresh', exact: true })).toBeVisible();
      await expect(editButton(theirs)).toHaveCount(0);
      // By the address, it says so and offers the way back.
      await theirs.goto(editReport(id));
      await expect(theirs.getByTestId('kn-report-builder-readOnly')).toBeVisible();
      await theirs.getByRole('link', { name: 'Back to the report' }).click();
      await expect(theirs).toHaveURL(new RegExp(`/app/reports/${id}$`));
    });
    // A phone has no builder (R34).
    await page.setViewportSize({ width: 390, height: 800 });
    await page.reload();
    await expect(page.getByRole('listitem').filter({ hasText: 'North' })).toBeVisible();
    await expect(editButton(page)).toHaveCount(0);
  });

  test('new from a collection, a metric', async ({ page, request }) => {
    const name = `acc-${unique('size')}`.toLowerCase();
    const made = await api(request, 'POST', '/api/metrics', jsonapi('metrics', {
      name, displayName: 'Total size', collection: deals.name, measure: { kind: 'sum', field: 'size' }, active: true,
    }));
    expect(made.status, JSON.stringify(made.body)).toBe(201);
    try {
      await signIn(page);
      const builder = await open(page, newReport(`?metric=${name}`));
      await expect(builder.chips('values')).toHaveText(/Total size/);
      await expect(await builder.settled()).toContainText('35');
      await page.goto(newReport(`?collection=${deals.name}`));
      await builder.opened();
      await expect(builder.chips('values')).toHaveCount(1);
      await expect(await builder.settled()).toContainText('3');
      // A name nobody can report on is no dead end.
      await page.goto(newReport('?collection=no_such'));
      await expect(builder.part('start')).toContainText('There is nothing here you can report on.');
    } finally {
      await api(request, 'DELETE', `/api/metrics/${String(resource(made.body).id)}`);
    }
  });

  test('save, title, conflict', async ({ page, request }) => {
    const id = await saved(request, unique('Before'), bySize(deals));
    await signIn(page);
    const builder = await open(page, editReport(id));
    const renamed = unique('After');
    await builder.part('title').fill(renamed);
    await builder.status('Unsaved changes');
    await page.keyboard.press('ControlOrMeta+s');
    await builder.status(/^Saved/);
    expect((await definitionOf(request, id)).title).toBe(renamed);
    // Someone else saves meanwhile.
    const other = unique('Theirs');
    const changed = await api(request, 'PATCH', `/api/reports/${id}`, jsonapi('reports', { displayName: other }, undefined, id));
    expect(changed.status, JSON.stringify(changed.body)).toBe(200);
    await builder.field('stage').click();
    await builder.part('save').click();
    const dialog = page.getByRole('dialog', { name: 'Someone else saved this report' });
    await dialog.getByRole('button', { name: 'Take theirs' }).click();
    await expect(builder.part('title')).toHaveValue(other);
    await expect(builder.chips('rows')).toHaveCount(1);
    await builder.part('undo').click();
    await expect(builder.chips('rows')).toHaveCount(2);
    await builder.save();
  });

  test('an error cannot be saved', async ({ page, request }) => {
    const id = await saved(request, unique('Broken'), bySize(deals));
    await signIn(page);
    const builder = await open(page, editReport(id));
    await builder.part('compare-select').selectOption({ label: 'With the previous period' });
    await expect(builder.part('problems')).toBeVisible();
    // Save says so and leads to it.
    await expect(builder.part('save')).toHaveText('1 problem to fix');
    await builder.part('save').click();
    await expect(builder.part('notice')).toHaveAttribute('data-tone', 'danger');
    await page.keyboard.press('ControlOrMeta+s');
    await page.waitForTimeout(500);
    expect(first((await definitionOf(request, id)).definition).compare).toBeUndefined();
    await builder.part('undo').click();
    await expect(builder.part('problems')).toHaveCount(0);
  });

  test('reload offers the draft', async ({ page, request }) => {
    const id = await saved(request, unique('Kept'), bySize(deals));
    await signIn(page);
    const builder = await open(page, editReport(id));
    await builder.field('stage').click();
    await expect(builder.chips('rows')).toHaveCount(2);
    await builder.settled();
    page.on('dialog', (dialog) => void dialog.accept());
    await page.reload();
    await builder.part('resume').getByRole('button', { name: 'Continue' }).click();
    await expect(builder.chips('rows')).toHaveCount(2);
    await builder.status('Unsaved changes');
    await page.reload();
    await builder.part('resume').getByRole('button', { name: 'Discard them' }).click();
    await expect(builder.chips('rows')).toHaveCount(1);
    await page.reload();
    await builder.opened();
    await expect(builder.part('resume')).toHaveCount(0);
    // Leaving with changes asks first.
    await builder.field('stage').click();
    await expect(builder.chips('rows')).toHaveCount(2);
    await page.getByRole('link', { name: 'Back to the report' }).click();
    await expect(page.getByRole('alertdialog')).toBeVisible();
    await expect(page).toHaveURL(/\/edit$/);
  });

  test('change with AI and undo', async ({ page, request }) => {
    const id = await saved(request, unique('Ask in it'), bySize(deals));
    const target = await saved(request, unique('What it becomes'), byRegion(deals));
    const answer = await readReport(request, target);
    await options(page, { ask: true, summaries: false });
    const asked = await drafts(page, () => ({ status: 'completed', title: 'Split by stage', ...answer, reading: [], assumptions: [], questions: [], suggestions: [] }));
    await signIn(page);
    const builder = await open(page, editReport(id));
    await builder.part('ask').click();
    await builder.part('question').fill('Split it by stage');
    await builder.part('ask-send').click();
    await expect(builder.part('ask-panel')).toContainText('The report was changed. Undo takes it back.', { timeout: 20_000 });
    await page.keyboard.press('Escape');
    await expect(builder.chips('columns')).toHaveCount(1);
    expect(asked).toEqual([expect.objectContaining({ question: 'Split it by stage' })]);
    await builder.part('undo').click();
    await expect(builder.chips('columns')).toHaveCount(0);
    await builder.status(/^Saved/);
  });

  test('from a draft', async ({ page, request }) => {
    const title = unique('Draft source');
    const source = await saved(request, title, byRegion(deals));
    const answer = await readReport(request, source);
    await options(page, { ask: true, summaries: false });
    await drafts(page, () => ({ status: 'completed', title: 'Size by region', ...answer, reading: [], assumptions: [], questions: [], suggestions: [] }));
    await signIn(page);
    await page.goto(reportPath(source));
    await page.getByTestId('kn-report-ask-input').fill('The same');
    await page.getByTestId('kn-report-ask-submit').click();
    await editButton(page).click();
    await expect(page).toHaveURL(/draft=/);
    const builder = new Builder(page);
    await builder.opened();
    // It changes what the report asks for, as one step; the report keeps its name.
    await expect(builder.part('title')).toHaveValue(title);
    await expect(builder.chips('columns')).toHaveCount(1);
    await expect(builder.part('undo')).toBeVisible();
  });

  test('off', async ({ page, request }) => {
    const id = await saved(request, unique('No model'), bySize(deals));
    await options(page, { ask: false, summaries: false });
    await signIn(page);
    const builder = await open(page, editReport(id));
    await builder.settled();
    await expect(builder.part('ask')).toHaveCount(0);
  });

  test('look at a version, use it, undo', async ({ page, request }) => {
    const title = unique('Versions');
    const id = await saved(request, title, bySize(deals));
    await signIn(page);
    const builder = await open(page, editReport(id));
    await builder.field('stage').click();
    await builder.save();
    await builder.part('versions').click();
    const rows = builder.part('version');
    await expect(rows).toHaveCount(2);
    await expect(rows.first()).toContainText('As it is saved now');
    await rows.nth(1).click();
    await expect(builder.part('now')).toContainText(/stage/i);
    await expect(builder.part('version-open').getByRole('grid')).toBeVisible();
    await builder.part('use-version').click();
    await expect(builder.chips('rows')).toHaveCount(1);
    await builder.status('Unsaved changes');
    await builder.part('undo').click();
    await expect(builder.chips('rows')).toHaveCount(2);
    await builder.status(/^Saved/);
  });

  test("a reader's control", async ({ page, request }) => {
    const title = unique('Controls');
    const id = await saved(request, title, bySize(deals));
    await signIn(page);
    const builder = await open(page, editReport(id));
    await builder.part('edit-filters').click();
    await builder.part('filter-add').fill('stage');
    await expect(page.getByRole('option', { name: 'stage', exact: true })).toBeVisible();
    await page.keyboard.press('ArrowDown');
    await page.keyboard.press('Enter');
    const condition = builder.part('condition');
    await condition.getByTestId('kn-report-builder-value').fill('won');
    await expect(await builder.settled()).toContainText('20');
    await condition.getByTestId('kn-report-builder-ask-reader').click();
    await expect(builder.part('controls').getByRole('textbox', { name: 'Label' })).toHaveValue(/stage/i);
    await builder.part('controls').getByRole('textbox', { name: 'Label' }).fill('Which stage');
    await builder.settled();
    await builder.save();
    await page.goto(reportPath(id));
    const control = page.getByTestId('kn-report-parameters').getByRole('textbox', { name: 'Which stage' });
    await expect(control).toHaveValue('won');
    await control.fill('open');
    await expect(page.getByRole('grid')).toContainText('10');
  });

  test('combine two', async ({ page, request }) => {
    const definition = bySize(deals);
    const [one] = definition.datasets as Json[];
    const id = await saved(request, unique('Combined'), { ...definition, datasets: [one, { ...one, key: 'counted', title: 'Number of deals', values: [{ key: 'n', fn: 'count', label: 'Deals' }] }] });
    await signIn(page);
    const builder = await open(page, editReport(id));
    await builder.part('dataset').getByRole('button', { name: 'Actions of this data set' }).click();
    await page.getByRole('menuitem', { name: 'Combine data sets' }).click();
    const dialog = builder.part('combine');
    await dialog.getByRole('checkbox', { name: 'Deals by region' }).check();
    await dialog.getByRole('checkbox', { name: 'Number of deals' }).check();
    await expect(dialog.getByTestId('kn-report-builder-match')).toHaveValue('region');
    await builder.part('combine-create').click();
    const result = await builder.settled();
    await expect(result).toContainText('Size');
    await expect(result).toContainText('Deals');
    await expect(result).toContainText('30');
    await builder.save();
    expect((await definitionOf(request, id)).definition.datasets).toHaveLength(3);
  });

  test('everything by key', async ({ page, request }) => {
    const id = await saved(request, unique('By key'), bySize(deals));
    await signIn(page);
    const builder = await open(page, editReport(id));
    await builder.part('fields-search').focus();
    await page.keyboard.press('Tab');
    await page.keyboard.press('Tab');
    await builder.field('title').focus();
    await page.keyboard.press('ArrowDown');
    await expect(builder.field('title')).not.toBeFocused();
    await builder.field('stage').focus();
    await page.keyboard.press('Enter');
    await builder.said('added to Rows');
    await builder.chips('rows').nth(1).focus();
    await page.keyboard.press('Alt+ArrowLeft');
    await builder.said('moved to Rows, place 1');
    await expect(builder.chips('rows').first()).toBeFocused();
    await expect(builder.chips('rows').first()).toHaveText(/stage/i);
    await page.keyboard.press('Tab');
    await page.keyboard.press('Enter');
    await page.getByRole('menuitem', { name: 'Move to Columns' }).press('Enter');
    await expect(builder.chips('columns')).toHaveText(/stage/i);
    await builder.chips('columns').first().focus();
    await page.keyboard.press('Delete');
    await expect(builder.chips('columns')).toHaveCount(0);
    await page.keyboard.press('ControlOrMeta+z');
    await expect(builder.chips('columns')).toHaveCount(1);
    await builder.said('Undone');
  });
});
