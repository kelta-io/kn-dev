/**
 * P3.08 — wait and resume: time waits, signals, waits in parallel and map, cancel and the run
 * timeout while waiting (spec: kn-dev/specs/p3/08-wait-resume.md, §6).
 *
 * Kelta Next only. Black-box through `/api/flows`, `/api/flow-runs` and `/api/flow-signals`.
 * Status (2026-11-09): written with the spec, not yet run; every case skips until slice p3/08 is
 * built. Environment: support/api.ts.
 *
 * Time waits here last a few seconds; a wait meant to outlast its case is an hour, and the case
 * ends it by cancel. Each case cancels the runs it left waiting and deletes the flows it created;
 * runs and signals stay until retention.
 */
import { expect, test, type APIRequestContext } from '@playwright/test';

import {
  RUN_WAIT_MS,
  admin,
  call,
  expectError,
  isRecord,
  member,
  need,
  resourceOf,
  resourcesOf,
  show,
  tenantB,
  until,
} from '../support/api';
import { createFlow, deleteFlow, errorNameOf, finishedRun, launched, outputOf, postFlow, relatedId, runSteps } from '../support/flows';
import { forSlice } from '../support/slices';
import {
  HOUR,
  cancel,
  postSignal,
  runIn,
  signal,
  signalFlow,
  signalsOf,
  stepOf,
  timeWait,
  waitingChildren,
} from '../support/waits';

const POINTER = '/data/attributes/definition';

/** The `waiting` attribute of a run, as an object (empty when it is null). */
function waitingOf(attributes: Record<string, unknown>): Record<string, unknown> {
  return isRecord(attributes.waiting) ? attributes.waiting : {};
}

/** A wait for `go` in each map item, keyed by the item; the items' outputs land at `$.results`. */
const KEYED_MAP = {
  signals: { go: {} },
  definition: {
    startAt: 'Each',
    states: {
      Each: {
        type: 'map',
        itemsPath: '$.input.items',
        iterator: {
          startAt: 'Wait',
          states: {
            Wait: { type: 'wait', signal: { name: 'go', keyPath: '$.item' }, resultPath: '$.answer', next: 'Done' },
            Done: { type: 'succeed' },
          },
        },
        resultPath: '$.results',
        end: true,
      },
    },
  },
};

/** A parallel whose first branch waits for `go` and whose second passes at once. */
const WAITING_BRANCH = {
  signals: { go: {} },
  definition: {
    startAt: 'Both',
    states: {
      Both: {
        type: 'parallel',
        branches: [
          {
            startAt: 'Wait',
            states: {
              Wait: { type: 'wait', signal: { name: 'go' }, resultPath: '$.answer', next: 'Done' },
              Done: { type: 'succeed' },
            },
          },
          { startAt: 'Quick', states: { Quick: { type: 'pass', result: { quick: true }, resultPath: '$.quick', end: true } } },
        ],
        resultPath: '$.branches',
        end: true,
      },
    },
  },
};

async function ownId(request: APIRequestContext): Promise<string> {
  const me = await call(request, admin, 'GET', '/api/me');
  expect(me.status, show(me)).toBe(200);
  return resourceOf(me).id;
}

test.describe('P3.08 wait and resume', forSlice('p3/08'), () => {
  const flows: string[] = [];
  const runs: string[] = [];
  test.afterEach(async ({ request }) => {
    for (const id of runs.splice(0)) await cancel(request, admin, id);
    for (const id of flows.splice(0).reverse()) await deleteFlow(request, admin, id);
  });

  async function flow(request: APIRequestContext, attributes: Record<string, unknown>): Promise<string> {
    const created = await createFlow(request, admin, attributes);
    flows.push(created.id);
    return created.id;
  }

  /** Launches as the admin and remembers the run, so cleanup cancels it if it still waits. */
  async function start(request: APIRequestContext, flowId: string, input: unknown): Promise<string> {
    const runId = await launched(request, admin, flowId, input);
    runs.push(runId);
    return runId;
  }

  test('a seconds wait parks the run and resumes it', async ({ request }) => {
    const id = await flow(request, { definition: timeWait({ seconds: 5 }) });
    const runId = await start(request, id, { keep: 'me' });
    const waiting = await runIn(request, admin, runId, 'WAITING');
    expect(waitingOf(waiting.attributes).state).toBe('Wait');
    expect(typeof waitingOf(waiting.attributes).until, 'a time wait shows its due time').toBe('string');
    const listed = await call(request, admin, 'GET', `/api/flow-runs?filter[flow]=${id}&filter[status]=WAITING`);
    expect(resourcesOf(listed).map((run) => run.id), show(listed)).toContain(runId);
    expect(stepOf(await runSteps(request, admin, runId), 'Wait').attributes.status).toBe('WAITING');

    const run = await finishedRun(request, admin, runId);
    expect(run.attributes.status).toBe('SUCCEEDED');
    expect(run.attributes.waiting ?? null).toBeNull();
    expect(outputOf(run).input, 'a wait passes its input through').toEqual({ keep: 'me' });
    const step = stepOf(await runSteps(request, admin, runId), 'Wait');
    expect(step.attributes.status).toBe('SUCCEEDED');
    expect(Number(step.attributes.durationMs), 'never before the due time').toBeGreaterThanOrEqual(5000);
  });

  test('a timestamp read from the input is waited for', async ({ request }) => {
    const id = await flow(request, { definition: timeWait({ timestampPath: '$.input.at' }) });
    const at = new Date(Date.now() + 8000).toISOString();
    const runId = await start(request, id, { at });
    const waiting = await runIn(request, admin, runId, 'WAITING');
    expect(Date.parse(String(waitingOf(waiting.attributes).until))).toBe(Date.parse(at));
    const run = await finishedRun(request, admin, runId);
    expect(run.attributes.status).toBe('SUCCEEDED');
    expect(Date.parse(String(run.attributes.finishedAt))).toBeGreaterThanOrEqual(Date.parse(at));
  });

  test('a past timestamp continues without waiting', async ({ request }) => {
    const id = await flow(request, { definition: timeWait({ timestamp: '2020-01-01T00:00:00Z' }) });
    const runId = await start(request, id, {});
    const run = await finishedRun(request, admin, runId);
    expect(run.attributes.status).toBe('SUCCEEDED');
    const step = stepOf(await runSteps(request, admin, runId), 'Wait');
    expect(step.attributes.status).toBe('SUCCEEDED');
    expect(Number(step.attributes.durationMs)).toBeLessThan(2000);
  });

  test('a wait value that is not an integer raises States.WaitInvalid for catch', async ({ request }) => {
    const id = await flow(request, {
      definition: {
        startAt: 'Wait',
        states: {
          Wait: {
            type: 'wait',
            secondsPath: '$.input.seconds',
            catch: [{ errorEquals: ['States.WaitInvalid'], next: 'Caught' }],
            next: 'Done',
          },
          Caught: { type: 'succeed' },
          Done: { type: 'succeed' },
        },
      },
    });
    for (const seconds of ['eleven', 1.5, -1]) {
      const run = await finishedRun(request, admin, await start(request, id, { seconds }));
      expect(run.attributes.status, JSON.stringify(seconds)).toBe('SUCCEEDED');
      const error = outputOf(run).error;
      expect(isRecord(error) ? error.name : undefined, JSON.stringify(seconds)).toBe('States.WaitInvalid');
      expect(JSON.stringify(error), 'the cause never holds the value').not.toContain('eleven');
    }
  });

  test('a wait over max-seconds is refused on save', async ({ request }) => {
    const result = await postFlow(request, admin, { definition: timeWait({ seconds: 10_000_000_000 }) });
    const error = expectError(result, 422, 'FLOW_LIMIT_EXCEEDED', `${POINTER}/states/Wait/seconds`);
    expect(error.meta?.setting).toBe('flows.wait.max-seconds');
  });

  test('timeoutSeconds on a time wait is refused on save', async ({ request }) => {
    const result = await postFlow(request, admin, { definition: timeWait({ seconds: 5, timeoutSeconds: 10 }) });
    expectError(result, 422, 'FLOW_DEFINITION_INVALID', `${POINTER}/states/Wait/timeoutSeconds`);
  });

  test('a wait naming an undeclared signal is refused on save', async ({ request }) => {
    const top = await postFlow(request, admin, { ...signalFlow('go'), signals: {} });
    expectError(top, 422, 'FLOW_SIGNAL_UNDECLARED', `${POINTER}/states/Wait/signal/name`);
    const inBranch = await postFlow(request, admin, { ...WAITING_BRANCH, signals: { other: {} } });
    expectError(inBranch, 422, 'FLOW_SIGNAL_UNDECLARED', `${POINTER}/states/Both/branches/0/states/Wait/signal/name`);
  });

  test('a signal resumes a waiting run with its payload', async ({ request }) => {
    const id = await flow(request, signalFlow('approved'));
    const runId = await start(request, id, {});
    const waiting = await runIn(request, admin, runId, 'WAITING');
    const waitingFor = waitingOf(waiting.attributes).signal;
    expect(waitingFor).toEqual({ name: 'approved', key: null });

    const sent = await signal(request, admin, runId, 'approved', { payload: { by: 'acceptance', ok: true } });
    expect(sent.attributes).toMatchObject({ name: 'approved', status: 'DELIVERED' });
    const run = await finishedRun(request, admin, runId);
    expect(run.attributes.status).toBe('SUCCEEDED');
    expect(outputOf(run).answer).toEqual({ by: 'acceptance', ok: true });

    const [row] = await signalsOf(request, admin, runId);
    expect(row.attributes.status).toBe('DELIVERED');
    expect(typeof row.attributes.deliveredAt).toBe('string');
    expect(relatedId(row, 'deliveredTo')).toBe(stepOf(await runSteps(request, admin, runId), 'Wait').id);
    expect(relatedId(row, 'sentBy')).toBe(await ownId(request));
  });

  test('a signal sent before the wait is buffered and taken', async ({ request }) => {
    const id = await flow(request, {
      signals: { go: {} },
      definition: {
        startAt: 'First',
        states: {
          First: { type: 'wait', seconds: 5, next: 'Wait' },
          Wait: { type: 'wait', signal: { name: 'go' }, resultPath: '$.answer', next: 'Done' },
          Done: { type: 'succeed' },
        },
      },
    });
    const runId = await start(request, id, {});
    expect(waitingOf((await runIn(request, admin, runId, 'WAITING')).attributes).state).toBe('First');
    const early = await signal(request, admin, runId, 'go', { payload: { early: true } });
    expect(early.attributes.status, 'no wait is waiting for it yet').toBe('PENDING');

    const run = await finishedRun(request, admin, runId);
    expect(run.attributes.status).toBe('SUCCEEDED');
    expect(outputOf(run).answer).toEqual({ early: true });
    const [row] = await signalsOf(request, admin, runId);
    expect(row.attributes.status).toBe('DELIVERED');
  });

  test('a keyed signal ends only the wait with its key', async ({ request }) => {
    const id = await flow(request, signalFlow('go', { signal: { name: 'go', key: 'order-1' } }));
    const runId = await start(request, id, {});
    await runIn(request, admin, runId, 'WAITING');
    const otherKey = await signal(request, admin, runId, 'go', { key: 'order-2', payload: { n: 2 } });
    expect(otherKey.attributes.status).toBe('PENDING');
    const noKey = await signal(request, admin, runId, 'go', { payload: { n: 0 } });
    expect(noKey.attributes.status, 'no key matches only a wait without one').toBe('PENDING');
    const match = await signal(request, admin, runId, 'go', { key: 'order-1', payload: { n: 1 } });
    expect(match.attributes.status).toBe('DELIVERED');

    const run = await finishedRun(request, admin, runId);
    expect(outputOf(run).answer).toEqual({ n: 1 });
    const statuses = Object.fromEntries((await signalsOf(request, admin, runId)).map((row) => [row.id, row.attributes.status]));
    expect(statuses).toEqual({ [otherKey.id]: 'DISCARDED', [noKey.id]: 'DISCARDED', [match.id]: 'DELIVERED' });
  });

  test('waits in map items are resumed by key in any order', async ({ request }) => {
    const id = await flow(request, KEYED_MAP);
    const runId = await start(request, id, { items: ['a', 'b'] });
    const children = await waitingChildren(request, admin, runId, 2);
    expect((await runIn(request, admin, runId, 'RUNNING')).attributes.status, 'the parent runs while items wait').toBe('RUNNING');
    expectError(await postSignal(request, admin, children[0].id, 'go', { key: 'a' }), 422, 'FLOW_RUN_NOT_ROOT');

    expect((await signal(request, admin, runId, 'go', { key: 'b', payload: { n: 'b' } })).attributes.status).toBe('DELIVERED');
    expect((await signal(request, admin, runId, 'go', { key: 'a', payload: { n: 'a' } })).attributes.status).toBe('DELIVERED');
    const run = await finishedRun(request, admin, runId);
    expect(run.attributes.status).toBe('SUCCEEDED');
    const results = outputOf(run).results;
    expect(Array.isArray(results), JSON.stringify(results)).toBe(true);
    expect((results as unknown[]).map((item) => (isRecord(item) ? item.answer : undefined))).toEqual([{ n: 'a' }, { n: 'b' }]);
  });

  test('a waiting parallel branch holds the parallel until its signal', async ({ request }) => {
    const id = await flow(request, WAITING_BRANCH);
    const runId = await start(request, id, {});
    await waitingChildren(request, admin, runId, 1);
    const quick = await until(
      () => call(request, admin, 'GET', `/api/flow-runs?filter[parentRun]=${runId}&filter[status]=SUCCEEDED`),
      (result) => result.status === 200 && resourcesOf(result).length === 1,
      RUN_WAIT_MS,
    );
    expect(resourcesOf(quick).length, 'the other branch finishes while one waits').toBe(1);
    expect((await runIn(request, admin, runId, 'RUNNING')).attributes.status).toBe('RUNNING');

    await signal(request, admin, runId, 'go', { payload: { late: true } });
    const run = await finishedRun(request, admin, runId);
    expect(run.attributes.status).toBe('SUCCEEDED');
    const branches = outputOf(run).branches;
    expect(Array.isArray(branches), JSON.stringify(branches)).toBe(true);
    const [waited, passed] = branches as unknown[];
    expect(isRecord(waited) ? waited.answer : undefined).toEqual({ late: true });
    expect(isRecord(passed) ? passed.quick : undefined).toEqual({ quick: true });
  });

  test('a signal wait times out into its catch', async ({ request }) => {
    const id = await flow(request, signalFlow('go', { timeoutSeconds: 3, catch: [{ errorEquals: ['States.Timeout'], next: 'Done' }] }));
    const runId = await start(request, id, {});
    const waiting = await runIn(request, admin, runId, 'WAITING');
    expect(typeof waitingOf(waiting.attributes).until, 'a signal wait with a timeout shows it').toBe('string');
    const run = await finishedRun(request, admin, runId);
    expect(run.attributes.status).toBe('SUCCEEDED');
    const error = outputOf(run).error;
    expect(isRecord(error) ? error.name : undefined).toBe('States.Timeout');
    expect(outputOf(run).answer).toBeUndefined();
    const step = stepOf(await runSteps(request, admin, runId), 'Wait');
    expect(step.attributes).toMatchObject({ status: 'FAILED', caught: true });
  });

  test('a payload outside the declared schema is refused at its pointer', async ({ request }) => {
    const payloadSchema = { type: 'object', required: ['approved'], properties: { approved: { type: 'boolean' } } };
    const id = await flow(request, signalFlow('decided', {}, { payloadSchema }));
    const runId = await start(request, id, {});
    await runIn(request, admin, runId, 'WAITING');
    const refused = await postSignal(request, admin, runId, 'decided', { payload: { approved: 'yes' } });
    expectError(refused, 400, 'type', '/data/attributes/payload/approved');
    expect(await signalsOf(request, admin, runId), 'a refused signal writes nothing').toHaveLength(0);
    await signal(request, admin, runId, 'decided', { payload: { approved: true } });
    expect(outputOf(await finishedRun(request, admin, runId)).answer).toEqual({ approved: true });
  });

  test('an undeclared signal name is 422 FLOW_SIGNAL_UNDECLARED', async ({ request }) => {
    const id = await flow(request, signalFlow('go'));
    const runId = await start(request, id, {});
    await runIn(request, admin, runId, 'WAITING');
    expectError(await postSignal(request, admin, runId, 'stop'), 422, 'FLOW_SIGNAL_UNDECLARED', '/data/attributes/name');
    expect(await signalsOf(request, admin, runId)).toHaveLength(0);
  });

  test('a signal to a final run is 409 FLOW_RUN_FINAL', async ({ request }) => {
    const id = await flow(request, signalFlow('go'));
    const runId = await start(request, id, {});
    await runIn(request, admin, runId, 'WAITING');
    await signal(request, admin, runId, 'go');
    await finishedRun(request, admin, runId);
    expectError(await postSignal(request, admin, runId, 'go'), 409, 'FLOW_RUN_FINAL');
  });

  test('cancelling a waiting run stops it at once', async ({ request }) => {
    const id = await flow(request, signalFlow('go', { signal: { name: 'go', key: 'x' } }));
    const runId = await start(request, id, {});
    await runIn(request, admin, runId, 'WAITING');
    const unmatched = await signal(request, admin, runId, 'go', { key: 'y' });
    expect(unmatched.attributes.status).toBe('PENDING');

    const cancelled = await cancel(request, admin, runId);
    expect(cancelled.status, show(cancelled)).toBe(200);
    expect(resourceOf(cancelled).attributes.status, 'in the request, not later').toBe('CANCELLED');
    const run = resourceOf(await call(request, admin, 'GET', `/api/flow-runs/${runId}`));
    expect(run.attributes.status).toBe('CANCELLED');
    expect(typeof run.attributes.finishedAt).toBe('string');
    expect(run.attributes.waiting ?? null).toBeNull();
    expect(stepOf(await runSteps(request, admin, runId), 'Wait').attributes.status).toBe('CANCELLED');
    const [row] = await signalsOf(request, admin, runId);
    expect(row.attributes.status).toBe('DISCARDED');
  });

  test('the run timeout ends a waiting run', async ({ request }) => {
    const id = await flow(request, { timeoutSeconds: 3, definition: timeWait({ seconds: HOUR }) });
    const runId = await start(request, id, {});
    await runIn(request, admin, runId, 'WAITING');
    const run = await finishedRun(request, admin, runId);
    expect(run.attributes.status).toBe('FAILED');
    expect(errorNameOf(run)).toBe('States.RunTimeout');
    expect(stepOf(await runSteps(request, admin, runId), 'Wait').attributes.status).toBe('FAILED');
  });

  test('a flow with a waiting run cannot be deleted', async ({ request }) => {
    const id = await flow(request, { definition: timeWait({ seconds: HOUR }) });
    const runId = await start(request, id, {});
    await runIn(request, admin, runId, 'WAITING');
    const refused = await call(request, admin, 'DELETE', `/api/flows/${id}`);
    const error = expectError(refused, 409, 'FLOW_HAS_ACTIVE_RUNS');
    expect(error.meta?.activeRuns).toContain(runId);
    expect((await cancel(request, admin, runId)).status).toBe(200);
    expect((await call(request, admin, 'DELETE', `/api/flows/${id}`)).status, 'deletable once the run is final').toBe(204);
  });

  test('a member cannot send a signal', async ({ request }) => {
    const asMember = need(member, 'MEMBER_TOKEN is not set');
    const id = await flow(request, signalFlow('go'));
    const runId = await start(request, id, {});
    await runIn(request, admin, runId, 'WAITING');
    expectError(await postSignal(request, asMember, runId, 'go'), 403, 'FORBIDDEN');
    expect(await signalsOf(request, admin, runId)).toHaveLength(0);
  });

  test("another tenant's run cannot be signalled", async ({ request }) => {
    const other = need(tenantB, 'TENANT_B_BASE_URL and TENANT_B_TOKEN are not set');
    const id = await flow(request, signalFlow('go'));
    const runId = await start(request, id, {});
    await runIn(request, admin, runId, 'WAITING');
    expectError(await postSignal(request, other, runId, 'go'), 400, 'reference', '/data/relationships/run');
    expect(await signalsOf(request, admin, runId)).toHaveLength(0);
  });
});
