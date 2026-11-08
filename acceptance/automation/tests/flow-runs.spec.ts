/**
 * P3.03 — flow runs: launch, steps, errors, retry and catch, parallel and map, subflows, cancel,
 * retry runs, schedules (spec: kn-dev/specs/p3/03-flow-runs.md, §6).
 *
 * Kelta Next only. Black-box through `/api/flows`, `/api/flow-runs` and `/api/scheduled-jobs`.
 * Status (2026-11-08): written with the spec, not yet run; every case skips until slice p3/03 is
 * built. Environment: support/api.ts.
 *
 * Slice p3/03's only tools are `flow.invoke` and tenant subflow tools, so failures come from
 * `fail` states inside subflows, and no case writes a record (record tools are slice p3/06).
 * Each case deletes the flows and scheduled jobs it created; runs stay until retention.
 */
import { expect, test, type APIRequestContext } from '@playwright/test';

import {
  RUN_WAIT_MS,
  admin,
  call,
  create,
  expectError,
  isRecord,
  member,
  need,
  resourceOf,
  resourcesOf,
  show,
  tenantB,
  update,
  until,
  type Client,
} from '../support/api';
import {
  createFlow,
  createScheduledJob,
  deleteFlow,
  deleteScheduledJob,
  errorNameOf,
  finishedJobRun,
  finishedRun,
  jobRuns,
  launch,
  launched,
  outputOf,
  passThrough,
  relatedId,
  runSteps,
} from '../support/flows';
import { forSlice } from '../support/slices';

/** A choice on `$.input.amount`: over 100 passes `{size: big}` to `$.verdict`, else small. */
const SIZER = {
  startAt: 'Size',
  states: {
    Size: { type: 'choice', choices: [{ variable: '$.input.amount', operator: 'gt', value: 100, next: 'Big' }], default: 'Small' },
    Big: { type: 'pass', result: { size: 'big' }, resultPath: '$.verdict', end: true },
    Small: { type: 'pass', result: { size: 'small' }, resultPath: '$.verdict', end: true },
  },
};

/** A flow that always fails with `Acc.Boom`. */
const BOOM = { startAt: 'Boom', states: { Boom: { type: 'fail', error: 'Acc.Boom', cause: 'it failed on purpose' } } };

async function ownEmail(request: APIRequestContext, client: Client): Promise<string> {
  const me = await call(request, client, 'GET', '/api/me');
  expect(me.status, show(me)).toBe(200);
  return String(resourceOf(me).attributes.email);
}

async function ownId(request: APIRequestContext, client: Client): Promise<string> {
  const me = await call(request, client, 'GET', '/api/me');
  return resourceOf(me).id;
}

test.describe('P3.03 flow runs', forSlice('p3/03'), () => {
  const flows: string[] = [];
  const jobs: string[] = [];
  test.afterEach(async ({ request }) => {
    for (const id of jobs.splice(0)) await deleteScheduledJob(request, admin, id);
    for (const id of flows.splice(0).reverse()) await deleteFlow(request, admin, id);
  });

  async function flow(request: APIRequestContext, attributes: Record<string, unknown>): Promise<string> {
    const created = await createFlow(request, admin, attributes);
    flows.push(created.id);
    return created.id;
  }

  test('a launched flow branches on its input and succeeds', async ({ request }) => {
    const id = await flow(request, { definition: SIZER });
    const big = await finishedRun(request, admin, await launched(request, admin, id, { amount: 500 }));
    expect(big.attributes.status).toBe('SUCCEEDED');
    expect(outputOf(big).verdict).toEqual({ size: 'big' });
    expect(outputOf(big).input, 'the input is at $.input once').toEqual({ amount: 500 });
    const small = await finishedRun(request, admin, await launched(request, admin, id, { amount: 5 }));
    expect(outputOf(small).verdict).toEqual({ size: 'small' });
  });

  test('each state of a run logs one step in order', async ({ request }) => {
    const id = await flow(request, { definition: SIZER, stepLogging: 'full' });
    const runId = await launched(request, admin, id, { amount: 5 });
    await finishedRun(request, admin, runId);
    const steps = await runSteps(request, admin, runId);
    expect(steps.map((s) => s.attributes.stateName)).toEqual(['Size', 'Small']);
    for (const step of steps) {
      expect(step.attributes.status).toBe('SUCCEEDED');
      expect(typeof step.attributes.durationMs).toBe('number');
      expect(step.attributes.attempt).toBe(1);
    }
  });

  test('errors-only logging keeps only the failed step', async ({ request }) => {
    const id = await flow(request, {
      stepLogging: 'errors',
      definition: { startAt: 'Ok', states: { Ok: { type: 'pass', next: 'Boom' }, Boom: BOOM.states.Boom } },
    });
    const runId = await launched(request, admin, id, {});
    await finishedRun(request, admin, runId);
    const steps = await runSteps(request, admin, runId);
    expect(steps.map((s) => s.attributes.stateName)).toEqual(['Boom']);
  });

  test("input outside the flow's input schema is refused at its pointer", async ({ request }) => {
    const id = await flow(request, {
      inputSchema: { type: 'object', required: ['amount'], properties: { amount: { type: 'integer' } } },
      definition: SIZER,
    });
    const result = await launch(request, admin, id, { amount: 'lots' });
    expectError(result, 422, 'FLOW_INPUT_INVALID', '/data/attributes/input/amount');
  });

  test('an inactive flow is refused with FLOW_INACTIVE', async ({ request }) => {
    const id = await flow(request, { active: false });
    expectError(await launch(request, admin, id, {}), 409, 'FLOW_INACTIVE');
  });

  test('a test run runs an inactive flow and is marked test', async ({ request }) => {
    const id = await flow(request, { active: false });
    const run = await finishedRun(request, admin, await launched(request, admin, id, {}, { test: true }));
    expect(run.attributes).toMatchObject({ status: 'SUCCEEDED', test: true });
    const listed = await call(request, admin, 'GET', `/api/flow-runs?filter[flow]=${id}`);
    expect(resourcesOf(listed).map((r) => r.id), 'test runs are listed only with filter[test]').not.toContain(run.id);
  });

  test('a member cannot launch a flow', async ({ request }) => {
    const asMember = need(member, 'MEMBER_TOKEN is not set');
    const id = await flow(request, {});
    const result = await launch(request, asMember, id, {});
    expect([403, 404], show(result)).toContain(result.status);
  });

  test('a fail state fails the run with its error name and cause', async ({ request }) => {
    const id = await flow(request, { definition: BOOM });
    const run = await finishedRun(request, admin, await launched(request, admin, id, {}));
    expect(run.attributes.status).toBe('FAILED');
    expect(run.attributes.error).toEqual({ name: 'Acc.Boom', cause: 'it failed on purpose' });
  });

  test("catch takes a failed subflow's error to its next state", async ({ request }) => {
    const child = await createFlow(request, admin, { definition: BOOM });
    flows.push(child.id);
    const childName = String(child.attributes.name);
    const id = await flow(request, {
      definition: {
        startAt: 'Call',
        states: {
          Call: {
            type: 'task',
            tool: 'flow.invoke',
            parameters: { flow: childName, input: {} },
            catch: [{ errorEquals: ['Flow.Failed'], next: 'Recovered' }],
            end: true,
          },
          Recovered: { type: 'pass', result: { recovered: true }, resultPath: '$.recovery', end: true },
        },
      },
    });
    const run = await finishedRun(request, admin, await launched(request, admin, id, {}));
    expect(run.attributes.status).toBe('SUCCEEDED');
    expect(outputOf(run).recovery).toEqual({ recovered: true });
    const error = outputOf(run).error;
    expect(isRecord(error) && error.name).toBe('Flow.Failed');
    expect(JSON.stringify(error)).toContain('Acc.Boom');
  });

  test('retry re-runs a failed subflow before catch', async ({ request }) => {
    const child = await createFlow(request, admin, { definition: BOOM });
    flows.push(child.id);
    const id = await flow(request, {
      definition: {
        startAt: 'Call',
        states: {
          Call: {
            type: 'task',
            tool: 'flow.invoke',
            parameters: { flow: child.attributes.name, input: {} },
            retry: [{ errorEquals: ['Flow.Failed'], maxRetries: 2, intervalSeconds: 1, backoffRate: 1 }],
            catch: [{ errorEquals: ['States.ALL'], next: 'Done' }],
            end: true,
          },
          Done: { type: 'succeed' },
        },
      },
    });
    const runId = await launched(request, admin, id, {});
    await finishedRun(request, admin, runId);
    const calls = (await runSteps(request, admin, runId)).filter((s) => s.attributes.stateName === 'Call');
    expect(calls.map((s) => s.attributes.attempt)).toEqual([1, 2, 3]);
    expect(calls.at(-1)?.attributes.caught).toBe(true);
  });

  test('a missing path fails the step with States.PathNotFound', async ({ request }) => {
    const id = await flow(request, {
      definition: { startAt: 'Read', states: { Read: { type: 'pass', parameters: { 'v.$': '$.input.absent' }, end: true } } },
    });
    const run = await finishedRun(request, admin, await launched(request, admin, id, {}));
    expect(run.attributes.status).toBe('FAILED');
    expect(errorNameOf(run)).toBe('States.PathNotFound');
  });

  test('resultPath null discards and a bracket path writes', async ({ request }) => {
    const id = await flow(request, {
      definition: {
        startAt: 'Drop',
        states: {
          Drop: { type: 'pass', result: { lost: true }, resultPath: null, next: 'Keep' },
          Keep: { type: 'pass', result: 7, resultPath: "$['out']['the value']", end: true },
        },
      },
    });
    const run = await finishedRun(request, admin, await launched(request, admin, id, { a: 1 }));
    expect(outputOf(run).lost).toBeUndefined();
    expect(outputOf(run).out).toEqual({ 'the value': 7 });
  });

  test('parallel returns branch outputs in order', async ({ request }) => {
    const id = await flow(request, {
      definition: {
        startAt: 'Both',
        states: {
          Both: {
            type: 'parallel',
            branches: [
              { startAt: 'A', states: { A: { type: 'pass', result: 'first', end: true } } },
              { startAt: 'B', states: { B: { type: 'pass', result: 'second', end: true } } },
            ],
            resultPath: '$.both',
            end: true,
          },
        },
      },
    });
    const run = await finishedRun(request, admin, await launched(request, admin, id, {}));
    expect(outputOf(run).both).toEqual(['first', 'second']);
  });

  test('map runs each item with its context and keeps order', async ({ request }) => {
    const id = await flow(request, {
      definition: {
        startAt: 'Each',
        states: {
          Each: {
            type: 'map',
            itemsPath: '$.input.items',
            itemContext: { 'tag.$': '$.input.tag' },
            maxConcurrency: 3,
            iterator: {
              startAt: 'Shape',
              states: { Shape: { type: 'pass', parameters: { 'value.$': '$.item', 'index.$': '$.index', 'tag.$': '$.context.tag' }, end: true } },
            },
            resultPath: '$.shaped',
            end: true,
          },
        },
      },
    });
    const run = await finishedRun(request, admin, await launched(request, admin, id, { items: ['x', 'y', 'z'], tag: 't' }));
    expect(outputOf(run).shaped).toEqual([
      { value: 'x', index: 0, tag: 't' },
      { value: 'y', index: 1, tag: 't' },
      { value: 'z', index: 2, tag: 't' },
    ]);
  });

  test('a failing map item fails the map unless tolerated', async ({ request }) => {
    const iterator = {
      startAt: 'Check',
      states: {
        Check: { type: 'choice', choices: [{ variable: '$.item', operator: 'eq', value: 'bad', next: 'Boom' }], default: 'Ok' },
        Boom: { type: 'fail', error: 'Acc.Bad' },
        Ok: { type: 'pass', end: true },
      },
    };
    const strict = await flow(request, {
      definition: { startAt: 'Each', states: { Each: { type: 'map', itemsPath: '$.input.items', iterator, end: true } } },
    });
    const failed = await finishedRun(request, admin, await launched(request, admin, strict, { items: ['a', 'bad'] }));
    expect(failed.attributes.status).toBe('FAILED');
    expect(errorNameOf(failed)).toBe('States.ItemFailed');
    const lenient = await flow(request, {
      definition: {
        startAt: 'Each',
        states: { Each: { type: 'map', itemsPath: '$.input.items', iterator, toleratedFailures: 1, resultPath: '$.r', end: true } },
      },
    });
    const ok = await finishedRun(request, admin, await launched(request, admin, lenient, { items: ['a', 'bad'] }));
    expect(ok.attributes.status).toBe('SUCCEEDED');
    expect((outputOf(ok).r as unknown[])[1]).toBeNull();
  });

  test('a subflow runs as a child run of the same actor', async ({ request }) => {
    const child = await createFlow(request, admin, { definition: passThrough({ from: 'child' }) });
    flows.push(child.id);
    const id = await flow(request, {
      definition: {
        startAt: 'Call',
        states: { Call: { type: 'task', tool: 'flow.invoke', parameters: { flow: child.attributes.name, input: {} }, resultPath: '$.child', end: true } },
      },
    });
    const parentId = await launched(request, admin, id, {});
    const parent = await finishedRun(request, admin, parentId);
    expect(outputOf(parent).child).toMatchObject({ result: { from: 'child' } });
    const children = await call(request, admin, 'GET', `/api/flow-runs?filter[parentRun]=${parentId}`);
    const [childRun] = resourcesOf(children);
    expect(childRun, show(children)).toBeDefined();
    expect(childRun.attributes.actorSource).toBe('PARENT');
    expect(relatedId(childRun, 'actor')).toBe(relatedId(parent, 'actor'));
  });

  test('a self-calling subflow stops at max depth', async ({ request }) => {
    const created = await createFlow(request, admin, {});
    flows.push(created.id);
    const name = String(created.attributes.name);
    const saved = await update(request, admin, `/api/flows/${created.id}`, 'flows', created.id, {
      definition: { startAt: 'Again', states: { Again: { type: 'task', tool: 'flow.invoke', parameters: { flow: name, input: {} }, end: true } } },
    });
    expect(saved.status, show(saved)).toBe(200);
    const run = await finishedRun(request, admin, await launched(request, admin, created.id, {}));
    expect(run.attributes.status).toBe('FAILED');
    expect(JSON.stringify(run.attributes.error)).toContain('Flow.DepthExceeded');
  });

  test('cancelling a final run is 409 FLOW_RUN_FINAL', async ({ request }) => {
    const id = await flow(request, {});
    const runId = await launched(request, admin, id, {});
    await finishedRun(request, admin, runId);
    const result = await update(request, admin, `/api/flow-runs/${runId}`, 'flow-runs', runId, { status: 'CANCELLED' });
    expectError(result, 409, 'FLOW_RUN_FINAL');
  });

  test('retry full runs the same version with the same input', async ({ request }) => {
    const id = await flow(request, { definition: BOOM });
    const failed = await finishedRun(request, admin, await launched(request, admin, id, { n: 1 }));
    const retried = await create(request, admin, '/api/flow-runs', 'flow-runs', { mode: 'full' }, {
      retryOf: { data: { type: 'flow-runs', id: failed.id } },
    });
    expect(retried.status, show(retried)).toBe(201);
    const run = await finishedRun(request, admin, resourceOf(retried).id);
    expect(run.attributes.flowVersion).toBe(failed.attributes.flowVersion);
    expect(run.attributes.input).toEqual({ n: 1 });
    expect(relatedId(run, 'retryOf')).toBe(failed.id);
    const again = await create(request, admin, '/api/flow-runs', 'flow-runs', { mode: 'full' }, {
      retryOf: { data: { type: 'flow-runs', id: (await finishedRun(request, admin, await launched(request, admin, await flow(request, {}), {}))).id } },
    });
    expectError(again, 409, 'FLOW_RUN_NOT_RETRYABLE');
  });

  test('retry from failure resumes at the failed state', async ({ request }) => {
    // First run fails at Gate because $.input.go is false; the retry from failure starts at Gate
    // with the state before it, so First does not run again.
    const id = await flow(request, {
      stepLogging: 'full',
      definition: {
        startAt: 'First',
        states: {
          First: { type: 'pass', result: 1, resultPath: '$.first', next: 'Gate' },
          Gate: { type: 'choice', choices: [{ variable: '$.input.go', operator: 'eq', value: true, next: 'Done' }] },
          Done: { type: 'succeed' },
        },
      },
    });
    const failed = await finishedRun(request, admin, await launched(request, admin, id, { go: false }));
    expect(errorNameOf(failed)).toBe('States.NoChoiceMatched');
    const retried = await create(request, admin, '/api/flow-runs', 'flow-runs', { mode: 'from-failure' }, {
      retryOf: { data: { type: 'flow-runs', id: failed.id } },
    });
    expect(retried.status, show(retried)).toBe(201);
    const runId = resourceOf(retried).id;
    await finishedRun(request, admin, runId);
    const names = (await runSteps(request, admin, runId)).map((s) => s.attributes.stateName);
    expect(names[0]).toBe('Gate');
    expect(names).not.toContain('First');
  });

  test('a run keeps the version it started with', async ({ request }) => {
    const created = await createFlow(request, admin, { definition: passThrough({ v: 1 }) });
    flows.push(created.id);
    const first = await finishedRun(request, admin, await launched(request, admin, created.id, {}));
    await update(request, admin, `/api/flows/${created.id}`, 'flows', created.id, { definition: passThrough({ v: 2 }) });
    const second = await finishedRun(request, admin, await launched(request, admin, created.id, {}));
    expect(outputOf(first).result).toEqual({ v: 1 });
    expect(outputOf(second).result).toEqual({ v: 2 });
    expect(Number(second.attributes.flowVersion)).toBeGreaterThan(Number(first.attributes.flowVersion));
  });

  test('a launched run acts as its caller', async ({ request }) => {
    const id = await flow(request, {});
    const run = await finishedRun(request, admin, await launched(request, admin, id, {}));
    expect(run.attributes.actorSource).toBe('CALLER');
    expect(relatedId(run, 'actor')).toBe(await ownId(request, admin));
  });

  test('a member cannot read runs or steps', async ({ request }) => {
    const asMember = need(member, 'MEMBER_TOKEN is not set');
    const id = await flow(request, {});
    const runId = await launched(request, admin, id, {});
    expect([403, 404]).toContain((await call(request, asMember, 'GET', `/api/flow-runs/${runId}`)).status);
    expect([403, 404]).toContain((await call(request, asMember, 'GET', `/api/flow-runs/${runId}/steps`)).status);
  });

  test("another tenant's runs are invisible", async ({ request }) => {
    const other = need(tenantB, 'TENANT_B_BASE_URL and TENANT_B_TOKEN are not set');
    const id = await flow(request, {});
    const runId = await launched(request, admin, id, {});
    expect((await call(request, other, 'GET', `/api/flow-runs/${runId}`)).status).toBe(404);
  });

  test("a scheduled flow runs as the job's runAs and the job run follows it", async ({ request }) => {
    test.setTimeout(RUN_WAIT_MS * 4);
    const id = await flow(request, { definition: SIZER });
    const name = String(resourceOf(await call(request, admin, 'GET', `/api/flows/${id}`)).attributes.name);
    const job = await createScheduledJob(request, admin, {
      jobType: 'flow.run',
      parameters: { flow: name, input: { amount: 1000 } },
      cron: '* * * * *',
      runAs: await ownEmail(request, admin),
    });
    jobs.push(job.id);
    const runs = await until(
      () => jobRuns(request, admin, job.id),
      (rows) => rows.some((row) => row.attributes.trigger === 'SCHEDULE' && row.attributes.status === 'SUCCEEDED'),
      3 * 60_000,
    );
    const jobRun = runs.find((row) => row.attributes.trigger === 'SCHEDULE');
    expect(jobRun, JSON.stringify(runs.map((r) => r.attributes))).toBeDefined();
    const done = await finishedJobRun(request, admin, String(jobRun?.id));
    const flowRuns = await call(request, admin, 'GET', `/api/flow-runs?filter[jobRun]=${done.id}`);
    const [flowRun] = resourcesOf(flowRuns);
    expect(flowRun, show(flowRuns)).toBeDefined();
    expect(flowRun.attributes).toMatchObject({ status: 'SUCCEEDED', actorSource: 'RUN_AS', trigger: { type: 'schedule' } });
    expect(outputOf(flowRun).verdict).toEqual({ size: 'big' });
    expect(done.attributes.status).toBe(flowRun.attributes.status);
  });
});
