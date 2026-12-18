/**
 * P3.06 — record tools: create, update, delete, query and aggregate as the run's actor
 * (spec: kn-dev/specs/p3/06-record-tools.md, §6).
 *
 * Kelta Next only. Black-box through `/api/flows`, `/api/flow-runs`, `/api/scheduled-jobs`,
 * `/api/job-runs` and the record routes of scratch collections. Status (2026-11-08): written with
 * the spec, not yet run; every case skips until slice p3/06 is built. Environment: support/api.ts.
 *
 * Each case makes its own scratch collection and drops it, with the flows and jobs it made; runs
 * stay until retention. The member case needs MEMBER_TOKEN; the cross-tenant case needs tenant B.
 */
import { expect, test, type APIRequestContext } from '@playwright/test';

import {
  admin,
  call,
  create,
  dropScratch,
  expectError,
  isRecord,
  member,
  need,
  resourceOf,
  resourcesOf,
  scratchCollection,
  show,
  tenantB,
  uniqueName,
  until,
  type Client,
  type Resource,
  type Scratch,
  type ScratchField,
} from '../support/api';
import {
  createFlow,
  createScheduledJob,
  deleteFlow,
  deleteScheduledJob,
  errorNameOf,
  finishedJobRun,
  finishedRun,
  launched,
  outputOf,
  postFlow,
  relatedId,
  runNow,
  runSteps,
} from '../support/flows';
import { registerSecret } from '../support/run-secrets';
import { forSlice, sliceBuilt } from '../support/slices';
import { wire } from '../../support/wire';

const TOOLS = ['record.create', 'record.update', 'record.delete', 'record.query', 'record.aggregate'] as const;
const WRITE_TOOLS = ['record.create', 'record.update', 'record.delete'] as const;
const READ_TOOLS = ['record.query', 'record.aggregate'] as const;

/** A definition with one task of `tool` whose result lands at `$.result`. */
function oneTask(tool: string, parameters: Record<string, unknown>, extra: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    startAt: 'Do',
    states: { Do: { type: 'task', tool, parameters, resultPath: '$.result', end: true, ...extra } },
  };
}

/** The tool's output in a final run: `$.result`. */
function resultOf(run: Resource): Record<string, unknown> {
  const result = outputOf(run).result;
  return isRecord(result) ? result : {};
}

async function me(request: APIRequestContext, client: Client): Promise<Resource> {
  const result = await call(request, client, 'GET', '/api/me');
  expect(result.status, show(result)).toBe(200);
  return resourceOf(result);
}

async function postRecord(
  request: APIRequestContext,
  client: Client,
  scratch: Scratch,
  attributes: Record<string, unknown>,
): Promise<Resource> {
  const result = await create(request, client, `/api/${scratch.name}`, scratch.name, attributes);
  expect(result.status, show(result)).toBe(201);
  return resourceOf(result);
}

async function getRecord(request: APIRequestContext, client: Client, scratch: Scratch, id: string) {
  return call(request, client, 'GET', `/api/${scratch.name}/${id}`);
}

test.describe('P3.06 record tools', forSlice('p3/06'), () => {
  const flows: string[] = [];
  const jobs: string[] = [];
  const scratches: Scratch[] = [];
  test.afterEach(async ({ request }) => {
    for (const id of jobs.splice(0)) await deleteScheduledJob(request, admin, id);
    for (const id of flows.splice(0).reverse()) await deleteFlow(request, admin, id);
    for (const scratch of scratches.splice(0)) await dropScratch(request, admin, scratch);
  });

  async function scratch(request: APIRequestContext, fields: readonly ScratchField[]): Promise<Scratch> {
    const made = await scratchCollection(request, admin, fields);
    scratches.push(made);
    return made;
  }

  async function flow(request: APIRequestContext, definition: Record<string, unknown>): Promise<Resource> {
    const created = await createFlow(request, admin, { definition });
    flows.push(created.id);
    return created;
  }

  /** Launches a one-task flow as the admin and returns the final run. */
  async function runTool(
    request: APIRequestContext,
    tool: string,
    parameters: Record<string, unknown>,
    input: unknown = {},
    extra: Record<string, unknown> = {},
  ): Promise<Resource> {
    const created = await flow(request, oneTask(tool, parameters, extra));
    return finishedRun(request, admin, await launched(request, admin, created.id, input));
  }

  test('the catalog lists the five record tools with their errors', async ({ request }) => {
    for (const key of TOOLS) {
      const result = await call(request, admin, 'GET', `/api/flow-tools?filter[key]=${key}`);
      expect(result.status, show(result)).toBe(200);
      const [entry] = resourcesOf(result);
      expect(entry, `${key} in ${show(result)}`).toBeDefined();
      expect(entry.attributes).toMatchObject({
        key,
        kind: 'core',
        category: 'records',
        timeoutSeconds: 30,
        maxTimeoutSeconds: 60,
        idempotent: true,
      });
      expect(isRecord(entry.attributes.inputSchema), key).toBe(true);
      expect(isRecord(entry.attributes.outputSchema), key).toBe(true);
      const errors = entry.attributes.errors as unknown[];
      expect(errors, key).toEqual(expect.arrayContaining(['Record.Forbidden', 'Record.NotFound', 'Record.Busy', 'Record.ActorUnavailable']));
      if ((WRITE_TOOLS as readonly string[]).includes(key)) expect(errors, key).toContain('Record.Conflict');
      if ((READ_TOOLS as readonly string[]).includes(key)) expect(errors, key).toContain('Record.QueryInvalid');
    }
  });

  test('MANAGE_WORKFLOWS says it is admin-grade', async ({ request }) => {
    // C17 (a), (b): the permission says a flow acts as other users, and the seeded Solution
    // Manager profile no longer holds it.
    const listed = await call(request, admin, 'GET', '/api/permissions?filter[name][eq]=MANAGE_WORKFLOWS');
    expect(listed.status, show(listed)).toBe(200);
    const [permission] = resourcesOf(listed);
    expect(permission, show(listed)).toBeDefined();
    expect(String(permission.attributes.description)).toContain('Admin-grade');
    const profiles = await call(request, admin, 'GET', `/api/profiles?filter[name][eq]=${encodeURIComponent('Solution Manager')}`);
    expect(profiles.status, show(profiles)).toBe(200);
    const [solutionManager] = resourcesOf(profiles);
    expect(solutionManager, show(profiles)).toBeDefined();
    const grants = await call(
      request,
      admin,
      'GET',
      `/api/profile-system-permissions?filter[profileId][eq]=${solutionManager.id}&filter[permissionName][eq]=MANAGE_WORKFLOWS`,
    );
    expect(grants.status, show(grants)).toBe(200);
    expect(resourcesOf(grants), show(grants)).toEqual([]);
  });

  test('a launched flow creates a record from its input as its caller', async ({ request }) => {
    const target = await scratch(request, [
      { name: 'title', type: 'STRING' },
      { name: 'amount', type: 'INTEGER' },
      { name: 'origin', type: 'STRING' },
    ]);
    const run = await runTool(
      request,
      'record.create',
      { collection: target.name, attributes: { 'title.$': '$.input.title', 'amount.$': '$.input.amount', origin: 'from-flow' } },
      { title: 'made by a flow', amount: 7 },
    );
    expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
    const made = resultOf(run);
    expect(made).toMatchObject({ type: target.name, attributes: { title: 'made by a flow', amount: 7, origin: 'from-flow' } });
    const read = await getRecord(request, admin, target, String(made.id));
    expect(read.status, show(read)).toBe(200);
    expect(resourceOf(read).attributes).toMatchObject({ title: 'made by a flow', amount: 7, origin: 'from-flow' });
    expect(relatedId(resourceOf(read), 'createdBy'), 'the run acts as its caller').toBe((await me(request, admin)).id);
  });

  test('a flow updates the named fields of a record', async ({ request }) => {
    const target = await scratch(request, [
      { name: 'title', type: 'STRING' },
      { name: 'status', type: 'STRING' },
    ]);
    const record = await postRecord(request, admin, target, { title: 'keep me', status: 'new' });
    const run = await runTool(
      request,
      'record.update',
      { collection: target.name, 'id.$': '$.input.id', attributes: { status: 'triaged' } },
      { id: record.id },
    );
    expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
    expect(resultOf(run)).toMatchObject({ id: record.id, attributes: { title: 'keep me', status: 'triaged' } });
    expect(resourceOf(await getRecord(request, admin, target, record.id)).attributes).toMatchObject({ title: 'keep me', status: 'triaged' });
  });

  test('a flow deletes a record', async ({ request }) => {
    const target = await scratch(request, [{ name: 'title', type: 'STRING' }]);
    const record = await postRecord(request, admin, target, { title: 'doomed' });
    const run = await runTool(request, 'record.delete', { collection: target.name, 'id.$': '$.input.id' }, { id: record.id });
    expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
    expect(resultOf(run)).toEqual({ type: target.name, id: record.id, deleted: true });
    expect((await getRecord(request, admin, target, record.id)).status, 'the record is gone').toBe(404);
  });

  test('record.query filters, sorts and pages like the API', async ({ request }) => {
    const target = await scratch(request, [
      { name: 'title', type: 'STRING' },
      { name: 'amount', type: 'INTEGER' },
    ]);
    for (const [title, amount] of [['a', 5], ['b', 50], ['c', 500], ['d', 5000]] as const) {
      await postRecord(request, admin, target, { title, amount });
    }
    const parameters = {
      collection: target.name,
      filter: { amount: { 'gte.$': '$.input.min' } },
      sort: ['-amount'],
      fields: ['title', 'amount'],
      pageSize: 2,
    };
    const first = await runTool(request, 'record.query', parameters, { min: 50 });
    expect(first.attributes.status, JSON.stringify(first.attributes)).toBe('SUCCEEDED');
    const page = resultOf(first);
    expect((page.records as Resource[]).map((r) => r.attributes.title)).toEqual(['d', 'c']);
    expect(page).toMatchObject({ page: { number: 1, size: 2 }, hasMore: true });
    const second = await runTool(request, 'record.query', { ...parameters, page: 2 }, { min: 50 });
    expect((resultOf(second).records as Resource[]).map((r) => r.attributes.title)).toEqual(['b']);
    expect(resultOf(second).hasMore).toBe(false);
  });

  test('record.aggregate counts and sums by group', async ({ request }) => {
    const target = await scratch(request, [
      { name: 'stage', type: 'STRING' },
      { name: 'amount', type: 'INTEGER' },
    ]);
    for (const [stage, amount] of [['open', 1], ['open', 2], ['won', 10]] as const) {
      await postRecord(request, admin, target, { stage, amount });
    }
    const run = await runTool(request, 'record.aggregate', { collection: target.name, groupBy: ['stage'], sumOf: ['amount'] });
    expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
    const result = resultOf(run);
    expect(result.total).toBe(3);
    const groups = result.groups as { key: Record<string, unknown>; count: number; sum: Record<string, unknown> }[];
    const byStage = Object.fromEntries(groups.map((g) => [String(g.key.stage), g]));
    expect(byStage.open).toMatchObject({ count: 2, sum: { amount: 3 } });
    expect(byStage.won).toMatchObject({ count: 1, sum: { amount: 10 } });
  });

  test('a refused write raises Record.Invalid that catch takes, without a value in its cause', async ({ request }) => {
    const target = await scratch(request, [
      { name: 'title', type: 'STRING', required: true },
      { name: 'marker', type: 'STRING' },
    ]);
    const marker = uniqueName('marker');
    const created = await flow(request, {
      startAt: 'Make',
      states: {
        Make: {
          type: 'task',
          tool: 'record.create',
          parameters: { collection: target.name, attributes: { 'marker.$': '$.input.marker' } },
          catch: [{ errorEquals: ['Record.Invalid'], next: 'Recovered' }],
          end: true,
        },
        Recovered: { type: 'pass', end: true },
      },
    });
    const run = await finishedRun(request, admin, await launched(request, admin, created.id, { marker }));
    expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
    const error = outputOf(run).error as Record<string, unknown>;
    expect(error.name).toBe('Record.Invalid');
    expect(error.details).toEqual(expect.arrayContaining([expect.objectContaining({ pointer: '/data/attributes/title' })]));
    expect(JSON.stringify(error), 'a cause never holds a value').not.toContain(marker);
    const found = await call(request, admin, 'GET', `/api/${target.name}?filter[marker]=${marker}`);
    expect(resourcesOf(found), 'the refused write left nothing').toEqual([]);
  });

  test('a write in a step that then fails leaves nothing', async ({ request }) => {
    const target = await scratch(request, [{ name: 'title', type: 'STRING' }]);
    const limit = await call(request, admin, 'GET', '/api/admin/settings/flows.run.max-state-bytes');
    expect(limit.status, show(limit)).toBe(200);
    const max = Number(resourceOf(limit).attributes.value);
    // The input leaves the run state a few hundred bytes under the limit; the created record
    // written to $.result then passes it, so the step fails after its write succeeded (C7).
    const marker = uniqueName('rolled');
    const run = await runTool(
      request,
      'record.create',
      { collection: target.name, attributes: { 'title.$': '$.input.marker' } },
      { marker, pad: 'x'.repeat(max - 400) },
    );
    expect(run.attributes.status, JSON.stringify(run.attributes.error)).toBe('FAILED');
    expect(errorNameOf(run)).toBe('States.ResultTooLarge');
    const found = await call(request, admin, 'GET', `/api/${target.name}?filter[title]=${marker}`);
    expect(found.status, show(found)).toBe(200);
    expect(resourcesOf(found), 'the failed step rolled its write back').toEqual([]);
  });

  test('a validation rule raises Record.RuleFailed', async ({ request }) => {
    const target = await scratch(request, [{ name: 'amount', type: 'INTEGER' }]);
    const rule = await create(
      request,
      admin,
      '/api/validation-rules',
      'validation-rules',
      { name: uniqueName('acc-no-big'), errorConditionFormula: 'amount > 100', errorMessage: 'Too big' },
      { collectionId: { data: { type: 'collections', id: target.id } } },
    );
    expect(rule.status, show(rule)).toBe(201);
    try {
      const run = await runTool(request, 'record.create', { collection: target.name, attributes: { amount: 1000 } });
      expect(run.attributes.status).toBe('FAILED');
      expect(errorNameOf(run)).toBe('Record.RuleFailed');
    } finally {
      await call(request, admin, 'DELETE', `/api/validation-rules/${resourceOf(rule).id}`);
    }
  });

  test('an unknown record id raises Record.NotFound', async ({ request }) => {
    const target = await scratch(request, [{ name: 'title', type: 'STRING' }]);
    const run = await runTool(request, 'record.update', {
      collection: target.name,
      id: wire('rec', '01890000-0000-7000-8000-000000000000'),
      attributes: { title: 'x' },
    });
    expect(run.attributes.status).toBe('FAILED');
    expect(errorNameOf(run)).toBe('Record.NotFound');
  });

  test('a run acting as a member is refused where the member is refused', async ({ request }) => {
    test.setTimeout(180_000);
    const asMember = need(member, 'MEMBER_TOKEN is not set');
    const target = await scratch(request, [{ name: 'title', type: 'STRING' }]);
    // A new collection is closed to the Standard User profile until it is granted (spec p2/04 R9).
    const direct = await create(request, asMember, `/api/${target.name}`, target.name, { title: 'by hand' });
    expect(direct.status, `precondition: the member is refused directly: ${show(direct)}`).toBe(403);
    const created = await flow(request, oneTask('record.create', { collection: target.name, attributes: { title: 'by flow' } }));
    const job = await createScheduledJob(request, admin, {
      jobType: 'flow.run',
      parameters: { flow: created.attributes.name, input: {} },
      cron: '17 3 * * *',
      active: false,
      runAs: String((await me(request, asMember)).attributes.email),
    });
    jobs.push(job.id);
    const queued = await runNow(request, admin, job.id);
    expect(queued.status, show(queued)).toBe(201);
    const jobRun = await finishedJobRun(request, admin, resourceOf(queued).id);
    const flowRuns = await call(request, admin, 'GET', `/api/flow-runs?filter[jobRun]=${jobRun.id}`);
    const [flowRun] = resourcesOf(flowRuns);
    expect(flowRun, show(flowRuns)).toBeDefined();
    const done = await finishedRun(request, admin, flowRun.id);
    expect(done.attributes).toMatchObject({ status: 'FAILED', actorSource: 'RUN_AS' });
    expect(errorNameOf(done)).toBe('Record.Forbidden');
    // The same flow launched by the admin acts as the admin and succeeds.
    const asAdmin = await finishedRun(request, admin, await launched(request, admin, created.id, {}));
    expect(asAdmin.attributes.status, JSON.stringify(asAdmin.attributes)).toBe('SUCCEEDED');
  });

  test('a flow writes a system-maintained field the API cannot change', async ({ request }) => {
    const target = await scratch(request, [
      { name: 'title', type: 'STRING' },
      { name: 'tally', type: 'INTEGER', systemMaintained: true },
    ]);
    const record = await postRecord(request, admin, target, { title: 'counted' });
    const run = await runTool(request, 'record.update', { collection: target.name, id: record.id, attributes: { tally: 7 } });
    expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
    const path = `/api/${target.name}/${record.id}`;
    const changed = await call(request, admin, 'PATCH', path, { data: { type: target.name, id: record.id, attributes: { tally: 8 } } });
    expectError(changed, 400, 'systemMaintained', '/data/attributes/tally');
    expect(resourceOf(await call(request, admin, 'GET', path)).attributes.tally).toBe(7);
    const same = await call(request, admin, 'PATCH', path, { data: { type: target.name, id: record.id, attributes: { title: 'renamed' } } });
    expect(same.status, show(same)).toBe(200);
  });

  test('a seal blocks the flow until it reopens the record through a system-maintained flag', { tag: '@p2-47' }, async ({ request }) => {
    test.skip(!sliceBuilt('p2/47'), 'needs seal rules');
    const target = await scratch(request, [
      { name: 'title', type: 'STRING' },
      { name: 'sealed', type: 'BOOLEAN', systemMaintained: true },
    ]);
    const record = await postRecord(request, admin, target, { title: 'original' });
    const change = (attributes: Record<string, unknown>) => runTool(request, 'record.update', { collection: target.name, id: record.id, attributes });
    expect((await change({ sealed: true })).attributes.status).toBe('SUCCEEDED');
    const rule = await create(request, admin, '/api/seal-rules', 'seal-rules', {
      name: 'sealed', condition: 'sealed = true', allowedFields: ['sealed'], errorMessage: 'Sealed',
    }, { collectionId: { data: { type: 'collections', id: target.id } } });
    expect(rule.status, show(rule)).toBe(201);

    const refused = await change({ title: 'blocked' });
    expect(refused.attributes.status).toBe('FAILED');
    expect(errorNameOf(refused)).toBe('Record.Conflict');
    const path = `/api/${target.name}/${record.id}`;
    expectError(await call(request, admin, 'PATCH', path, {
      data: { type: target.name, id: record.id, attributes: { sealed: false } },
    }), 400, 'systemMaintained', '/data/attributes/sealed');
    expect(resourceOf(await call(request, admin, 'GET', path)).attributes).toMatchObject({ title: 'original', sealed: true });
    expect((await change({ sealed: false })).attributes.status).toBe('SUCCEEDED');
    expect((await change({ title: 'reopened' })).attributes.status).toBe('SUCCEEDED');
    expect(resourceOf(await call(request, admin, 'GET', path)).attributes).toMatchObject({ title: 'reopened', sealed: false });
  });

  test("a flow's write is history source WORKFLOW naming the run and the actor", async ({ request }) => {
    const target = await scratch(request, [{ name: 'title', type: 'STRING' }]);
    const tracked = await call(request, admin, 'PATCH', `/api/collections/${target.id}`, {
      data: { type: 'collections', id: target.id, attributes: { trackHistory: true } },
    });
    expect(tracked.status, show(tracked)).toBe(200);
    // The flag reaches the writer through the definition version: wait for the first version.
    const record = await postRecord(request, admin, target, { title: 'before' });
    const first = await until(
      () => call(request, admin, 'GET', `/api/${target.name}/${record.id}/_history`),
      (result) => resourcesOf(result).length > 0,
      30_000,
    );
    expect(resourcesOf(first).length, show(first)).toBeGreaterThan(0);
    const run = await runTool(request, 'record.update', { collection: target.name, id: record.id, attributes: { title: 'after' } });
    expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
    const history = await call(request, admin, 'GET', `/api/${target.name}/${record.id}/_history`);
    expect(history.status, show(history)).toBe(200);
    const row = resourcesOf(history).find((version) => version.attributes.changeSource === 'WORKFLOW');
    expect(row, show(history)).toBeDefined();
    expect(relatedId(row as Resource, 'changedBy')).toBe((await me(request, admin)).id);
    expect(relatedId(row as Resource, 'flowRun')).toBe(run.id);
  });

  test('encrypted values stay out of the run state', async ({ request }) => {
    const target = await scratch(request, [
      { name: 'title', type: 'STRING' },
      { name: 'note', type: 'STRING', encrypted: true },
    ]);
    // An encrypted field's value: in the run's secret inventory, so a leak into the output is found.
    const canary = registerSecret(uniqueName('canary'));
    const title = uniqueName('sealed');
    await postRecord(request, admin, target, { title, note: canary });
    const created = await createFlow(request, admin, {
      stepLogging: 'full',
      definition: oneTask('record.query', { collection: target.name, filter: { title: { eq: title } } }),
    });
    flows.push(created.id);
    const runId = await launched(request, admin, created.id, {});
    const run = await finishedRun(request, admin, runId);
    expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
    const [found] = resultOf(run).records as Resource[];
    expect(found.attributes.title).toBe(title);
    expect(found.attributes).not.toHaveProperty('note');
    expect(found.meta?.protectedFields).toContain('note');
    expect(JSON.stringify(run.attributes)).not.toContain(canary);
    expect(JSON.stringify((await runSteps(request, admin, runId)).map((s) => s.attributes))).not.toContain(canary);
  });

  test('literal collections, fields and operators are checked on save', async ({ request }) => {
    const target = await scratch(request, [{ name: 'title', type: 'STRING' }]);
    const at = '/data/attributes/definition/states/Do/parameters';
    const unknown = await postFlow(request, admin, { definition: oneTask('record.create', { collection: 'no_such_collection', attributes: {} }) });
    expectError(unknown, 400, 'reference', `${at}/collection`);
    // Neither a config type nor `users` has write flow access (C12).
    for (const collection of ['flows', 'users']) {
      const refused = await postFlow(request, admin, { definition: oneTask('record.create', { collection, attributes: {} }) });
      expectError(refused, 422, 'FLOW_PARAMETERS_INVALID', `${at}/collection`);
    }
    const field = await postFlow(request, admin, {
      definition: oneTask('record.create', { collection: target.name, attributes: { nope: 1 } }),
    });
    expectError(field, 422, 'FLOW_PARAMETERS_INVALID', `${at}/attributes/nope`);
    const operator = await postFlow(request, admin, {
      definition: oneTask('record.query', { collection: target.name, filter: { title: { bogus: 'x' } } }),
    });
    expectError(operator, 422, 'FLOW_PARAMETERS_INVALID', `${at}/filter/title/bogus`);
  });

  test("another tenant's record is not found", async ({ request }) => {
    const other = need(tenantB, 'TENANT_B_BASE_URL and TENANT_B_TOKEN are not set');
    const theirs = await scratchCollection(request, other, [{ name: 'title', type: 'STRING' }]);
    try {
      const record = await create(request, other, `/api/${theirs.name}`, theirs.name, { title: 'tenant B' });
      expect(record.status, show(record)).toBe(201);
      const ours = await scratch(request, [{ name: 'title', type: 'STRING' }]);
      const run = await runTool(request, 'record.update', {
        collection: ours.name,
        id: resourceOf(record).id,
        attributes: { title: 'reached across' },
      });
      expect(errorNameOf(run)).toBe('Record.NotFound');
      expect(resourceOf(await call(request, other, 'GET', `/api/${theirs.name}/${resourceOf(record).id}`)).attributes.title).toBe('tenant B');
    } finally {
      await dropScratch(request, other, theirs);
    }
  });
});
