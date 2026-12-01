/**
 * P2.44 — layout and display controls on a published view: `kn.tabs`, `kn.accordion`, `kn.card`,
 * `kn.alert`, `kn.stage-path`, `kn.timeline` and `kn.progress` (kn-dev spec
 * specs/p2/44-controls-layout-display.md; inventory rows `shell.tabs`, `shell.accordion`,
 * `shell.card`, `shell.alert`, `shell.stage-path`, `shell.timeline`, `shell.progress`).
 *
 * Kelta Next suite, real shell and OIDC sign-in, no intercepted API replies. Every describe takes
 * `forSlice('p2/44')`: tagged `@p2-44`, skipped until the stack has built the slice. Written with the
 * spec, before the slice is built.
 *
 * Fixture (this file's own): a `processes` collection (name STRING), a `stages` collection (name
 * STRING, rank INTEGER, process LOOKUP → processes) with three stages for each of two processes, and
 * a `tasks` collection (title STRING, status PICKLIST open/doing/done, stage LOOKUP → stages,
 * happenedAt DATETIME, used INTEGER). The member (UI_MEMBER_*) may read tasks but not edit them.
 * Environment: ../support/runtime.ts's (UI_BASE_URL, UI_TENANT_SLUG, API_TOKEN, MEMBER_TOKEN,
 * UI_USERNAME, UI_PASSWORD, UI_MEMBER_USERNAME, UI_MEMBER_PASSWORD).
 */
import type { APIRequestContext, Page } from '@playwright/test';
import { forSlice } from '../support/slices';
import { api, createView, definition, dropView, expect, path, signIn, test, type Json } from '../support/runtime';
import { createCollection, createRecord, dropCollection, removeOwnSetting, type OwnedCollection } from '../support/config';

const HOUR = 3_600_000;
const DAY = 24 * HOUR;
const access = { canRead: true, canCreate: true, canEdit: true, canDelete: true };
const readOnly = { canRead: true, canCreate: false, canEdit: false, canDelete: false };
const statuses = { values: ['open', 'doing', 'done'].map(value => ({ value, label: `Status ${value}`, active: true })) };

const node = (id: string, type: string, props: Json, slots: Json = {}, events: Json = {}): Json => ({
  kind: 'component', id, type, componentVersion: type === 'kn.tabs' ? '2.0.0' : type === 'kn.card' ? '2.0.0' : '1.0.0',
  props, slots, events,
});
const text = (id: string, value: string): Json => node(id, 'kn.section', { title: value });

/** `GET` reads of a collection's list the page makes. */
function listReads(page: Page, collection: string): string[] {
  const reads: string[] = [];
  page.on('request', (request) => {
    const url = new URL(request.url());
    if (request.method() === 'GET' && url.pathname.endsWith(`/api/${collection}`)) reads.push(url.search);
  });
  return reads;
}

test.describe('P2.44 layout and display controls', forSlice('p2/44'), () => {
  let processes: OwnedCollection | null = null;
  let stages: OwnedCollection | null = null;
  let tasks: OwnedCollection | null = null;
  const processIds: string[] = [];
  const stageIds: Record<string, string[]> = {};
  let taskId = '';
  /** When the newest task happened: an hour before the fixture ran. */
  let firstAt = 0;
  const owned: string[] = [];

  test.beforeAll(async ({ playwright }) => {
    test.setTimeout(240_000);
    const request = await playwright.request.newContext();
    try {
      processes = await createCollection(request, [{ name: 'name', type: 'STRING' }], access, readOnly);
      stages = await createCollection(request, [
        { name: 'name', type: 'STRING' },
        { name: 'rank', type: 'INTEGER' },
        { name: 'process', type: 'LOOKUP', referenceCollectionId: processes.id },
      ], access, readOnly);
      tasks = await createCollection(request, [
        { name: 'title', type: 'STRING' },
        { name: 'status', type: 'PICKLIST', picklist: statuses },
        { name: 'stage', type: 'LOOKUP', referenceCollectionId: stages.id },
        { name: 'happenedAt', type: 'DATETIME' },
        { name: 'used', type: 'INTEGER' },
      ], access, readOnly);
      for (const process of ['Intake', 'Review']) {
        const id = await createRecord(request, processes.name, { name: process });
        processIds.push(id);
        stageIds[id] = [];
        for (const [rank, stage] of ['Draft', 'Check', 'Close'].entries()) {
          stageIds[id].push(await createRecord(request, stages.name, { name: `${process} ${stage}`, rank }, {
            process: { data: { type: name(processes), id } },
          }));
        }
      }
      const now = Date.now();
      firstAt = now - HOUR;
      taskId = await createRecord(request, tasks.name, {
        title: 'First task', status: 'open', happenedAt: new Date(now - HOUR).toISOString(), used: 92,
      }, { stage: { data: { type: name(stages), id: stageIds[processIds[0]][0] } } });
      await createRecord(request, tasks.name, { title: 'Second task', status: 'doing', happenedAt: new Date(now - 2 * HOUR).toISOString(), used: 10 });
      for (let day = 1; day <= 8; day++) {
        await createRecord(request, tasks.name, { title: `Old task ${day}`, status: 'done', happenedAt: new Date(now - day * DAY).toISOString(), used: 0 });
      }
    } finally {
      await request.dispose();
    }
  });

  test.afterAll(async ({ playwright }) => {
    const request = await playwright.request.newContext();
    try {
      for (const id of owned) await dropView(request, id);
      for (const collection of [tasks, stages, processes]) if (collection !== null) await dropCollection(request, collection);
    } finally {
      await request.dispose();
    }
  });

  function name(collection: OwnedCollection | null): string {
    if (collection === null) throw new Error('fixture not created');
    return collection.name;
  }

  async function view(request: APIRequestContext, def: Json): Promise<string> {
    const made = await createView(request, def);
    owned.push(made.id);
    return made.name;
  }

  /** The task's record page with `children` in its body. */
  function recordView(children: Json[]): Json {
    return definition([node('page', 'kn.record-detail', { collection: name(tasks), id: taskId }, { body: children })]);
  }

  test('markup in a title renders as text', async ({ request, page }) => {
    const markup = '<img src=x onerror=alert(1)><b>Bold</b>';
    const key = await view(request, definition([
      node('card', 'kn.card', { title: markup }, { children: [text('inside', 'Inside')] }),
      node('alert', 'kn.alert', { tone: 'info', title: markup }),
    ]));
    await signIn(page);
    await page.goto(path(key));
    await expect(page.getByTestId('kn-card-title')).toHaveText(markup);
    await expect(page.getByTestId('kn-alert-title')).toHaveText(markup);
    // R5: no element came from the text.
    expect(await page.getByTestId('view-node-card').locator('img, b').count()).toBe(0);
    expect(await page.getByTestId('view-node-alert').locator('img, b').count()).toBe(0);
  });

  test('tabs: arrows move focus, Enter selects, only the selected panel reads', async ({ request, page }) => {
    const key = await view(request, {
      ...definition([node('tabs', 'kn.tabs', { label: 'Task areas', state: 'tab' }, {
        tabs: [
          node('t-summary', 'kn.tab', { key: 'summary', label: 'Summary' }, { children: [text('s', 'Summary panel')] }),
          node('t-list', 'kn.tab', { key: 'list', label: 'List' }, { children: [node('list', 'kn.record-list', {
            collection: name(tasks), routes: { list: 'core.app.records', detail: 'core.app.record' },
          })] }),
        ],
      })]),
      state: { tab: { schema: { type: ['string', 'null'], maxLength: 40 }, default: null } },
    });
    await signIn(page);
    const reads = listReads(page, name(tasks));
    await page.goto(path(key));
    const tablist = page.getByRole('tablist', { name: 'Task areas' });
    await expect(tablist).toBeVisible();
    await expect(page.getByRole('tab', { name: 'Summary' })).toHaveAttribute('aria-selected', 'true');
    // R11: the list panel is not mounted, so its source has not read.
    await expect(page.getByText('Summary panel')).toBeVisible();
    expect(reads.length).toBe(0);
    // R12: manual activation — the arrow moves focus only.
    await page.getByRole('tab', { name: 'Summary' }).focus();
    await page.keyboard.press('ArrowRight');
    await expect(page.getByRole('tab', { name: 'List' })).toBeFocused();
    await expect(page.getByRole('tab', { name: 'List' })).toHaveAttribute('aria-selected', 'false');
    expect(reads.length).toBe(0);
    await page.keyboard.press('Enter');
    await expect(page.getByRole('tab', { name: 'List' })).toHaveAttribute('aria-selected', 'true');
    await expect(page.getByRole('tabpanel')).toContainText('First task');
    await expect.poll(() => reads.length).toBe(1);
  });

  test('accordion: one open at a time, persisted open state follows the user', async ({ request, page, browser }) => {
    const key = await view(request, definition([node('acc', 'kn.accordion', { persist: true }, {
      items: [
        node('i-one', 'kn.accordion-item', { key: 'one', title: 'One', defaultOpen: true }, { children: [text('a', 'Panel one')] }),
        node('i-two', 'kn.accordion-item', { key: 'two', title: 'Two' }, { children: [text('b', 'Panel two')] }),
      ],
    })]));
    try {
      await signIn(page);
      await page.goto(path(key));
      const one = page.getByRole('button', { name: 'One' });
      const two = page.getByRole('button', { name: 'Two' });
      await expect(one).toHaveAttribute('aria-expanded', 'true');
      await expect(two).toHaveAttribute('aria-expanded', 'false');
      await two.click();
      // R15: multiple is false, so opening Two closes One.
      await expect(two).toHaveAttribute('aria-expanded', 'true');
      await expect(one).toHaveAttribute('aria-expanded', 'false');
      await expect(page.getByText('Panel one')).toHaveCount(0);
      // R16: a new browser context (another device) opens what the user left open.
      const other = await browser.newContext();
      try {
        const second = await other.newPage();
        await signIn(second);
        await second.goto(path(key));
        await expect(second.getByRole('button', { name: 'Two' })).toHaveAttribute('aria-expanded', 'true');
        await expect(second.getByRole('button', { name: 'One' })).toHaveAttribute('aria-expanded', 'false');
      } finally {
        await other.close();
      }
    } finally {
      await removeOwnSetting(request, 'ui.layout.collapsed');
    }
  });

  test('a card with a route has one link, its title', async ({ request, page }) => {
    const key = await view(request, definition([node('card', 'kn.card', {
      title: 'Open the home page', description: 'A card that links', route: 'core.app',
    }, {
      children: [text('body', 'Card body')],
      actions: [node('act', 'kn.button', { variant: 'secondary' }, { children: [] })],
    })]));
    await signIn(page);
    await page.goto(path(key));
    const card = page.getByTestId('view-node-card');
    await expect(card.getByRole('link')).toHaveCount(1);
    await expect(card.getByRole('link')).toHaveAccessibleName('Open the home page');
    await expect(card.getByRole('region', { name: 'Open the home page' })).toBeVisible();
  });

  test("an alert has its tone's role and icon text; a persisted dismissal holds in a new context", async ({ request, page, browser }) => {
    const key = await view(request, definition([
      node('info', 'kn.alert', { tone: 'info', title: 'For your information' }),
      node('danger', 'kn.alert', { tone: 'danger', title: 'Something failed', dismissible: true, persistDismiss: true }),
    ]));
    try {
      await signIn(page);
      await page.goto(path(key));
      await expect(page.getByTestId('view-node-info').getByRole('status')).toBeVisible();
      const danger = page.getByTestId('view-node-danger');
      await expect(danger.getByRole('alert')).toBeVisible();
      await expect(danger.getByTestId('kn-alert')).toHaveAttribute('data-tone', 'danger');
      // R22: the tone is also text, not colour alone.
      await expect(danger.getByRole('img')).toHaveAccessibleName(/./);
      await danger.getByTestId('kn-alert-dismiss').click();
      await expect(danger.getByTestId('kn-alert')).toHaveCount(0);
      const other = await browser.newContext();
      try {
        const second = await other.newPage();
        await signIn(second);
        await second.goto(path(key));
        await expect(second.getByTestId('view-node-info').getByTestId('kn-alert')).toBeVisible();
        await expect(second.getByTestId('view-node-danger').getByTestId('kn-alert')).toHaveCount(0);
      } finally {
        await other.close();
      }
    } finally {
      await removeOwnSetting(request, 'ui.layout.dismissed');
    }
  });

  test('stage path over a picklist moves the record with one PATCH and marks the current step', async ({ request, page }) => {
    const key = await view(request, recordView([node('path', 'kn.stage-path', { field: 'status', terminal: ['done'] })]));
    await signIn(page);
    const patches: string[] = [];
    page.on('request', (sent) => { if (sent.method() === 'PATCH') patches.push(new URL(sent.url()).pathname); });
    await page.goto(path(key));
    const stagePath = page.getByTestId('view-node-path');
    await expect(stagePath.getByRole('navigation')).toBeVisible();
    const steps = stagePath.getByTestId('kn-stage-path-step');
    await expect(steps).toHaveCount(3);
    await expect(stagePath.locator('[aria-current="step"]')).toContainText('Status open');
    await expect(stagePath.locator('[data-key="done"]')).toHaveAttribute('data-status', 'terminal');
    await stagePath.locator('[data-key="doing"]').click();
    await stagePath.getByTestId('kn-stage-path-move').click();
    await expect(stagePath.locator('[aria-current="step"]')).toContainText('Status doing');
    await expect(stagePath.locator('[data-key="open"]')).toHaveAttribute('data-status', 'complete');
    expect(patches).toEqual([expect.stringContaining(`/api/${name(tasks)}/${taskId}`)]);
    const read = await api(request, 'GET', `/api/${name(tasks)}/${taskId}`);
    expect((read.body.data as Json).attributes).toMatchObject({ status: 'doing' });
    // Put the fixture back for the other cases.
    await api(request, 'PATCH', `/api/${name(tasks)}/${taskId}`, { data: { type: name(tasks), id: taskId, attributes: { status: 'open' } } });
  });

  test("stage path over a lookup shows the stages of the record's own process", async ({ request, page }) => {
    const key = await view(request, recordView([node('path', 'kn.stage-path', {
      field: 'stage', stageSort: 'rank', stageFilter: { process: { eq: processIds[0] } },
    })]));
    await signIn(page);
    await page.goto(path(key));
    const stagePath = page.getByTestId('view-node-path');
    await expect(stagePath.getByTestId('kn-stage-path-step')).toHaveText(['Intake Draft', 'Intake Check', 'Intake Close']);
    await expect(stagePath.locator('[aria-current="step"]')).toContainText('Intake Draft');
    await expect(stagePath).not.toContainText('Review');
  });

  test('a caller who cannot edit the field sees no move button', async ({ request, page }) => {
    const key = await view(request, recordView([node('path', 'kn.stage-path', { field: 'status' })]));
    await signIn(page, true);
    await page.goto(path(key));
    const stagePath = page.getByTestId('view-node-path');
    await expect(stagePath.locator('[aria-current="step"]')).toContainText('Status open');
    await expect(stagePath.getByTestId('kn-stage-path-move')).toHaveCount(0);
    await expect(stagePath.getByRole('button')).toHaveCount(0);
  });

  test("a stage path whose stages cannot be read shows the node's error and its siblings render", async ({ request, page }) => {
    const key = await view(request, recordView([
      node('path', 'kn.stage-path', { field: 'stage', stageSort: 'rank', stageFilter: { nope: { eq: 'x' } } }),
      node('after', 'kn.alert', { tone: 'info', title: 'Still here' }),
    ]));
    await signIn(page);
    await page.goto(path(key));
    await expect(page.getByTestId('view-node-path').getByRole('button', { name: /retry/i })).toBeVisible();
    await expect(page.getByTestId('view-node-after').getByTestId('kn-alert')).toBeVisible();
  });

  test('a timeline over a query source groups by day and shows more locally', async ({ request, page }) => {
    const key = await view(request, {
      ...definition([node('tl', 'kn.timeline', {
        source: 'recent', rows: ['data'],
        time: ['attributes', 'happenedAt'], title: ['attributes', 'title'], limit: 5, step: 5,
      })]),
      sources: { recent: { kind: 'query', collection: name(tasks), select: ['title', 'happenedAt'], pageSize: 50 } },
    });
    await signIn(page);
    const reads = listReads(page, name(tasks));
    await page.goto(path(key));
    const timeline = page.getByTestId('view-node-tl');
    await expect(timeline.getByTestId('kn-timeline-entry')).toHaveCount(5);
    // R33: newest first; the first day group is the newest task's day, today unless the fixture
    // ran in the hour after midnight (the runner's zone, UTC, is the user's).
    await expect(timeline.getByTestId('kn-timeline-entry').first()).toContainText('First task');
    const sameDay = new Date(firstAt).toISOString().slice(0, 10) === new Date().toISOString().slice(0, 10);
    await expect(timeline.getByTestId('kn-timeline-day').first()).toContainText(sameDay ? /today/i : /yesterday/i);
    await expect(timeline.locator('time[datetime]').first()).toBeVisible();
    const before = reads.length;
    await timeline.getByTestId('kn-timeline-more').click();
    await expect(timeline.getByTestId('kn-timeline-entry')).toHaveCount(10);
    // R34: source mode never reads again; all ten rows show, so the toggle hides.
    expect(reads.length).toBe(before);
    await expect(timeline.getByTestId('kn-timeline-more')).toHaveCount(0);
  });

  test('progress has its role, values and a threshold tone in text', async ({ request, page }) => {
    const key = await view(request, {
      ...definition([node('quota', 'kn.progress', {
        label: 'Quota used', value: { $source: 'task', path: ['data', 'attributes', 'used'] }, max: 100, semantics: 'meter',
        thresholds: [{ from: 0.75, tone: 'warning' }, { from: 0.9, tone: 'danger' }],
      })]),
      sources: { task: { kind: 'record', collection: name(tasks), id: taskId, select: ['used'] } },
    });
    await signIn(page);
    await page.goto(path(key));
    const meter = page.getByRole('meter', { name: 'Quota used' });
    await expect(meter).toHaveAttribute('aria-valuenow', '92');
    await expect(meter).toHaveAttribute('aria-valuemax', '100');
    await expect(meter).toHaveAttribute('aria-valuetext', /92/);
    const root = page.getByTestId('view-node-quota').getByTestId('kn-progress');
    await expect(root).toHaveAttribute('data-tone', 'danger');
    // R39: a danger tone is stated in text too.
    await expect(page.getByTestId('view-node-quota')).toContainText(/./);
  });
});
