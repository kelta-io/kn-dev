/**
 * P3.07 — record triggers: flows started by record changes on `KELTA_RECORDS`
 * (spec: kn-dev/specs/p3/07-record-triggers.md, §6).
 *
 * Kelta Next only. Black-box through `/api/trigger-types`, `/api/flows`, `/api/flow-runs` and a
 * scratch collection's record API. Status (2026-11-09): slice p3/07 is built; all 10 cases passed
 * twice on a local all-in-one test stack (`KN_PHASE=3 KN_SLICES=p3/07`). Environment: support/api.ts.
 *
 * Each case makes its own scratch collection and finds its runs by `filter[collection]` and
 * `filter[record]`. A flow's output is its final state, so `$.record` and `$.trigger` are read
 * from `output`. Flows are deleted before their collections (a trigger names its collection).
 */
import { expect, test, type APIRequestContext } from '@playwright/test';

import {
  RUN_WAIT_MS,
  admin,
  call,
  create,
  expectError,
  isRecord,
  need,
  resourceOf,
  resourcesOf,
  scratchCollection,
  show,
  sleep,
  tenantB,
  uniqueName,
  until,
  update,
  dropScratch,
  type Client,
  type Resource,
  type Scratch,
  type ScratchField,
} from '../support/api';
import { createFlow, errorNameOf, finishedRun, launch, outputOf, postFlow, relatedId } from '../support/flows';
import { forSlice } from '../support/slices';
import { wire } from '../../support/wire';

/** How long a case waits after its last expected run before it says no other run started. */
const SETTLE_MS = 5000;

/** The default `flows.trigger.max-chain-depth` (spec p3/09 C10). */
const MAX_CHAIN_DEPTH = 5;

const FIELDS: readonly ScratchField[] = [
  { name: 'title', type: 'STRING' },
  { name: 'status', type: 'STRING' },
  { name: 'amount', type: 'INTEGER' },
];

function recordTrigger(collection: string, changeTypes: readonly string[], extra: Record<string, unknown> = {}) {
  return { type: 'record', config: { collection, changeTypes, ...extra } };
}

/** A definition that writes `note` on the record that started it, so every run changes it again. */
function touchOwnRecord(): Record<string, unknown> {
  return {
    startAt: 'Touch',
    states: {
      Touch: {
        type: 'task',
        tool: 'record.update',
        parameters: { 'collection.$': '$.record.type', 'id.$': '$.record.id', attributes: { 'note.$': '$.run.id' } },
        resultPath: '$.result',
        end: true,
      },
    },
  };
}

async function ownId(request: APIRequestContext, client: Client): Promise<string> {
  const me = await call(request, client, 'GET', '/api/me');
  expect(me.status, show(me)).toBe(200);
  return resourceOf(me).id;
}

async function postRecord(
  request: APIRequestContext,
  client: Client,
  collection: string,
  attributes: Record<string, unknown>,
): Promise<Resource> {
  const result = await create(request, client, `/api/${collection}`, collection, attributes);
  expect(result.status, show(result)).toBe(201);
  return resourceOf(result);
}

/** The runs started for one record, optionally of one flow. */
async function runsFor(request: APIRequestContext, collection: string, recordId: string, flowId?: string): Promise<Resource[]> {
  const listed = await call(
    request,
    admin,
    'GET',
    `/api/flow-runs?filter[collection]=${collection}&filter[record]=${recordId}&page[size]=100`,
  );
  expect(listed.status, show(listed)).toBe(200);
  const runs = resourcesOf(listed);
  return flowId === undefined ? runs : runs.filter((run) => relatedId(run, 'flow') === flowId);
}

/** Waits for the one run of `flowId` for the record, and returns it final. */
async function recordRun(request: APIRequestContext, collection: string, recordId: string, flowId: string): Promise<Resource> {
  const runs = await until(() => runsFor(request, collection, recordId, flowId), (found) => found.length > 0, RUN_WAIT_MS);
  expect(runs, `a run of flow ${flowId} for record ${recordId}`).toHaveLength(1);
  return finishedRun(request, admin, runs[0].id);
}

function stateRecord(run: Resource): Resource {
  const record = outputOf(run).record;
  expect(isRecord(record), `$.record in ${JSON.stringify(run.attributes.output)}`).toBe(true);
  return record as unknown as Resource;
}

function stateTrigger(run: Resource): Record<string, unknown> {
  const trigger = outputOf(run).trigger;
  expect(isRecord(trigger), `$.trigger in ${JSON.stringify(run.attributes.output)}`).toBe(true);
  return trigger as Record<string, unknown>;
}

test.describe('P3.07 record triggers', forSlice('p3/07'), () => {
  const flows: string[] = [];
  const scratches: Scratch[] = [];
  const cleanups: (() => Promise<void>)[] = [];
  test.afterEach(async ({ request }) => {
    for (const id of flows.splice(0)) {
      await update(request, admin, `/api/flows/${id}`, 'flows', id, { active: false });
      await until(
        () => call(request, admin, 'DELETE', `/api/flows/${id}`),
        (result) => result.status !== 409,
        RUN_WAIT_MS,
      );
    }
    for (const scratch of scratches.splice(0)) await dropScratch(request, admin, scratch);
    for (const cleanup of cleanups.splice(0)) await cleanup();
  });

  async function scratch(request: APIRequestContext, fields: readonly ScratchField[] = FIELDS): Promise<Scratch> {
    const made = await scratchCollection(request, admin, fields);
    scratches.push(made);
    return made;
  }

  async function recordFlow(
    request: APIRequestContext,
    collection: string,
    changeTypes: readonly string[],
    extra: Record<string, unknown> = {},
    attributes: Record<string, unknown> = {},
  ): Promise<Resource> {
    const flow = await createFlow(request, admin, { trigger: recordTrigger(collection, changeTypes, extra), ...attributes });
    flows.push(flow.id);
    return flow;
  }

  test('the record trigger type names a collection and its change types', async ({ request }) => {
    // C1
    const listed = await call(request, admin, 'GET', '/api/trigger-types?filter[key]=record');
    expect(listed.status, show(listed)).toBe(200);
    const [entry] = resourcesOf(listed);
    expect(entry, 'the record trigger type is in the catalog').toBeDefined();
    expect(entry.attributes.requiresRunAs).toBe(false);
    const config = entry.attributes.configSchema as Record<string, unknown>;
    expect([...(config.required as string[])].sort()).toEqual(['changeTypes', 'collection']);
    expect(config.additionalProperties).toBe(false);
    const properties = config.properties as Record<string, Record<string, unknown>>;
    expect(Object.keys(properties).sort()).toEqual(['changeTypes', 'collection', 'condition', 'fields']);
    expect(JSON.stringify(properties.collection), 'collection names a collection').toContain('collections');
    expect(JSON.stringify(properties.changeTypes)).toContain('UPDATED');
    expect(properties.changeTypes.minItems).toBe(1);
  });

  test('the trigger is checked on save', async ({ request }) => {
    // C2
    const target = await scratch(request);
    const at = '/data/attributes/trigger/config';
    const save = (config: Record<string, unknown>, attributes: Record<string, unknown> = {}) =>
      postFlow(request, admin, { trigger: { type: 'record', config }, ...attributes });

    expectError(await save({ collection: 'no_such_collection', changeTypes: ['CREATED'] }), 400, 'reference', `${at}/collection`);
    expectError(await save({ collection: 'flows', changeTypes: ['CREATED'] }), 400, 'noFlowAccess', `${at}/collection`);
    expectError(await save({ collection: target.name }), 400, 'required');
    expectError(await save({ collection: target.name, changeTypes: [] }), 400, 'minItems', `${at}/changeTypes`);
    expectError(
      await save({ collection: target.name, changeTypes: ['UPDATED'], fields: ['title', 'nope'] }),
      400,
      'reference',
      `${at}/fields/1`,
    );
    expectError(
      await save({ collection: target.name, changeTypes: ['CREATED'], fields: ['title'] }),
      400,
      'fieldsNeedUpdate',
      `${at}/fields`,
    );
    expectError(await save({ collection: target.name, changeTypes: ['CREATED'], condition: 'amount >' }), 400, 'FORMULA_INVALID', `${at}/condition`);
    expectError(await save({ collection: target.name, changeTypes: ['CREATED'], condition: 'amount + 1' }), 400, 'FORMULA_INVALID', `${at}/condition`);
    expectError(await save({ collection: target.name, changeTypes: ['CREATED'], condition: 'nope > 1' }), 400, 'FORMULA_INVALID', `${at}/condition`);
    expectError(
      await save({ collection: target.name, changeTypes: ['CREATED'] }, { inputSchema: { type: 'object' } }),
      400,
      'inputSchemaNotAllowed',
      '/data/attributes/inputSchema',
    );

    const valid = await recordFlow(request, target.name, ['UPDATED'], { fields: ['status'], condition: 'amount > 10' });
    expect(valid.attributes.trigger).toMatchObject({ type: 'record', config: { collection: target.name } });
  });

  test('a created record starts the flow as its writer with the record in the state', async ({ request }) => {
    // R1, R3, R4, C3, C5, C6, C8
    const target = await scratch(request);
    const flow = await recordFlow(request, target.name, ['CREATED']);
    const record = await postRecord(request, admin, target.name, { title: 'first', status: 'new', amount: 5 });

    const run = await recordRun(request, target.name, record.id, flow.id);
    expect(run.attributes.status, JSON.stringify(run.attributes.error)).toBe('SUCCEEDED');
    expect(run.attributes.actorSource).toBe('WRITER');
    expect(relatedId(run, 'actor')).toBe(await ownId(request, admin));
    expect(run.attributes.chainDepth).toBe(0);
    expect(run.relationships?.record?.data).toEqual({ type: target.name, id: record.id });
    expect(run.attributes.trigger).toMatchObject({ type: 'record', change: 'CREATED', changedFields: [] });

    const state = stateRecord(run);
    expect(state).toMatchObject({ type: target.name, id: record.id, attributes: { title: 'first', status: 'new', amount: 5 } });
    const trigger = stateTrigger(run);
    expect(trigger).toMatchObject({ type: 'record', change: 'CREATED', changedFields: [], previous: null });
    expect(typeof trigger.eventId).toBe('string');
    expect(Number.isNaN(Date.parse(String(trigger.occurredAt))), 'occurredAt is a time').toBe(false);
    expect(outputOf(run).input).toEqual({});
  });

  test('an update starts the flow only when a listed field changed', async ({ request }) => {
    // R1, R3, C4, C6
    const target = await scratch(request);
    const record = await postRecord(request, admin, target.name, { title: 'watched', status: 'new', amount: 1 });
    const flow = await recordFlow(request, target.name, ['UPDATED'], { fields: ['status'] });

    const quiet = await update(request, admin, `/api/${target.name}/${record.id}`, target.name, record.id, { title: 'renamed' });
    expect(quiet.status, show(quiet)).toBe(200);
    await sleep(SETTLE_MS);
    expect(await runsFor(request, target.name, record.id, flow.id), 'a change outside the listed fields starts nothing').toHaveLength(0);

    const loud = await update(request, admin, `/api/${target.name}/${record.id}`, target.name, record.id, { status: 'done' });
    expect(loud.status, show(loud)).toBe(200);
    const run = await recordRun(request, target.name, record.id, flow.id);
    expect(run.attributes.status, JSON.stringify(run.attributes.error)).toBe('SUCCEEDED');
    const trigger = stateTrigger(run);
    expect(trigger).toMatchObject({ change: 'UPDATED', changedFields: ['status'] });
    expect((trigger.previous as Record<string, unknown>).attributes).toMatchObject({ title: 'renamed', status: 'new' });
    expect(stateRecord(run).attributes).toMatchObject({ title: 'renamed', status: 'done' });
  });

  test("the condition is checked against the record's new values", async ({ request }) => {
    // R1, C4
    const target = await scratch(request);
    const flow = await recordFlow(request, target.name, ['CREATED', 'UPDATED'], { condition: 'amount > 10' });
    const small = await postRecord(request, admin, target.name, { title: 'small', amount: 3 });
    const blank = await postRecord(request, admin, target.name, { title: 'no amount' });
    const large = await postRecord(request, admin, target.name, { title: 'large', amount: 30 });

    const run = await recordRun(request, target.name, large.id, flow.id);
    expect(run.attributes.status, JSON.stringify(run.attributes.error)).toBe('SUCCEEDED');
    await sleep(SETTLE_MS);
    expect(await runsFor(request, target.name, small.id, flow.id), 'false: no run').toHaveLength(0);
    expect(await runsFor(request, target.name, blank.id, flow.id), 'null: no run').toHaveLength(0);

    const grown = await update(request, admin, `/api/${target.name}/${small.id}`, target.name, small.id, { amount: 11 });
    expect(grown.status, show(grown)).toBe(200);
    const later = await recordRun(request, target.name, small.id, flow.id);
    expect(stateTrigger(later)).toMatchObject({ change: 'UPDATED' });
  });

  test('a deleted record starts the flow with its last values', async ({ request }) => {
    // R3, C6, C8
    const target = await scratch(request);
    const record = await postRecord(request, admin, target.name, { title: 'doomed', status: 'old', amount: 7 });
    const flow = await recordFlow(request, target.name, ['DELETED']);
    const deleted = await call(request, admin, 'DELETE', `/api/${target.name}/${record.id}`);
    expect([200, 204], show(deleted)).toContain(deleted.status);

    const run = await recordRun(request, target.name, record.id, flow.id);
    expect(run.attributes.status, JSON.stringify(run.attributes.error)).toBe('SUCCEEDED');
    expect(stateRecord(run)).toMatchObject({ id: record.id, attributes: { title: 'doomed', status: 'old', amount: 7 } });
    expect(stateTrigger(run)).toMatchObject({ change: 'DELETED', changedFields: [], previous: null });
    expect(run.relationships?.record?.data, 'the run keeps its deleted record').toEqual({ type: target.name, id: record.id });
  });

  test('every active flow on the collection starts its own run, an inactive one none', async ({ request }) => {
    // R2, C3
    const target = await scratch(request);
    const first = await recordFlow(request, target.name, ['CREATED']);
    const second = await recordFlow(request, target.name, ['CREATED', 'DELETED']);
    const inactive = await recordFlow(request, target.name, ['CREATED'], {}, { active: false });
    const updatesOnly = await recordFlow(request, target.name, ['UPDATED']);
    const record = await postRecord(request, admin, target.name, { title: 'fan out' });

    await recordRun(request, target.name, record.id, first.id);
    await recordRun(request, target.name, record.id, second.id);
    await sleep(SETTLE_MS);
    expect(await runsFor(request, target.name, record.id, inactive.id), 'an inactive flow starts nothing').toHaveLength(0);
    expect(await runsFor(request, target.name, record.id, updatesOnly.id), 'another change type starts nothing').toHaveLength(0);
    expect(await runsFor(request, target.name, record.id), 'one run per matching flow').toHaveLength(2);
  });

  test('a flow that keeps updating its own record stops at the chain depth', async ({ request }) => {
    // C7: a person's write starts depth 0; each run's own write starts the next one deeper
    const target = await scratch(request, [...FIELDS, { name: 'note', type: 'STRING' }]);
    const flow = await recordFlow(request, target.name, ['UPDATED'], {}, { definition: touchOwnRecord() });
    const record = await postRecord(request, admin, target.name, { title: 'loop' });
    const started = await update(request, admin, `/api/${target.name}/${record.id}`, target.name, record.id, { status: 'go' });
    expect(started.status, show(started)).toBe(200);

    const expected = MAX_CHAIN_DEPTH + 2;
    const runs = await until(
      () => runsFor(request, target.name, record.id, flow.id),
      (found) => found.length >= expected,
      RUN_WAIT_MS * 3,
    );
    await sleep(SETTLE_MS);
    const all = await Promise.all((await runsFor(request, target.name, record.id, flow.id)).map((run) => finishedRun(request, admin, run.id)));
    expect(all.length, `${runs.length} runs seen first`).toBe(expected);
    const depths = all.map((run) => run.attributes.chainDepth as number).sort((a, b) => a - b);
    expect(depths).toEqual([0, 1, 2, 3, 4, 5, 6]);
    const failed = all.filter((run) => run.attributes.status === 'FAILED');
    expect(failed, 'one failed run ends the chain').toHaveLength(1);
    expect(errorNameOf(failed[0])).toBe('Flow.ChainDepthExceeded');
    expect(failed[0].attributes.chainDepth).toBe(MAX_CHAIN_DEPTH + 1);
  });

  test('a launch runs a record flow against a named record', async ({ request }) => {
    // C9
    const target = await scratch(request);
    const other = await scratch(request);
    const record = await postRecord(request, admin, target.name, { title: 'tested', amount: 2 });
    const stranger = await postRecord(request, admin, other.name, { title: 'elsewhere' });
    const flow = await recordFlow(request, target.name, ['CREATED']);
    const named = (type: string, id: string) => ({ record: { data: { type, id } } });

    const bare = await launch(request, admin, flow.id, { why: 'test' }, { test: true });
    expect(bare.status, 'a launch without a record is allowed').toBe(201);
    const withRecord = await create(request, admin, '/api/flow-runs', 'flow-runs', { input: { why: 'test' }, test: true }, {
      flow: { data: { type: 'flows', id: flow.id } },
      ...named(target.name, record.id),
    });
    expect(withRecord.status, show(withRecord)).toBe(201);
    const run = await finishedRun(request, admin, resourceOf(withRecord).id);
    expect(run.attributes.status, JSON.stringify(run.attributes.error)).toBe('SUCCEEDED');
    expect(stateRecord(run)).toMatchObject({ type: target.name, id: record.id, attributes: { title: 'tested', amount: 2 } });
    expect(stateTrigger(run)).toMatchObject({ type: 'launch' });
    expect(outputOf(run).input).toEqual({ why: 'test' });

    const missing = await create(request, admin, '/api/flow-runs', 'flow-runs', { input: {} }, {
      flow: { data: { type: 'flows', id: flow.id } },
      ...named(target.name, wire('rec', '01900000-0000-7000-8000-000000000000')),
    });
    expect(missing.status, show(missing)).toBe(404);
    const wrongCollection = await create(request, admin, '/api/flow-runs', 'flow-runs', { input: {} }, {
      flow: { data: { type: 'flows', id: flow.id } },
      ...named(other.name, stranger.id),
    });
    expectError(wrongCollection, 400, 'reference', '/data/relationships/record');

    const manual = await createFlow(request, admin, {});
    flows.push(manual.id);
    const notRecord = await create(request, admin, '/api/flow-runs', 'flow-runs', { input: {} }, {
      flow: { data: { type: 'flows', id: manual.id } },
      ...named(target.name, record.id),
    });
    expectError(notRecord, 400, 'recordNotAllowed', '/data/relationships/record');
  });

  test("another tenant's change starts no run here", async ({ request }) => {
    // R6: tenant B has a collection of the same name; its change starts nothing in tenant A
    const other = need(tenantB, 'TENANT_B_BASE_URL and TENANT_B_TOKEN');
    const target = await scratch(request);
    const flow = await recordFlow(request, target.name, ['CREATED']);

    const twin = await create(request, other, '/api/collections', 'collections', { name: target.name, displayName: `Acc ${target.name}` });
    expect(twin.status, show(twin)).toBe(201);
    const twinId = resourceOf(twin).id;
    cleanups.push(async () => {
      await call(request, other, 'DELETE', `/api/collections/${twinId}?confirmDestructive=true`);
    });
    await until(
      () => call(request, other, 'GET', `/api/${target.name}?page[size]=1`),
      (result) => result.status === 200,
      60_000,
    );
    const elsewhere = await postRecord(request, other, target.name, {});
    const here = await postRecord(request, admin, target.name, { title: uniqueName('here') });

    await recordRun(request, target.name, here.id, flow.id);
    await sleep(SETTLE_MS);
    expect(await runsFor(request, target.name, elsewhere.id), "tenant B's record starts no run of tenant A").toHaveLength(0);
  });
});
