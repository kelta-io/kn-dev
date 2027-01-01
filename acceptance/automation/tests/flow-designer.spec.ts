/**
 * P3.13 — flow designer: flows, runs and schedules as setup views
 * (spec: kn-dev/specs/p3/13-flow-designer.md, §6).
 *
 * Kelta Next only. Browser cases through the shell's setup routes `/flows`, `/flow-runs` and
 * `/scheduled-jobs`, signed in as tenant A's admin (support/browser.ts); fixtures and outcomes go
 * through `/api/flows`, `/api/flow-runs`, `/api/scheduled-jobs` and `/api/job-runs` (support/api.ts).
 * Status (2026-11-09): written with the spec, not yet run; every case skips until slice p3/13 is
 * built. Selectors are the spec's test ids (§7): the implementer may rename one in the slice's PR,
 * changing these cases with it.
 *
 * Each case makes and deletes its own flows and schedules; one worker, in order (the suite's config).
 */
import AxeBuilder from '@axe-core/playwright';
import { expect, type APIRequestContext, type Page, type Response } from '@playwright/test';

import {
  RUN_WAIT_MS,
  admin,
  call,
  isRecord,
  member,
  need,
  resourceOf,
  resourcesOf,
  show,
  uniqueName,
  update,
  type Resource,
} from '../support/api';
import { adminLogin, signIn, test, uiPath } from '../support/browser';
import { RETENTION_TYPE, createFlow, deleteFlow, deleteScheduledJob, finishedRun, launched, relatedId } from '../support/flows';
import { forSlice } from '../support/slices';

type Json = Record<string, unknown>;

const SCREENS = [
  'core.flows',
  'core.flows.new',
  'core.flows.detail',
  'core.flow-runs',
  'core.flow-runs.detail',
  'core.scheduled-jobs',
  'core.scheduled-jobs.new',
  'core.scheduled-jobs.detail',
];

const flowName = (): string => uniqueName('acc-design').replace(/_/g, '-');

const pass = (next: string, extra: Json = {}): Json => ({ type: 'pass', next, ...extra });

/** Start (a pass) leading to Done (a succeed). */
const twoStates = (extra: Json = {}): Json => ({
  startAt: 'Start',
  states: { Start: pass('Done'), Done: { type: 'succeed' } },
  ...extra,
});

function json(value: unknown): Json {
  return isRecord(value) ? value : {};
}

async function readFlow(request: APIRequestContext, id: string): Promise<Json> {
  const result = await call(request, admin, 'GET', `/api/flows/${id}`);
  expect(result.status, show(result)).toBe(200);
  return resourceOf(result).attributes;
}

async function definitionOf(request: APIRequestContext, id: string): Promise<Json> {
  return json((await readFlow(request, id)).definition);
}

async function statesOf(request: APIRequestContext, id: string): Promise<Json> {
  return json((await definitionOf(request, id)).states);
}

/** An inactive manual flow with `definition`, unless `attributes` says otherwise. */
async function makeFlow(request: APIRequestContext, definition: Json, attributes: Json = {}): Promise<Resource> {
  return createFlow(request, admin, { name: flowName(), active: false, definition, ...attributes });
}

async function openDesigner(page: Page, id: string): Promise<void> {
  await page.goto(uiPath(`/flows/${id}`));
  await expect(page.getByTestId('flow-canvas')).toBeVisible();
}

/** Selects a state through the outline, the designer's non-drag path (C20). */
async function selectState(page: Page, state: string): Promise<void> {
  await page.getByRole('button', { name: 'Outline', exact: true }).click();
  await page.getByTestId(`flow-outline-${state}`).click();
  await expect(page.getByTestId('flow-inspector')).toBeVisible();
}

function flowWrite(page: Page): Promise<Response> {
  return page.waitForResponse((reply) => ['PATCH', 'POST'].includes(reply.request().method()) && /\/api\/flows(\/|$|\?)/.test(reply.url()));
}

async function save(page: Page): Promise<Response> {
  const written = flowWrite(page);
  await page.getByTestId('flow-designer-save').click();
  return written;
}

async function launchedRunId(request: APIRequestContext, flowId: string, input: Json, extra: Json = {}): Promise<string> {
  const runId = await launched(request, admin, flowId, input, extra);
  await finishedRun(request, admin, runId);
  return runId;
}

function runIdOf(url: string): string {
  const match = /\/flow-runs\/([^/?#]+)/.exec(url);
  expect(match, `a run screen URL: ${url}`).not.toBeNull();
  return (match as RegExpExecArray)[1] as string;
}

async function flowRunSchedules(request: APIRequestContext, name: string): Promise<Resource[]> {
  const result = await call(request, admin, 'GET', '/api/scheduled-jobs?filter[jobType]=flow.run&page[size]=100');
  expect(result.status, show(result)).toBe(200);
  return resourcesOf(result).filter((job) => json(job.attributes.parameters).flow === name);
}

// A trace or screenshot of a sign-in could hold the password: none, as in acceptance/ui-runtime.
test.use({ trace: 'off', screenshot: 'off' });

test.describe('P3.13 flow designer', forSlice('p3/13'), () => {
  test('a member gets none of the flow screens', async ({ request }) => {
    const reader = need(member, 'MEMBER_TOKEN is not set');
    const manifest = await call(request, reader, 'GET', '/api/ui/manifest');
    expect(manifest.status, show(manifest)).toBe(200);
    const routes = ((manifest.body.included ?? []) as Json[])
      .filter((item) => item.type === 'ui-routes')
      .map((item) => String(json(item.attributes).name));
    for (const screen of SCREENS) {
      expect(routes, `${screen} is not in a member's manifest`).not.toContain(screen);
      const render = await call(request, reader, 'GET', `/api/ui-views/${encodeURIComponent(screen)}/render`);
      expect(render.status, `${screen}: ${show(render)}`).toBe(404);
    }
  });

  test('a new flow from the hub starts inactive with one succeed state', async ({ page, request }) => {
    const name = flowName();
    let id: string | null = null;
    try {
      await signIn(page);
      await page.goto(uiPath('/setup'));
      await page.getByRole('link', { name: /^Flows\b/ }).first().click();
      await expect(page).toHaveURL(/\/flows$/);
      await page.getByTestId('new-button').click();
      await expect(page.getByTestId('flow-new')).toBeVisible();
      await page.getByLabel(/^Name/).fill(name);
      await page.getByLabel(/^Display name/).fill('Acceptance designer flow');
      await page.getByLabel(/^Trigger/).selectOption('manual');
      await page.getByTestId('flow-new-create').click();
      await expect(page).toHaveURL(/\/flows\/flw_[0-9A-Za-z]{22}$/);
      id = /\/flows\/(flw_[0-9A-Za-z]{22})$/.exec(page.url())?.[1] ?? null;
      expect(id).not.toBeNull();
      await expect(page.getByTestId('flow-node-Done')).toHaveAttribute('data-start', 'true');
      const flow = await readFlow(request, id as string);
      expect(flow.name).toBe(name);
      expect(flow.active).toBe(false);
      expect(flow.definition).toEqual({ startAt: 'Done', states: { Done: { type: 'succeed' } } });
    } finally {
      if (id !== null) await deleteFlow(request, admin, id);
    }
  });

  test('a state added from the palette is saved with its transition and position', async ({ page, request }) => {
    const flow = await makeFlow(request, {
      comment: 'acc machine comment',
      startAt: 'Start',
      states: { Start: pass('Done', { comment: 'acc kept' }), Done: { type: 'succeed' } },
    });
    try {
      await signIn(page);
      await openDesigner(page, flow.id);
      await selectState(page, 'Start');
      await page.getByRole('button', { name: /Add a step/ }).click();
      await page.getByTestId('flow-palette-state-pass').focus();
      await page.keyboard.press('Enter');
      await expect(page.getByTestId('flow-node-Pass1')).toBeVisible();
      await selectState(page, 'Pass1');
      await page.getByTestId('flow-inspector').getByLabel(/^Result$/).fill('{"ok": true}');
      expect((await save(page)).status()).toBe(200);
      const saved = await readFlow(request, flow.id);
      const definition = json(saved.definition);
      const states = json(definition.states);
      expect(definition.comment, 'a member without a control is kept').toBe('acc machine comment');
      expect(json(states.Start)).toEqual({ type: 'pass', comment: 'acc kept', next: 'Pass1' });
      expect(json(states.Pass1)).toEqual({ type: 'pass', result: { ok: true }, next: 'Done' });
      const layout = json(saved.layout);
      expect(layout.version).toBe(1);
      const position = json(json(layout.positions)['/states/Pass1']);
      expect(typeof position.x).toBe('number');
      expect(typeof position.y).toBe('number');
    } finally {
      await deleteFlow(request, admin, flow.id);
    }
  });

  test("a task's form comes from its tool and a field can read the run", async ({ page, request }) => {
    const sub = await makeFlow(request, twoStates(), {
      inputSchema: { type: 'object', properties: { n: { type: 'number' } } },
    });
    const main = await makeFlow(request, twoStates(), {
      inputSchema: { type: 'object', properties: { n: { type: 'number' } } },
    });
    try {
      await signIn(page);
      await openDesigner(page, main.id);
      await selectState(page, 'Start');
      await page.getByRole('button', { name: /Add a step/ }).click();
      await page.getByTestId('flow-palette-tool-flow.invoke').focus();
      await page.keyboard.press('Enter');
      await expect(page.getByTestId('flow-node-Task1')).toBeVisible();
      await selectState(page, 'Task1');
      const inspector = page.getByTestId('flow-inspector');
      await inspector.getByRole('textbox', { name: /^flow\b/i }).fill(String(sub.attributes.name));
      await inspector.getByTestId('flow-param-mode-/input').click();
      const path = inspector.getByLabel(/^input$/i);
      await path.fill('$.input');
      await expect(page.getByRole('option', { name: '$.input.n' }), 'the input schema suggests its paths').toBeVisible();
      await path.press('Escape');
      expect((await save(page)).status()).toBe(200);
      const states = await statesOf(request, main.id);
      expect(json(states.Start).next).toBe('Task1');
      expect(json(states.Task1)).toEqual({
        type: 'task',
        tool: 'flow.invoke',
        parameters: { flow: sub.attributes.name, 'input.$': '$.input' },
        next: 'Done',
      });
    } finally {
      await deleteFlow(request, admin, main.id);
      await deleteFlow(request, admin, sub.id);
    }
  });

  test('a catcher added in the designer is saved and named on the canvas', async ({ page, request }) => {
    const sub = await makeFlow(request, twoStates());
    const task: Json = { type: 'task', tool: 'flow.invoke', parameters: { flow: sub.attributes.name }, next: 'Done' };
    const main = await makeFlow(request, { startAt: 'Call', states: { Call: task, Done: { type: 'succeed' } } });
    try {
      await signIn(page);
      await openDesigner(page, main.id);
      await selectState(page, 'Call');
      const inspector = page.getByTestId('flow-inspector');
      await inspector.getByRole('button', { name: 'Add catcher', exact: true }).click();
      const errors = inspector.getByLabel('Catcher 1 errors', { exact: true });
      await expect(errors).toHaveValue('States.ALL');
      await errors.clear();
      await errors.pressSequentially('Flow.Failed, States.Timeout');
      await inspector.getByLabel('Catcher 1 goes to', { exact: true }).selectOption('Done');
      const saved = await save(page);
      expect(saved.status(), await saved.text()).toBe(200);
      expect(json((await statesOf(request, main.id)).Call)).toEqual({
        ...task,
        catch: [{ errorEquals: ['Flow.Failed', 'States.Timeout'], next: 'Done' }],
      });

      await page.reload();
      await expect(page.getByTestId('flow-canvas').getByText('Catch Flow.Failed, States.Timeout').first()).toBeVisible();
      await selectState(page, 'Call');
      await expect(errors, 'a stored catcher shows its errors').toHaveValue('Flow.Failed, States.Timeout');
    } finally {
      await deleteFlow(request, admin, main.id);
      await deleteFlow(request, admin, sub.id);
    }
  });

  test('renaming a state rewrites every transition to it', async ({ page, request }) => {
    const flow = await makeFlow(request, {
      startAt: 'Start',
      states: {
        Start: pass('Check'),
        Check: { type: 'choice', choices: [{ variable: '$.input.n', operator: 'gt', value: 1, next: 'Big' }], default: 'Small' },
        Big: { type: 'succeed' },
        Small: { type: 'succeed' },
      },
    }, { layout: { version: 1, positions: { '/states/Big': { x: 10, y: 20 } } } });
    try {
      await signIn(page);
      await openDesigner(page, flow.id);
      await selectState(page, 'Big');
      await page.getByTestId('flow-state-name').fill('Large');
      await page.getByTestId('flow-state-name').press('Enter');
      await expect(page.getByTestId('flow-node-Large')).toBeVisible();
      expect((await save(page)).status()).toBe(200);
      const saved = await readFlow(request, flow.id);
      const definition = json(saved.definition);
      expect(JSON.stringify(definition)).not.toContain('"Big"');
      const check = json(json(definition.states).Check);
      expect(json((check.choices as unknown[])[0]).next).toBe('Large');
      expect(check.default).toBe('Small');
      const positions = json(json(saved.layout).positions);
      expect(positions['/states/Large']).toEqual({ x: 10, y: 20 });
      expect(positions['/states/Big']).toBeUndefined();
    } finally {
      await deleteFlow(request, admin, flow.id);
    }
  });

  test('deleting a state removes the transitions to it', async ({ page, request }) => {
    const flow = await makeFlow(request, {
      startAt: 'Start',
      states: { Start: pass('Middle'), Middle: { type: 'pass', end: true } },
    });
    try {
      await signIn(page);
      await openDesigner(page, flow.id);
      await selectState(page, 'Middle');
      await page.getByTestId('flow-state-delete').click();
      await expect(page.getByTestId('flow-confirm')).toContainText('Start');
      await page.getByTestId('flow-confirm').getByRole('button', { name: /^Delete/ }).click();
      await expect(page.getByTestId('flow-node-Middle')).toHaveCount(0);
      expect((await save(page)).status()).toBe(200);
      const states = await statesOf(request, flow.id);
      expect(Object.keys(states)).toEqual(['Start']);
      expect(json(states.Start)).toEqual({ type: 'pass', end: true });
    } finally {
      await deleteFlow(request, admin, flow.id);
    }
  });

  test('undo restores a deleted state', async ({ page, request }) => {
    const flow = await makeFlow(request, {
      startAt: 'Start',
      states: { Start: pass('Middle'), Middle: { type: 'pass', end: true } },
    });
    try {
      await signIn(page);
      await openDesigner(page, flow.id);
      await page.getByTestId('flow-node-Middle').focus();
      await page.keyboard.press('Delete');
      await page.getByTestId('flow-confirm').getByRole('button', { name: /^Delete/ }).click();
      await expect(page.getByTestId('flow-node-Middle')).toHaveCount(0);
      await expect(page.getByTestId('flow-designer-dirty')).toBeVisible();
      await page.keyboard.press('ControlOrMeta+z');
      await expect(page.getByTestId('flow-node-Middle')).toBeVisible();
      await expect(page.getByTestId('flow-designer-dirty'), 'the draft equals the saved version again').toHaveCount(0);
    } finally {
      await deleteFlow(request, admin, flow.id);
    }
  });

  test('a refused save marks the state and keeps the draft', async ({ page, request }) => {
    const flow = await makeFlow(request, twoStates());
    try {
      await signIn(page);
      await openDesigner(page, flow.id);
      await selectState(page, 'Start');
      await page.getByTestId('flow-inspector').getByLabel(/^Result path/).fill('$.a[?@.b]');
      const refused = await save(page);
      expect(refused.status()).toBe(422);
      await expect(page.getByTestId('flow-node-Start')).toHaveAttribute('data-problem', 'true');
      await expect(page.locator('[data-testid="flow-problem"][data-code="FLOW_PATH_INVALID"]')).toBeVisible();
      expect(json(json(await statesOf(request, flow.id)).Start).resultPath, 'nothing was stored').toBeUndefined();

      await page.reload();
      await page.getByTestId('flow-draft-restore').getByRole('button', { name: /^Restore/ }).click();
      await selectState(page, 'Start');
      const resultPath = page.getByTestId('flow-inspector').getByLabel(/^Result path/);
      await expect(resultPath).toHaveValue('$.a[?@.b]');
      await resultPath.fill('$.a');
      expect((await save(page)).status()).toBe(200);
      expect(json((await statesOf(request, flow.id)).Start).resultPath).toBe('$.a');
    } finally {
      await deleteFlow(request, admin, flow.id);
    }
  });

  test('a stale save asks before replacing another version', async ({ page, request }) => {
    const flow = await makeFlow(request, twoStates());
    try {
      await signIn(page);
      await openDesigner(page, flow.id);
      await page.getByTestId('flow-designer-tab-settings').click();
      await page.getByTestId('flow-settings').getByLabel(/^Display name/).fill('Mine');
      const theirs = await update(request, admin, `/api/flows/${flow.id}`, 'flows', flow.id, { displayName: 'Theirs' });
      expect(theirs.status, show(theirs)).toBe(200);
      expect((await save(page)).status()).toBe(409);
      await expect(page.getByTestId('flow-conflict')).toBeVisible();
      const overwrite = flowWrite(page);
      await page.getByTestId('flow-conflict-overwrite').click();
      expect((await overwrite).status()).toBe(200);
      expect((await readFlow(request, flow.id)).displayName).toBe('Mine');
    } finally {
      await deleteFlow(request, admin, flow.id);
    }
  });

  test('the activation menu action activates a saved flow', async ({ page, request }) => {
    const flow = await makeFlow(request, twoStates());
    try {
      await signIn(page);
      await openDesigner(page, flow.id);
      await page.getByTestId('flow-designer-more').click();
      const active = page.getByTestId('flow-designer-active');
      await expect(active).toBeEnabled();
      const written = flowWrite(page);
      await active.click();
      expect((await written).status()).toBe(200);
      expect((await readFlow(request, flow.id)).active).toBe(true);

      await page.getByTestId('flow-designer-tab-settings').click();
      await page.getByTestId('flow-settings').getByLabel(/^Description/).fill('An unsaved change');
      await page.getByTestId('flow-designer-more').click();
      await expect(active, 'activation waits for unsaved changes').toBeDisabled();
    } finally {
      await deleteFlow(request, admin, flow.id);
    }
  });

  test('history lists each save and reverts one', async ({ page, request }) => {
    const flow = await makeFlow(request, twoStates(), { displayName: 'Version one' });
    try {
      for (const displayName of ['Version two', 'Version three']) {
        const saved = await update(request, admin, `/api/flows/${flow.id}`, 'flows', flow.id, { displayName });
        expect(saved.status, show(saved)).toBe(200);
      }
      await signIn(page);
      await openDesigner(page, flow.id);
      await page.getByTestId('flow-designer-tab-history').click();
      await expect(page.getByTestId('config-version')).toHaveCount(3);
      await page.locator('[data-testid="config-version"][data-version="1"]').getByRole('button', { name: /^Revert/ }).click();
      const reverted = page.waitForResponse((reply) => reply.request().method() === 'POST' && reply.url().includes('/_revert'));
      await page.getByRole('alertdialog').getByRole('button', { name: /^Revert/ }).click();
      expect((await reverted).ok()).toBe(true);
      expect((await readFlow(request, flow.id)).displayName).toBe('Version one');
      await page.getByTestId('flow-designer-tab-settings').click();
      await expect(page.getByTestId('flow-settings').getByLabel(/^Display name/), 'the draft reloads').toHaveValue('Version one');
    } finally {
      await deleteFlow(request, admin, flow.id);
    }
  });

  test('a test run opens the run screen with each step and its snapshots', async ({ page, request }) => {
    const flow = await makeFlow(request, {
      startAt: 'Start',
      states: {
        Start: pass('Done', { parameters: { 'amount.$': '$.input.amount' }, resultPath: '$.echo' }),
        Done: { type: 'succeed' },
      },
    }, {
      inputSchema: { type: 'object', required: ['amount'], properties: { amount: { type: 'number', title: 'Amount' } } },
    });
    try {
      await signIn(page);
      await openDesigner(page, flow.id);
      const testButton = page.getByTestId('flow-designer-test');
      await page.getByTestId('flow-designer-tab-settings').click();
      await page.getByTestId('flow-settings').getByLabel(/^Description/).fill('An unsaved change');
      await expect(testButton, 'only the saved version is tested').toBeDisabled();
      await page.keyboard.press('ControlOrMeta+z');
      await expect(testButton).toBeEnabled();

      await testButton.click();
      await page.getByTestId('flow-test-dialog').getByLabel(/^Amount/).fill('7');
      await page.getByTestId('flow-test-run').click();
      await expect(page).toHaveURL(/\/flow-runs\/[^/]+$/);
      const runId = runIdOf(page.url());
      await expect(page.getByTestId('flow-run')).toHaveAttribute('data-status', 'SUCCEEDED', { timeout: RUN_WAIT_MS });
      await expect(page.locator('[data-testid="flow-run-step"][data-state="Done"]')).toBeVisible();
      await page.locator('[data-testid="flow-run-step"][data-state="Start"]').click();
      await expect(page.getByTestId('flow-run-step-input')).toContainText('amount');
      await expect(page.getByTestId('flow-run-step-output')).toContainText('echo');

      const run = await call(request, admin, 'GET', `/api/flow-runs/${runId}`);
      expect(run.status, show(run)).toBe(200);
      expect(resourceOf(run).attributes.test).toBe(true);
      expect(relatedId(resourceOf(run), 'flow')).toBe(flow.id);
    } finally {
      await deleteFlow(request, admin, flow.id);
    }
  });

  test('the run screen draws the version the run pinned', async ({ page, request }) => {
    const flow = await makeFlow(request, twoStates(), { active: true });
    try {
      const runId = await launchedRunId(request, flow.id, {});
      const renamed = await update(request, admin, `/api/flows/${flow.id}`, 'flows', flow.id, {
        definition: { startAt: 'Start', states: { Start: pass('Finish'), Finish: { type: 'succeed' } } },
      });
      expect(renamed.status, show(renamed)).toBe(200);
      await signIn(page);
      await page.goto(uiPath(`/flow-runs/${runId}`));
      const canvas = page.getByTestId('flow-run-canvas');
      await expect(canvas.getByTestId('flow-node-Done')).toBeVisible();
      await expect(canvas.getByTestId('flow-node-Done')).toHaveAttribute('data-status', 'SUCCEEDED');
      await expect(canvas.getByTestId('flow-node-Finish')).toHaveCount(0);
    } finally {
      await deleteFlow(request, admin, flow.id);
    }
  });

  test('retry from the run screen opens the new run', async ({ page, request }) => {
    const flow = await makeFlow(request, {
      startAt: 'Start',
      states: { Start: pass('Boom'), Boom: { type: 'fail', error: 'Acc.Boom', cause: 'acceptance' } },
    }, { active: true });
    try {
      const failed = await launchedRunId(request, flow.id, {});
      await signIn(page);
      await page.goto(uiPath(`/flow-runs/${failed}`));
      await expect(page.getByTestId('flow-run')).toHaveAttribute('data-status', 'FAILED');
      await expect(page.getByTestId('flow-run-cancel'), 'a final run cannot be cancelled').toHaveCount(0);
      await page.getByTestId('flow-run-retry').click();
      await page.getByTestId('flow-run-retry-full').click();
      await expect(page).not.toHaveURL(new RegExp(`/flow-runs/${failed}$`));
      const retried = runIdOf(page.url());
      const run = await call(request, admin, 'GET', `/api/flow-runs/${retried}`);
      expect(run.status, show(run)).toBe(200);
      expect(relatedId(resourceOf(run), 'retryOf')).toBe(failed);
      expect(json(resourceOf(run).attributes.trigger).type).toBe('retry');
    } finally {
      await deleteFlow(request, admin, flow.id);
    }
  });

  test('the run monitor filters by status and keeps test runs apart', async ({ page, request }) => {
    const flow = await makeFlow(request, {
      startAt: 'Check',
      states: {
        Check: { type: 'choice', choices: [{ variable: '$.input.fail', operator: 'eq', value: true, next: 'Boom' }], default: 'Done' },
        Boom: { type: 'fail', error: 'Acc.Boom' },
        Done: { type: 'succeed' },
      },
    }, { active: true });
    const name = String(flow.attributes.name);
    try {
      await launchedRunId(request, flow.id, { fail: false });
      await launchedRunId(request, flow.id, { fail: true });
      await launchedRunId(request, flow.id, { fail: false }, { test: true });
      await signIn(page);
      await page.goto(uiPath('/flow-runs'));
      await expect(page.getByTestId('data-table')).toBeVisible();
      const rows = page.getByTestId(/^row-\d+$/);
      // The list can render again without its filter while the shell re-reads the manifest (gate
      // 43122099218, all-in-one: five manifest reads in 6 s, then all 14 runs): type it until it holds.
      await expect(async () => {
        await page.getByTestId('filter-flowName').fill(name);
        await page.getByTestId('filter-flowName').press('Enter');
        await expect(rows, 'live runs only').toHaveCount(2, { timeout: 5_000 });
      }).toPass({ timeout: 30_000 });
      await page.getByTestId('filter-status').selectOption({ label: 'Failed' });
      await expect(rows).toHaveCount(1);
      await expect(rows.first()).toContainText('FAILED');
      await page.getByTestId('filter-status').selectOption({ index: 0 });
      await page.getByTestId('filter-test').selectOption({ label: 'Test' });
      await expect(rows, 'test runs are listed only when asked').toHaveCount(1);
      await expect(rows.first()).toContainText('SUCCEEDED');
    } finally {
      await deleteFlow(request, admin, flow.id);
    }
  });

  test('a schedule added in the designer runs now and shows its run', async ({ page, request }) => {
    const flow = await makeFlow(request, twoStates(), { active: true });
    const name = String(flow.attributes.name);
    let jobId: string | null = null;
    try {
      await signIn(page);
      await openDesigner(page, flow.id);
      await page.getByTestId('flow-designer-tab-settings').click();
      const schedules = page.getByTestId('flow-schedules');
      await schedules.getByTestId('flow-schedule-add').click();
      await schedules.getByLabel(/^Cron/).fill('0 3 * * *');
      await schedules.getByLabel(/^Time zone/).fill('UTC');
      await schedules.getByLabel(/^Run as/).fill(adminLogin());
      // The save posts once and never retries (a write). In gate 43023081834 no POST reached core
      // and the unbounded wait used the whole test budget, so the wait is bounded and reports what
      // the browser saw: a failed request and the form's refusal.
      const isSchedulePost = (method: string, url: string) => method === 'POST' && /\/api\/scheduled-jobs(\?|$)/.test(url);
      const failures: string[] = [];
      page.on('requestfailed', (req) => {
        if (isSchedulePost(req.method(), req.url())) failures.push(req.failure()?.errorText ?? 'failed');
      });
      const created = page
        .waitForResponse((reply) => isSchedulePost(reply.request().method(), reply.url()), { timeout: 60_000 })
        .catch(async (error: unknown) => {
          const shown = await schedules.getByRole('alert').allTextContents();
          throw new Error(`no answer to the schedule's POST: request failures ${JSON.stringify(failures)}, form ${JSON.stringify(shown)}`, { cause: error });
        });
      await schedules.getByTestId('flow-schedule-save').click();
      expect((await created).status()).toBe(201);
      const jobs = await flowRunSchedules(request, name);
      expect(jobs).toHaveLength(1);
      jobId = (jobs[0] as Resource).id;
      expect(jobs[0]?.attributes).toMatchObject({ jobType: 'flow.run', cron: '0 3 * * *', timeZone: 'UTC' });

      const row = schedules.locator(`[data-testid="flow-schedule"][data-id="${jobId}"]`);
      await row.getByTestId('job-runs-run-now').click();
      await expect(row.locator('[data-testid="job-run"]').first()).toHaveAttribute('data-status', 'SUCCEEDED', { timeout: RUN_WAIT_MS });
    } finally {
      if (jobId !== null) await deleteScheduledJob(request, admin, jobId);
      await deleteFlow(request, admin, flow.id);
    }
  });

  test('the scheduled jobs page lists every job and runs one now', async ({ page, request }) => {
    const listed = await call(request, admin, 'GET', `/api/scheduled-jobs?filter[jobType]=${RETENTION_TYPE}`);
    expect(listed.status, show(listed)).toBe(200);
    const retention = resourcesOf(listed)[0];
    expect(retention, 'every tenant has the seeded retention job (spec p3/01 C15)').toBeDefined();
    const job = retention as Resource;
    const runsBefore = async (): Promise<number> => {
      const runs = await call(request, admin, 'GET', `/api/job-runs?filter[scheduledJob]=${job.id}&page[size]=100`);
      expect(runs.status, show(runs)).toBe(200);
      return resourcesOf(runs).length;
    };
    const before = await runsBefore();
    await signIn(page);
    await page.goto(uiPath('/setup'));
    await page.getByRole('link', { name: /^Scheduled jobs\b/ }).first().click();
    await expect(page).toHaveURL(/\/scheduled-jobs$/);
    await page.getByTestId('data-table').getByText(String(job.attributes.name), { exact: true }).click();
    await expect(page).toHaveURL(new RegExp(`/scheduled-jobs/${job.id}$`));
    await expect(page.getByTestId('config-editor')).toBeVisible();
    const posted = page.waitForResponse((reply) => reply.request().method() === 'POST' && /\/api\/job-runs(\?|$)/.test(reply.url()));
    await page.getByTestId('job-runs').getByTestId('job-runs-run-now').click();
    expect((await posted).status()).toBe(201);
    await expect.poll(runsBefore, { timeout: RUN_WAIT_MS }).toBeGreaterThan(before);
    await expect(page.getByTestId('job-runs').locator('[data-testid="job-run"]').first()).toBeVisible();
  });

  test('the designer passes an accessibility scan', async ({ page, request }) => {
    const flow = await makeFlow(request, {
      startAt: 'Start',
      states: {
        Start: pass('Check'),
        Check: { type: 'choice', choices: [{ variable: '$.input.n', operator: 'gt', value: 1, next: 'Big' }], default: 'Small' },
        Big: { type: 'succeed' },
        Small: { type: 'fail', error: 'Acc.Small' },
      },
    });
    try {
      await signIn(page);
      await openDesigner(page, flow.id);
      await selectState(page, 'Check');
      const axe = await new AxeBuilder({ page }).include('[data-testid="flow-designer"]').analyze();
      expect(axe.violations.filter((item) => ['serious', 'critical'].includes(item.impact ?? ''))).toEqual([]);
    } finally {
      await deleteFlow(request, admin, flow.id);
    }
  });
});
