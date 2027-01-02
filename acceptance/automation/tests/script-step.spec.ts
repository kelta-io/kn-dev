/**
 * P8.42 — a JavaScript step in a flow: the core tool `script.run`
 * (spec: kn-dev/specs/p8/42-flow-script-step.md, §6).
 *
 * Kelta Next only, through the public API and, in the last describe, the flow designer. Status
 * (2027-01-01): written with the spec, not yet run; every case skips until slice p8/42 is built.
 * The browser cases' selectors are this file's proposal: the implementer may rename one in the
 * slice's PR, changing these cases with it.
 *
 * Each case makes and deletes its own flows; one worker, in order (the suite's config).
 */
import { expect, test, type APIRequestContext, type Page } from '@playwright/test';

import {
  admin,
  call,
  create,
  errorsOf,
  expectError,
  isRecord,
  member,
  need,
  resourceOf,
  show,
  uniqueName,
  update,
  type ApiResult,
  type Client,
} from '../support/api';
import { signIn, test as browserTest, uiPath } from '../support/browser';
import { createFlow, deleteFlow, errorNameOf, finishedRun, launched, outputOf, postFlow } from '../support/flows';
import { callTool, documentOf, mcpInstalled } from '../support/mcp';
import { forSlice } from '../support/slices';

type Json = Record<string, unknown>;

const EVALUATIONS = '/api/flow-script-evaluations';
const SOURCE_POINTER = '/data/attributes/definition/states/Script/parameters/source';

const json = (value: unknown): Json => (isRecord(value) ? value : {});
const flowName = (): string => uniqueName('acc-script').replace(/_/g, '-');

/** A module whose default export returns `expression`, an expression over `state`. */
const returning = (expression: string): string => `export default function (state) {\n  return ${expression};\n}\n`;

/** One script step, then the end: the run's output is the state with the result at `$.result`. */
const scriptFlow = (source: string, step: Json = {}): Json => ({
  startAt: 'Script',
  states: {
    Script: {
      type: 'task',
      tool: 'script.run',
      parameters: { source, 'input.$': '$' },
      resultPath: '$.result',
      end: true,
      ...step,
    },
  },
});

/** Runs `definition` once with `input` and returns the final run; the flow is deleted after. */
async function runOnce(request: APIRequestContext, definition: Json, input: unknown = {}) {
  const flow = await createFlow(request, admin, { name: flowName(), definition });
  try {
    return await finishedRun(request, admin, await launched(request, admin, flow.id, input));
  } finally {
    await deleteFlow(request, admin, flow.id);
  }
}

/** The step result of one successful run of `source`. */
async function resultOf(request: APIRequestContext, source: string, input: unknown = {}): Promise<unknown> {
  const run = await runOnce(request, scriptFlow(source), input);
  expect(run.attributes.status, JSON.stringify(run.attributes.error)).toBe('SUCCEEDED');
  return outputOf(run).result;
}

const evaluate = (request: APIRequestContext, attributes: Json, client: Client = admin): Promise<ApiResult> =>
  create(request, client, EVALUATIONS, 'flow-script-evaluations', attributes);

/** The attributes of an evaluation; asserts 201 and that nothing may cache it. */
async function evaluated(request: APIRequestContext, attributes: Json): Promise<Json> {
  const result = await evaluate(request, attributes);
  expect(result.status, show(result)).toBe(201);
  expect(result.headers['cache-control']).toContain('no-store');
  return resourceOf(result).attributes;
}

test.describe('P8.42 the script step', forSlice('p8/42'), () => {
  test('a later step uses what the script returns', async ({ request }) => {
    const source = [
      'export default function (state) {',
      '  const lines = state.input.lines;',
      '  return { total: lines.reduce((sum, line) => sum + line.amount, 0), seen: Object.keys(state).sort() };',
      '}',
    ].join('\n');
    const run = await runOnce(
      request,
      {
        startAt: 'Total',
        states: {
          Total: {
            type: 'task',
            tool: 'script.run',
            parameters: { source, 'input.$': '$' },
            resultPath: '$.total',
            next: 'Size',
          },
          Size: {
            type: 'choice',
            choices: [{ variable: '$.total.total', operator: 'gt', value: 40, next: 'Big' }],
            default: 'Small',
          },
          Big: { type: 'pass', result: 'big', resultPath: '$.size', end: true },
          Small: { type: 'pass', result: 'small', resultPath: '$.size', end: true },
        },
      },
      { lines: [{ amount: 20 }, { amount: 22 }] },
    );
    expect(run.attributes.status, JSON.stringify(run.attributes.error)).toBe('SUCCEEDED');
    expect(outputOf(run)).toMatchObject({
      input: { lines: [{ amount: 20 }, { amount: 22 }] },
      total: { total: 42, seen: ['input', 'run', 'trigger'] },
      size: 'big',
    });
  });

  test('the script sees only the input its step names', async ({ request }) => {
    const definition = scriptFlow('export default (input) => input;', {
      parameters: { source: 'export default (input) => input;', input: { rate: 2, order: { 'id.$': '$.input.id' } } },
    });
    const run = await runOnce(request, definition, { id: 'o-1', note: 'not passed' });
    expect(run.attributes.status, JSON.stringify(run.attributes.error)).toBe('SUCCEEDED');
    expect(outputOf(run).result).toEqual({ rate: 2, order: { id: 'o-1' } });
  });

  test('helpers, async functions and every JSON value work', async ({ request }) => {
    const source = [
      'const twice = (n) => n * 2;',
      'export default async function (state) {',
      '  const n = await Promise.resolve(state.input.n);',
      '  return [twice(n), "text", true, null, { nested: [1.5] }, new Date(0)];',
      '}',
    ].join('\n');
    expect(await resultOf(request, source, { n: 21 })).toEqual([42, 'text', true, null, { nested: [1.5] }, '1970-01-01T00:00:00.000Z']);
    expect(await resultOf(request, 'export default function () {}'), 'nothing returned is null').toBeNull();
  });

  test('a value with no JSON form is Script.InvalidResult', async ({ request }) => {
    for (const expression of ['() => 1', '10n', '(() => { const a = {}; a.a = a; return a; })()', 'new Promise(() => {})']) {
      const answer = await evaluated(request, { source: returning(expression), input: {} });
      expect(answer.status, expression).toBe('FAILED');
      expect(json(answer.error).name, expression).toBe('Script.InvalidResult');
    }
    const run = await runOnce(request, scriptFlow(returning('10n')));
    expect(run.attributes.status).toBe('FAILED');
    expect(errorNameOf(run)).toBe('Script.InvalidResult');
  });

  test('a bad script is refused at save, at its place', async ({ request }) => {
    const refused = async (definition: Json, pointer: string, constraint: string): Promise<Json> => {
      const result = await postFlow(request, admin, { name: flowName(), definition });
      if (result.status === 201) await deleteFlow(request, admin, resourceOf(result).id);
      const error = expectError(result, 422, 'FLOW_PARAMETERS_INVALID', pointer);
      expect(json(error.meta).constraint, show(result)).toBe(constraint);
      return json(error.meta);
    };

    const syntax = await refused(scriptFlow('export default function () {\n  return 1 +;\n}\n'), SOURCE_POINTER, 'scriptSyntax');
    expect(syntax.line).toBe(2);
    expect(syntax.column).toBeGreaterThan(0);
    await refused(scriptFlow('import x from "x";\nexport default () => x;'), SOURCE_POINTER, 'scriptSyntax');
    await refused(scriptFlow('function run() { return 1; }'), SOURCE_POINTER, 'scriptExport');

    const parameters = '/data/attributes/definition/states/Script/parameters';
    await refused(
      scriptFlow('', { parameters: { 'source.$': '$.input.code', 'input.$': '$' } }),
      `${parameters}/source.$`,
      'literalOnly',
    );
    await refused(scriptFlow('', { parameters: { source: returning('1') } }), parameters, 'required');

    const inBranch = {
      startAt: 'Both',
      states: { Both: { type: 'parallel', branches: [scriptFlow('export default (')], end: true } },
    };
    await refused(inBranch, '/data/attributes/definition/states/Both/branches/0/states/Script/parameters/source', 'scriptSyntax');
  });

  test('a script finds no network, records, timers or modules', async ({ request }) => {
    const names = ['fetch', 'XMLHttpRequest', 'WebSocket', 'require', 'process', 'setTimeout', 'setInterval', 'WebAssembly', 'kn'];
    const source = returning(`{ found: ${JSON.stringify(names)}.filter((name) => name in globalThis), at: Date.now() }`);
    const before = Date.now();
    const result = json(await resultOf(request, source));
    expect(result.found).toEqual([]);
    expect(Math.abs(Number(result.at) - before), 'the clock is the time of the call').toBeLessThan(120_000);

    const dynamic = 'export default async function () {\n  return await import("node:fs");\n}\n';
    const answer = await evaluated(request, { source: dynamic, input: {} });
    expect(json(answer.error).name).toBe('Script.Failed');
  });

  test('nothing stays between two calls', async ({ request }) => {
    const source = 'let count = 0;\nexport default () => {\n  globalThis.seen = (globalThis.seen ?? 0) + 1;\n  return [++count, globalThis.seen];\n};\n';
    const definition = scriptFlow(source, { resultPath: '$.first', end: undefined, next: 'Again' });
    const states = json(definition.states);
    const run = await runOnce(request, {
      ...definition,
      states: { ...states, Again: { ...json(states.Script), resultPath: '$.second', next: undefined, end: true } },
    });
    expect(run.attributes.status, JSON.stringify(run.attributes.error)).toBe('SUCCEEDED');
    expect(outputOf(run)).toMatchObject({ first: [1, 1], second: [1, 1] });
  });

  test('a thrown error names itself and its line, and a catcher takes it', async ({ request }) => {
    const source = 'export default function (state) {\n  const order = state.input.order;\n  return order.amount;\n}\n';
    const failed = await runOnce(request, scriptFlow(source));
    expect(failed.attributes.status).toBe('FAILED');
    expect(errorNameOf(failed)).toBe('Script.Failed');
    const cause = String(json(failed.attributes.error).cause);
    expect(cause).toMatch(/^TypeError: /);
    expect(cause).toMatch(/\(line 3, column \d+\)$/);

    const definition = scriptFlow('export default () => {\n  throw new RangeError("too many lines");\n};\n', {
      catch: [{ errorEquals: ['Script.Failed'], resultPath: '$.error', next: 'Recovered' }],
    });
    const caught = await runOnce(request, {
      ...definition,
      states: { ...json(definition.states), Recovered: { type: 'pass', result: true, resultPath: '$.recovered', end: true } },
    });
    expect(caught.attributes.status, JSON.stringify(caught.attributes.error)).toBe('SUCCEEDED');
    expect(outputOf(caught).recovered).toBe(true);
    expect(json(outputOf(caught).error)).toMatchObject({
      name: 'Script.Failed',
      cause: expect.stringMatching(/^RangeError: too many lines \(line 2, column \d+\)$/),
    });
  });

  test('an endless script stops and the flow can catch it', async ({ request }) => {
    const definition = scriptFlow('export default () => {\n  for (;;);\n};\n', {
      // Which limit ends it first depends on the tenant's settings (spec R13).
      catch: [{ errorEquals: ['Script.LimitExceeded', 'States.Timeout'], resultPath: '$.error', next: 'Stopped' }],
    });
    const run = await runOnce(request, {
      ...definition,
      states: { ...json(definition.states), Stopped: { type: 'succeed' } },
    });
    expect(run.attributes.status, JSON.stringify(run.attributes.error)).toBe('SUCCEEDED');
    expect(['Script.LimitExceeded', 'States.Timeout']).toContain(json(outputOf(run).error).name);
  });

  test('each save keeps the script, and a revert brings it back', async ({ request }) => {
    const sourceOf = async (id: string): Promise<unknown> => {
      const read = await call(request, admin, 'GET', `/api/flows/${id}`);
      expect(read.status, show(read)).toBe(200);
      const script = json(json(json(resourceOf(read).attributes.definition).states).Script);
      return json(script.parameters).source;
    };
    const first = returning('1');
    const second = returning('2');
    const flow = await createFlow(request, admin, { name: flowName(), definition: scriptFlow(first) });
    try {
      const saved = await update(request, admin, `/api/flows/${flow.id}`, 'flows', flow.id, { definition: scriptFlow(second) });
      expect(saved.status, show(saved)).toBe(200);
      expect(await sourceOf(flow.id)).toBe(second);
      const broken = await update(request, admin, `/api/flows/${flow.id}`, 'flows', flow.id, { definition: scriptFlow('export default (') });
      expectError(broken, 422, 'FLOW_PARAMETERS_INVALID', SOURCE_POINTER);
      expect(await sourceOf(flow.id), 'a refused save changes nothing').toBe(second);

      const run = await finishedRun(request, admin, await launched(request, admin, flow.id, {}));
      expect(outputOf(run).result, 'a run uses the newest version').toBe(2);

      const reverted = await call(request, admin, 'POST', `/api/flows/${flow.id}/_revert`, {
        data: { type: 'metadata-reverts', attributes: { version: 1 } },
      });
      expect([200, 201], show(reverted)).toContain(reverted.status);
      expect(await sourceOf(flow.id)).toBe(first);
    } finally {
      await deleteFlow(request, admin, flow.id);
    }
  });
});

test.describe('P8.42 trying a script', forSlice('p8/42'), () => {
  test('a trial answers the output, the lines and what it used', async ({ request }) => {
    const source = 'export default (state) => {\n  console.log("amount", state.input.amount);\n  console.warn("careful");\n  return { total: state.input.amount * 2 };\n};\n';
    const answer = await evaluated(request, { source, input: { input: { amount: 21 } } });
    expect(answer).toMatchObject({
      status: 'SUCCEEDED',
      output: { total: 42 },
      logs: [
        { level: 'info', message: 'amount 21' },
        { level: 'warn', message: 'careful' },
      ],
    });
    expect(answer.error).toBeUndefined();
    const usage = json(answer.usage);
    expect(Number(usage.fuel)).toBeGreaterThan(0);
    expect(Number(usage.memoryBytes)).toBeGreaterThan(0);
  });

  test('a trial reports an error as its answer', async ({ request }) => {
    const thrown = await evaluated(request, { source: 'export default () => {\n  console.log("before");\n  return missing;\n};\n', input: null });
    expect(thrown).toMatchObject({ status: 'FAILED', error: { name: 'Script.Failed', line: 3 }, logs: [{ message: 'before' }] });
    expect(String(json(thrown.error).cause)).toContain('missing');
    expect(thrown.output).toBeUndefined();

    const invalid = await evaluated(request, { source: 'export default () => {\n  return (;\n};\n', input: {} });
    expect(invalid).toMatchObject({ status: 'FAILED', error: { name: 'Script.Invalid', line: 2 } });
  });

  test('a source is checked without running it', async ({ request }) => {
    const source = 'throw new Error("this runs only with an input");\nexport default () => 1;\n';
    const checked = await evaluated(request, { source });
    expect(checked.status).toBe('VALID');
    expect(checked.output).toBeUndefined();
    const ran = await evaluated(request, { source, input: {} });
    expect(json(ran.error).name).toBe('Script.Failed');
    const noExport = await evaluated(request, { source: 'const a = 1;' });
    expect(noExport).toMatchObject({ status: 'FAILED', error: { name: 'Script.Invalid' } });
  });

  test('a member can neither try nor save a script', async ({ request }) => {
    const reader = need(member, 'MEMBER_TOKEN is not set');
    expectError(await evaluate(request, { source: returning('1'), input: {} }, reader), 403, 'FORBIDDEN');
    const saved = await postFlow(request, reader, { name: flowName(), definition: scriptFlow(returning('1')) });
    expect(saved.status, show(saved)).toBe(403);
  });

  test('a trial stores nothing to read back', async ({ request }) => {
    const result = await evaluate(request, { source: returning('1'), input: {} });
    expect(result.status, show(result)).toBe(201);
    const read = await call(request, admin, 'GET', `${EVALUATIONS}/${resourceOf(result).id}`);
    expect([404, 405], show(read)).toContain(read.status);
    expect(errorsOf(read).length, show(read)).toBeGreaterThan(0);
  });

  test('an agent can try a script', async ({ request }) => {
    test.skip(!(await mcpInstalled(request, admin)), 'kn-mcp is not installed in tenant A');
    const answer = await callTool(
      request,
      admin,
      'create_flow_script_evaluation',
      { attributes: { source: returning('state.input.n + 1'), input: { input: { n: 41 } } } },
      'admin',
    );
    expect(JSON.stringify(documentOf(answer))).toContain('"output":42');
  });
});

/** Opens the designer on `id` and selects `state` through the outline (spec p3/13 C20). */
async function openStep(page: Page, id: string, state: string): Promise<void> {
  await page.goto(uiPath(`/flows/${id}`));
  await expect(page.getByTestId('flow-canvas')).toBeVisible();
  await page.getByRole('button', { name: 'Outline', exact: true }).click();
  await page.getByTestId(`flow-outline-${state}`).click();
  await expect(page.getByTestId('flow-inspector')).toBeVisible();
}

// A trace or screenshot of a sign-in could hold the password: none, as in flow-designer.spec.ts.
browserTest.use({ trace: 'off', screenshot: 'off' });

browserTest.describe('P8.42 the script editor', forSlice('p8/42'), () => {
  browserTest('an admin types a script, saves it and the flow uses it', async ({ page, request }) => {
    const flow = await createFlow(request, admin, {
      name: flowName(),
      definition: { startAt: 'Start', states: { Start: { type: 'pass', next: 'Done' }, Done: { type: 'succeed' } } },
    });
    try {
      await signIn(page);
      await openStep(page, flow.id, 'Start');
      await page.getByRole('button', { name: /Add a step/ }).click();
      await page.getByTestId('flow-palette-tool-script.run').focus();
      await page.keyboard.press('Enter');
      // The step added is the one selected: its inspector opens.
      await expect(page.getByTestId('flow-inspector').getByLabel('State name')).toHaveValue('Task1');

      const source = page.getByTestId('flow-script-source');
      await expect(source, 'a new step starts with a working script').toHaveValue(/export default/);
      await expect(page.getByTestId('flow-param-mode-/source'), 'code never comes from the run').toHaveCount(0);
      await source.fill(returning('state.input.n * 2'));
      const written = page.waitForResponse((reply) => reply.request().method() === 'PATCH' && /\/api\/flows\//.test(reply.url()));
      await page.getByTestId('flow-designer-save').click();
      expect((await written).status()).toBe(200);

      const run = await finishedRun(request, admin, await launched(request, admin, flow.id, { n: 21 }));
      expect(run.attributes.status, JSON.stringify(run.attributes.error)).toBe('SUCCEEDED');
      expect(outputOf(run), 'the designer wrote a result path, so the state is kept').toMatchObject({ input: { n: 21 }, task1: 42 });
    } finally {
      await deleteFlow(request, admin, flow.id);
    }
  });

  browserTest('the dialog tries an unsaved script and goes to the error', async ({ page, request }) => {
    const flow = await createFlow(request, admin, { name: flowName(), active: false, definition: scriptFlow(returning('1')) });
    try {
      await signIn(page);
      await openStep(page, flow.id, 'Script');
      await page.getByTestId('flow-script-try').click();
      const dialog = page.getByTestId('flow-script-dialog');
      await dialog.getByTestId('flow-script-source').fill(returning('state.input.n * 2'));
      await dialog.getByTestId('flow-script-sample').fill('{"input": {"n": 4}}');
      await dialog.getByTestId('flow-script-run').click();
      await expect(dialog.getByTestId('flow-script-output')).toHaveText('8');

      await dialog.getByTestId('flow-script-source').fill('export default () => {\n  return (;\n};\n');
      await dialog.getByTestId('flow-script-run').click();
      const error = dialog.getByTestId('flow-script-error');
      await expect(error).toContainText('line 2', { ignoreCase: true });
      await error.getByRole('button').click();
      await expect(dialog.getByTestId('flow-script-source')).toBeFocused();

      const read = await call(request, admin, 'GET', `/api/flows/${flow.id}`);
      expect(JSON.stringify(resourceOf(read).attributes.definition), 'a trial saves nothing').toContain('return 1;');
    } finally {
      await deleteFlow(request, admin, flow.id);
    }
  });
});
