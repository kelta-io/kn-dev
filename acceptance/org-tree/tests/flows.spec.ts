/**
 * Flow runs and schedules at a node (kn-dev/specs/p9/06-async-and-module-surfaces.md R3, R4, R9–R25).
 *
 * The world is slice 03's (support/reach.ts): root → A → {A1, A2}, root → B, a person holding System
 * Administrator at A and A1 and signed in at each. Records named `at-<node>` sit at each node of
 * `nodeCol` (treeReads down) and `up-at-<node>` of `upCol` (treeReads down-and-up). Flows and
 * schedules are written by tenant A's admin at the root (R35).
 */
import { expect, test } from '@playwright/test';

import {
  createFlow,
  deleteFlow,
  deleteSchedule,
  errorOf,
  launched,
  namesRead,
  ORG_CONTEXT_ENDED,
  postFlow,
  postSchedule,
  postSignal,
  queryDefinition,
  relatedId,
  runIn,
  runScheduleNow,
  runsOf,
  runsStarted,
  show,
  updateDefinition,
  waitThenQuery,
} from '../support/async';
import {
  admin,
  call,
  checkHeadroom,
  createNode,
  deleteNode,
  expectError,
  expectStatus,
  isRecord,
  moveNode,
  patchNode,
  resourceOf,
  ROOT_TYPE,
  RUN,
  type Resource,
} from '../support/org-tree';
import { buildWorld, postRecord, recordAt, tearDown, toNode, type World } from '../support/reach';
import { claimId, claimsOf, issuer, oidcClient, SIGN_IN_WAIT } from '../support/sign-in';
import { forSlice } from '../support/slices';

test.describe('P9.06 flows and schedules at a node', forSlice('p9/06'), () => {
  test.describe.configure({ mode: 'serial' });
  test.skip(issuer === null || oidcClient === null, SIGN_IN_WAIT);

  let world: World | undefined;
  const ids: Record<string, string> = {};
  const flows: string[] = [];
  const schedules: string[] = [];
  const w = (): World => world as World;

  test.beforeAll(async ({ playwright, request }) => {
    test.setTimeout(240_000);
    await checkHeadroom(request);
    world = await buildWorld(playwright, request, 'fl');
    const { tree, nodeCol, upCol } = w();
    for (const [name, node] of [['at-root', tree.root], ['at-a', tree.a], ['at-a1', tree.a1], ['at-a2', tree.a2], ['at-b', tree.b]] as const) {
      ids[name] = await recordAt(request, nodeCol, name, node);
    }
    for (const [name, node] of [['up-at-root', tree.root], ['up-at-a', tree.a], ['up-at-a1', tree.a1], ['up-at-b', tree.b]] as const) {
      ids[name] = await recordAt(request, upCol, name, node);
    }
  });

  test.afterAll(async ({ request }) => {
    for (const id of schedules) await deleteSchedule(request, id);
    for (const id of flows) await deleteFlow(request, id);
    await tearDown(request, world);
  });

  async function flow(request: Parameters<typeof createFlow>[0], attributes: Record<string, unknown>): Promise<Resource> {
    const made = await createFlow(request, attributes);
    flows.push(made.id);
    return made;
  }

  async function deactivate(request: Parameters<typeof createFlow>[0], id: string): Promise<void> {
    const result = await call(request, admin, 'PATCH', `/api/flows/${id}`, { data: { type: 'flows', id, attributes: { active: false } } });
    expectStatus(result, 200);
  }

  test('a launch at a node runs there and reads its subtree', async ({ request }) => {
    // R10, R18: the run binds the caller's node and assignment; record.query sees A's subtree only
    const query = await flow(request, { definition: queryDefinition(w().nodeCol) });
    ids.queryFlow = query.id;
    const runId = await launched(request, w().atA, query.id);
    ids.runAtA = runId;
    const run = await runIn(request, w().atA, runId);
    expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
    expect(namesRead(run)).toEqual(['at-a', 'at-a1', 'at-a2']);
    expect(relatedId(run, 'orgNode')).toBe(w().tree.a);
    expect(claimId(relatedId(run, 'orgAssignment') ?? '')).toBe(claimsOf(w().atA.token).org_assignment);
  });

  test("a launched run does not reach a sibling's or an ancestor's record", async ({ request }) => {
    // R18: the negative cases. A1 reads only A1; an update of A2's (sibling) or A's (ancestor)
    // record is not found, exactly as a missing record
    const atA1 = await runIn(request, w().atA1, await launched(request, w().atA1, ids.queryFlow));
    ids.runAtA1 = atA1.id;
    expect(namesRead(atA1)).toEqual(['at-a1']);
    const touch = await flow(request, { definition: updateDefinition(w().nodeCol) });
    for (const target of ['at-a2', 'at-a', 'at-b']) {
      const run = await runIn(request, w().atA1, await launched(request, w().atA1, touch.id, { id: ids[target] }));
      expect(run.attributes.status, `${target}: ${JSON.stringify(run.attributes)}`).toBe('FAILED');
      expect(errorOf(run).name, target).toBe('Record.NotFound');
      const kept = resourceOf(await call(request, admin, 'GET', `/api/${w().nodeCol.name}/${ids[target]}`));
      expect(kept.attributes.name, `${target} is unchanged`).toBe(target);
    }
  });

  test('down-and-up holds inside a run', async ({ request }) => {
    // R18 with 03 R9: a run at A1 reads the ancestors' rows of a down-and-up collection, not B's
    const query = await flow(request, { definition: queryDefinition(w().upCol) });
    const run = await runIn(request, w().atA1, await launched(request, w().atA1, query.id));
    expect(namesRead(run)).toEqual(['up-at-a', 'up-at-a1', 'up-at-root']);
  });

  test('runs are listed in reach', async ({ request }) => {
    // R9: flow_run is tree-scoped. A1 does not see the run at A; A sees both; by id it is a 404
    const seenAtA1 = (await runsOf(request, w().atA1, ids.queryFlow)).map((run) => run.id);
    expect(seenAtA1).toContain(ids.runAtA1);
    expect(seenAtA1).not.toContain(ids.runAtA);
    expectError(await call(request, w().atA1, 'GET', `/api/flow-runs/${ids.runAtA}`), 404, 'NOT_FOUND');
    expectError(await call(request, w().atA1, 'GET', `/api/flow-runs/${ids.runAtA}/steps`), 404, 'NOT_FOUND');
    const seenAtA = (await runsOf(request, w().atA, ids.queryFlow)).map((run) => run.id);
    expect(seenAtA).toEqual(expect.arrayContaining([ids.runAtA, ids.runAtA1]));
  });

  test('a signal outside reach finds no run', async ({ request }) => {
    // R19: a waiting run at A; a signal from A1 does not reach it (the run is a reference A1 cannot
    // see, as a missing run), one from A does
    const waiting = await flow(request, { signals: { go: {} }, definition: waitThenQuery(w().nodeCol) });
    const runId = await launched(request, w().atA, waiting.id);
    await runIn(request, w().atA, runId, ['WAITING']);
    expectError(await postSignal(request, w().atA1, runId), 400, 'reference', '/data/relationships/run');
    expectStatus(await postSignal(request, w().atA, runId), 201);
    const done = await runIn(request, w().atA, runId);
    expect(done.attributes.status, JSON.stringify(done.attributes)).toBe('SUCCEEDED');
    expect(namesRead(done)).toEqual(['at-a', 'at-a1', 'at-a2']);
  });

  test("a record-triggered run runs at the record's node", async ({ request }) => {
    // R11: the admin (a root binding) writes a record at A1; the run binds A1, not the root, and
    // acts as the writer's root assignment narrowed to A1's reach
    const triggered = await flow(request, {
      trigger: { type: 'record', config: { collection: w().nodeCol.name, changeTypes: ['CREATED'] } },
      definition: queryDefinition(w().nodeCol),
    });
    await recordAt(request, w().nodeCol, 'trig-a1', w().tree.a1);
    const [started] = await runsStarted(request, triggered.id, 1);
    await deactivate(request, triggered.id);
    const run = await runIn(request, admin, started.id);
    expect(relatedId(run, 'orgNode')).toBe(w().tree.a1);
    expect(namesRead(run)).toEqual(['at-a1', 'trig-a1']);
  });

  test('a run below the root cannot read a root collection', async ({ request }) => {
    // R18 with 03 R36: a record tool on `users` from a run at A1 is refused, as over HTTP
    const users = await flow(request, {
      definition: {
        startAt: 'Query',
        states: { Query: { type: 'task', tool: 'record.query', parameters: { collection: 'users', pageSize: 1 }, resultPath: '$.result', end: true } },
      },
    });
    const run = await runIn(request, w().atA1, await launched(request, w().atA1, users.id));
    expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('FAILED');
    expect(errorOf(run)).toEqual({ name: 'Record.Forbidden', reason: 'root-collection' });
  });

  test('a root-run flow needs runAs at the root', async ({ request }) => {
    // R16: runAt root needs runAs, a runAs with a live root assignment, and no manual trigger
    const onRecord = { type: 'record', config: { collection: w().nodeCol.name, changeTypes: ['CREATED'] } };
    const definition = queryDefinition(w().nodeCol);
    expectError(await postFlow(request, { active: false, trigger: onRecord, runAt: 'root', definition }), 400, 'runAsRequired', '/data/attributes/runAs');
    expectError(
      await postFlow(request, { active: false, trigger: onRecord, runAt: 'root', runAs: w().person.email, definition }),
      400,
      'runAsNotAtRoot',
      '/data/attributes/runAs',
    );
    expectError(await postFlow(request, { runAt: 'root', definition }), 400, 'notApplicable', '/data/attributes/runAt');
    const me = resourceOf(await call(request, admin, 'GET', '/api/me'));
    const ok = await postFlow(request, { active: false, trigger: onRecord, runAt: 'root', runAs: String(me.attributes.email), definition });
    expect(ok.status, show(ok)).toBe(201);
    flows.push(resourceOf(ok).id);
  });

  test('a root schedule needs runAs at the root', async ({ request }) => {
    // R21, R22: a schedule without fanOut runs at the root; fanOut's type rules
    const name = String(resourceOf(await call(request, admin, 'GET', `/api/flows/${ids.queryFlow}`)).attributes.name);
    const base = { jobType: 'flow.run', parameters: { flow: name, input: {} } };
    expectError(await postSchedule(request, { ...base, runAs: w().person.email }), 400, 'runAsNotAtRoot', '/data/attributes/runAs');
    expectError(
      await postSchedule(request, { ...base, runAs: w().person.email, fanOut: { nodeType: ROOT_TYPE } }),
      400,
      'rootTypeNotAllowed',
      '/data/attributes/fanOut/nodeType',
    );
    expectError(
      await postSchedule(request, { jobType: 'core.job-runs.retention', parameters: {}, fanOut: { nodeType: w().tree.types[1] } }),
      400,
      'fanOutNotSupported',
      '/data/attributes/fanOut',
    );
  });

  test('a scheduled flow fans out to each node of a type', async ({ request }) => {
    // R22–R25: one run per customer node (A1, A2), each at its node, as runAs's covering assignment (A)
    const name = String(resourceOf(await call(request, admin, 'GET', `/api/flows/${ids.queryFlow}`)).attributes.name);
    const created = await postSchedule(request, {
      jobType: 'flow.run',
      parameters: { flow: name, input: {} },
      runAs: w().person.email,
      fanOut: { nodeType: w().tree.types[1] },
    });
    expect(created.status, show(created)).toBe(201);
    ids.fanOut = resourceOf(created).id;
    schedules.push(ids.fanOut);
    const before = new Set((await runsOf(request, admin, ids.queryFlow)).map((run) => run.id));
    const jobRun = await runScheduleNow(request, ids.fanOut);
    expect(jobRun.attributes.status, JSON.stringify(jobRun.attributes)).toBe('SUCCEEDED');
    expect(jobRun.attributes.output).toEqual({ started: 2, skipped: { suspended: 0, outOfReach: 0 } });
    const fresh = (await runsOf(request, admin, ids.queryFlow)).filter((run) => !before.has(run.id));
    const byNode = new Map<string, string[]>();
    const runAt = new Map<string, string>();
    for (const started of fresh) {
      const run = await runIn(request, admin, started.id);
      const node = String(relatedId(run, 'orgNode'));
      runAt.set(node, run.id);
      // only the fixture's `at-` records: other cases may add their own (`trig-a1`)
      byNode.set(node, namesRead(run).filter((name) => name.startsWith('at-')));
    }
    expect(Object.fromEntries(byNode)).toEqual({ [w().tree.a1]: ['at-a1'], [w().tree.a2]: ['at-a2'] });
    // the sibling's run is not seen from A1 (R9's negative)
    expectError(await call(request, w().atA1, 'GET', `/api/flow-runs/${runAt.get(w().tree.a2)}`), 404, 'NOT_FOUND');
    expect((await runsOf(request, w().atA1, ids.queryFlow)).map((run) => run.id)).not.toContain(runAt.get(w().tree.a2));
  });

  test('fan-out skips a node runAs does not cover', async ({ request }) => {
    // R14, R23: a customer under B, where the person holds nothing, gets no run
    const b1 = await createNode(request, admin, `B1 fl ${RUN}`, w().tree.types[1], w().tree.b);
    try {
      const jobRun = await runScheduleNow(request, ids.fanOut);
      expect(jobRun.attributes.output).toEqual({ started: 2, skipped: { suspended: 0, outOfReach: 1 } });
    } finally {
      expect([204, 404]).toContain((await deleteNode(request, admin, b1)).status);
    }
  });

  test('fan-out skips a suspended node', async ({ request }) => {
    // R23: a suspended customer gets no run; resumed, it gets one at the next tick
    expectStatus(await patchNode(request, admin, w().tree.a2, { status: 'SUSPENDED' }), 200);
    try {
      const jobRun = await runScheduleNow(request, ids.fanOut);
      expect(jobRun.attributes.output).toEqual({ started: 1, skipped: { suspended: 1, outOfReach: 0 } });
    } finally {
      expectStatus(await patchNode(request, admin, w().tree.a2, { status: 'ACTIVE' }), 200);
    }
  });

  test('a waiting run at a suspended node ends and stays ended', async ({ request }) => {
    // R3 (b), R4, §5 Q1: a record-triggered run waits at A3; A3 is suspended, which ends the run at
    // once (p9/12 R17); it takes no signal, and resuming A3 does not revive it
    const a3 = await createNode(request, admin, `A3 fl ${RUN}`, w().tree.types[1], w().tree.a);
    const waiting = await flow(request, {
      signals: { go: {} },
      trigger: { type: 'record', config: { collection: w().nodeCol.name, changeTypes: ['CREATED'] } },
      definition: waitThenQuery(w().nodeCol),
    });
    const record = await recordAt(request, w().nodeCol, 'at-a3', a3);
    try {
      const [started] = await runsStarted(request, waiting.id, 1);
      await deactivate(request, waiting.id);
      await runIn(request, admin, started.id, ['WAITING']);
      // R63: the waiting run blocks A3's delete
      const blocked = await deleteNode(request, admin, a3);
      expectError(blocked, 409, 'IN_USE');
      expect(JSON.stringify(blocked.body), 'the dependants name flow-runs').toContain('flow-runs');
      expectStatus(await patchNode(request, admin, a3, { status: 'SUSPENDED' }), 200);
      const ended = await runIn(request, admin, started.id);
      expect(ended.attributes.status).toBe('FAILED');
      expect(errorOf(ended)).toEqual({ name: ORG_CONTEXT_ENDED, reason: 'node-suspended' });
      expectError(await postSignal(request, admin, started.id), 409, 'FLOW_RUN_FINAL');
      expectStatus(await patchNode(request, admin, a3, { status: 'ACTIVE' }), 200);
      const later = resourceOf(await call(request, admin, 'GET', `/api/flow-runs/${started.id}`));
      expect(later.attributes.status, 'a resume restores nothing').toBe('FAILED');
    } finally {
      await call(request, admin, 'DELETE', `/api/${w().nodeCol.name}/${record}`);
      expect([204, 404]).toContain((await deleteNode(request, admin, a3)).status);
    }
  });

  test('a run whose actor no longer covers its node ends', async ({ request }) => {
    // R3 (d): the person (bound at A) writes a record at A4; the run waits at A4 as the person's A
    // assignment. A4 moves under B, out of that assignment's subtree: the next hop ends the run
    const a4 = await createNode(request, admin, `A4 fl ${RUN}`, w().tree.types[1], w().tree.a);
    const waiting = await flow(request, {
      signals: { go: {} },
      trigger: { type: 'record', config: { collection: w().nodeCol.name, changeTypes: ['CREATED'] } },
      definition: waitThenQuery(w().nodeCol),
    });
    const created = await postRecord(request, w().atA, w().nodeCol, 'at-a4', toNode(a4));
    expect(created.status, show(created)).toBe(201);
    try {
      const [started] = await runsStarted(request, waiting.id, 1);
      await deactivate(request, waiting.id);
      const parked = await runIn(request, admin, started.id, ['WAITING']);
      expect(relatedId(parked, 'orgNode')).toBe(a4);
      expect(claimId(relatedId(parked, 'orgAssignment') ?? '')).toBe(claimsOf(w().atA.token).org_assignment);
      expectStatus(await moveNode(request, admin, a4, w().tree.b), 200);
      expectStatus(await postSignal(request, admin, started.id), 201);
      const ended = await runIn(request, admin, started.id);
      expect(errorOf(ended)).toEqual({ name: ORG_CONTEXT_ENDED, reason: 'out-of-reach' });
    } finally {
      const body = created.body.data;
      if (isRecord(body)) await call(request, admin, 'DELETE', `/api/${w().nodeCol.name}/${String(body.id)}`);
      expect([204, 404]).toContain((await deleteNode(request, admin, a4)).status);
    }
  });
});
