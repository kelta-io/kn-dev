/**
 * P3.12 — approvals in the app: the inbox, record-page actions, the timeline and flow launches
 * (spec: kn-dev/specs/p3/12-approvals-ui.md, §6).
 *
 * Kelta Next only. API cases through a record's `meta.approval`, `/api/approval-assignments`,
 * `/api/flow-runs`, `/api/activity-sources`, `/api/ui-messages`, `/api/ui-routes`, `/api/ui-views`
 * and `/api/ui-menus`; browser cases through the shell's app routes `/app/approvals` and
 * `/app/o/:collection/:id`, signed in as tenant A's admin (support/browser.ts). Status
 * (2026-11-09): written with the spec, not yet run; every case skips until slice p3/12 is built.
 * Selectors are the spec's test ids and copy (§3, §7): the implementer may rename one in the
 * slice's PR, changing these cases with it.
 *
 * The admin (System Administrator: `MANAGE_APPROVALS`, `MANAGE_WORKFLOWS`, `MODIFY_ALL_DATA`) defines
 * processes and flows; the member (Standard User) submits or approves, after the case grants their
 * profile the collection. Every case needs MEMBER_TOKEN. Each case makes its own scratch
 * collection, processes, flows, views and routes, and removes them.
 */
import AxeBuilder from '@axe-core/playwright';
import { expect, type APIRequestContext, type Page } from '@playwright/test';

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
  uniqueName,
  until,
  type ApiResult,
  type Client,
  type Resource,
  type Scratch,
} from '../support/api';
import {
  FIELDS,
  assignments,
  decide,
  getRecord,
  grantMember,
  me,
  patchRecord,
  pendingFor,
  postProcess,
  postRecord,
  profileId,
  readRequest,
  recall,
  step,
  submitted,
  type Crud,
} from '../support/approvals';
import { signIn, test, uiPath } from '../support/browser';
import { createFlow, deleteFlow, finishedRun, outputOf, relatedId } from '../support/flows';
import { forSlice } from '../support/slices';
import { wire } from '../../support/wire';

type Json = Record<string, unknown>;

/** The five record actions of the seeded record route (C2, C3). */
const RECORD_ACTIONS = [
  'core.approvals.submit',
  'core.approvals.approve',
  'core.approvals.reject',
  'core.approvals.recall',
  'core.approvals.cancel',
];

/** The run attributes a record's reader may see (C6). */
/** An approver who is neither the admin nor the member. */
const SECOND_ADMIN = process.env.SECOND_ADMIN_USERNAME ?? '';
const PROJECTED = ['status', 'flowName', 'flowDisplayName', 'trigger', 'queuedAt', 'startedAt', 'finishedAt'];

/** A flow that returns the launched record's title as `$.seen.title`. */
const READS_RECORD = {
  startAt: 'Seen',
  states: { Seen: { type: 'pass', parameters: { 'title.$': '$.record.attributes.title' }, resultPath: '$.seen', end: true } },
};

/** A `manual` trigger that declares `collection`, so a launch may name a record of it (C8). */
function manualOn(collection: string): Json {
  return { type: 'manual', config: { collection } };
}

/** The timeline block's page parameters (kn-sdk-web `RecordActivity`). */
const TIMELINE_PAGE = '&page[number]=1&page[size]=20';

const suffix = (): string => uniqueName('acc').slice(4).replace(/_/g, '-');

function json(value: unknown): Json {
  return isRecord(value) ? value : {};
}

/** The record's `meta.approval` in a single-record answer, or undefined. */
function approvalOf(result: ApiResult): Json | undefined {
  const meta = json(json(result.body.data).meta);
  return isRecord(meta.approval) ? meta.approval : undefined;
}

async function readApproval(request: APIRequestContext, client: Client, scratch: Scratch, id: string): Promise<Json | undefined> {
  const result = await call(request, client, 'GET', `/api/${scratch.name}/${id}`);
  expect(result.status, show(result)).toBe(200);
  return approvalOf(result);
}

/** The count of the caller's pending assignments, through `_aggregate` (C10's query). */
async function pendingCount(request: APIRequestContext, client: Client, userId: string): Promise<number> {
  const result = await call(
    request,
    client,
    'GET',
    `/api/approval-assignments/_aggregate?filter[approver][eq]=${userId}&filter[status][eq]=PENDING`,
  );
  expect(result.status, show(result)).toBe(200);
  const groups = json(json(result.body.data).attributes).groups;
  expect(Array.isArray(groups), show(result)).toBe(true);
  return Number(json((groups as unknown[])[0]).count ?? 0);
}

/** The one config row of `type` whose `name` is `name`. */
async function row(request: APIRequestContext, type: string, name: string): Promise<Resource> {
  const result = await call(request, admin, 'GET', `/api/${type}?filter[name][eq]=${encodeURIComponent(name)}`);
  expect(result.status, show(result)).toBe(200);
  const [found] = resourcesOf(result);
  expect(found, `${type} ${name} in ${show(result)}`).toBeDefined();
  return found;
}

/** The record's runs as `client` lists them through the record (C6). */
function recordRuns(request: APIRequestContext, client: Client, scratch: Scratch, id: string, query = ''): Promise<ApiResult> {
  return call(request, client, 'GET', `/api/flow-runs?filter[collection]=${scratch.name}&filter[record]=${id}${query}`);
}

/** POST /api/flow-runs for `flowId` on a record (C8); asserts nothing. */
function launchOn(
  request: APIRequestContext,
  client: Client,
  flowId: string,
  record: { type: string; id: string },
  attributes: Json = {},
): Promise<ApiResult> {
  return create(request, client, '/api/flow-runs', 'flow-runs', { input: {}, ...attributes }, {
    flow: { data: { type: 'flows', id: flowId } },
    record: { data: record },
  });
}

/** The view-definition document of spec p2/29. */
function definition(nodes: Json[], actions: Json = {}): Json {
  return { schemaVersion: 1, state: {}, sources: {}, actions, nodes };
}

/** A `kn.button` that runs `actions` on click. */
function button(id: string, label: string, actions: string[]): Json {
  return {
    kind: 'component',
    id,
    type: 'kn.button',
    componentVersion: '1.0.0',
    props: {},
    slots: { children: [{ kind: 'text', id: `${id}Label`, value: label }] },
    events: { click: actions },
  };
}

/** The `flow.launch` action of C13 for a flow name, on the route's record. */
function launchAction(flow: unknown): Json {
  return {
    kind: 'invoke',
    adapter: 'flow',
    operation: 'flow.launch',
    input: { flow, collection: { $route: 'collection' }, id: { $route: 'id' } },
  };
}

/** Opens the record page's More actions menu and chooses `label`. */
async function chooseAction(page: Page, label: string): Promise<void> {
  await page.getByRole('button', { name: 'More actions' }).click();
  await page.getByRole('menuitem', { name: label }).click();
}

// A trace or screenshot of a sign-in could hold the password: none, as in acceptance/ui-runtime.
test.use({ trace: 'off', screenshot: 'off' });

test.describe('P3.12 approvals in the app', forSlice('p3/12'), () => {
  const scratches: Scratch[] = [];
  const processes: string[] = [];
  const flows: string[] = [];
  const configs: { type: string; id: string }[] = [];
  test.afterEach(async ({ request }) => {
    for (const { type, id } of configs.splice(0).reverse()) await call(request, admin, 'DELETE', `/api/${type}/${id}`);
    for (const id of flows.splice(0)) await deleteFlow(request, admin, id);
    // A pending request blocks its process's deletion (spec p3/11 C4): recall what is still pending first.
    for (const id of processes.splice(0).reverse()) {
      const pending = await call(request, admin, 'GET', `/api/approval-requests?filter[process][eq]=${id}&filter[status][eq]=PENDING`);
      if (pending.status === 200) for (const row of resourcesOf(pending)) await recall(request, admin, row.id);
      await call(request, admin, 'DELETE', `/api/approval-processes/${id}`);
    }
    for (const scratch of scratches.splice(0)) await dropScratch(request, admin, scratch);
  });

  async function scratch(request: APIRequestContext): Promise<Scratch> {
    const made = await scratchCollection(request, admin, FIELDS);
    scratches.push(made);
    return made;
  }

  async function process(request: APIRequestContext, target: Scratch, attributes: Json): Promise<Resource> {
    const result = await postProcess(request, target, attributes);
    expect(result.status, show(result)).toBe(201);
    const made = resourceOf(result);
    processes.push(made.id);
    return made;
  }

  async function flow(request: APIRequestContext, attributes: Json): Promise<Resource> {
    const made = await createFlow(request, admin, attributes);
    flows.push(made.id);
    return made;
  }

  async function config(request: APIRequestContext, type: string, attributes: Json): Promise<ApiResult> {
    const result = await create(request, admin, `/api/${type}`, type, attributes);
    if (result.status === 201) configs.push({ type, id: resourceOf(result).id });
    return result;
  }

  /**
   * A collection the member reads (and more, when asked) with one record of the admin's, and a
   * one-step process "Review": the member approves when `approver` is `member`, the admin when it
   * is `admin`.
   */
  async function setUp(
    request: APIRequestContext,
    approver: 'member' | 'admin' | { user: string },
    crud: Crud = {},
    processAttributes: Json = {},
  ): Promise<{ target: Scratch; record: Resource; memberId: string; adminId: string }> {
    const asMember = need(member, 'MEMBER_TOKEN is not set');
    const target = await scratch(request);
    await grantMember(request, target, crud);
    const memberUser = await me(request, asMember);
    const adminUser = await me(request, admin);
    const email = typeof approver === 'object' ? approver.user : String((approver === 'member' ? memberUser : adminUser).attributes.email);
    await process(request, target, { steps: [step('Review', [{ user: email }])], ...processAttributes });
    const record = await postRecord(request, admin, target, { title: 'claim', amount: 500 });
    return { target, record, memberId: memberUser.id, adminId: adminUser.id };
  }

  // ---------------------------------------------------------------------------------------------
  // API
  // ---------------------------------------------------------------------------------------------

  test("a record serves each reader's approval state", async ({ request }) => {
    const asMember = need(member, 'MEMBER_TOKEN is not set');
    const { target, record, memberId, adminId } = await setUp(request, 'member');

    // Before a submit: the admin may update, the read-only member may not (C1).
    expect(await readApproval(request, admin, target, record.id)).toEqual({ submittable: true, pending: null });
    expect(await readApproval(request, asMember, target, record.id)).toEqual({ submittable: false, pending: null });

    const made = await submitted(request, admin, target, record.id);
    const forAdmin = json((await readApproval(request, admin, target, record.id))?.pending);
    expect(forAdmin).toMatchObject({
      request: made.id,
      submittedBy: adminId,
      currentStep: 'Review',
      recallable: true,
      cancellable: true,
      locked: { update: true, delete: true },
    });
    expect(forAdmin.assignment, 'the submitter has no assignment').toBeUndefined();
    expect((await readApproval(request, admin, target, record.id))?.submittable).toBe(false);

    const forMember = json((await readApproval(request, asMember, target, record.id))?.pending);
    expect(forMember).toMatchObject({
      request: made.id,
      assignment: (await pendingFor(request, made.id, memberId)).id,
      recallable: false,
      cancellable: false,
      locked: { update: true, delete: true },
    });

    // Lists never carry it; a collection without a process has none.
    const list = await call(request, admin, 'GET', `/api/${target.name}?filter[id][eq]=${record.id}`);
    expect(list.status, show(list)).toBe(200);
    const listed = (list.body.data as unknown[]).map(json);
    expect(listed.every((item) => json(item.meta).approval === undefined), show(list)).toBe(true);
    const plain = await scratch(request);
    const other = await postRecord(request, admin, plain, { title: 'plain' });
    expect(await readApproval(request, admin, plain, other.id)).toBeUndefined();
  });

  test('the lock state follows ADMIN_ONLY', async ({ request }) => {
    const asMember = need(member, 'MEMBER_TOKEN is not set');
    const { target, record } = await setUp(request, 'admin', { canEdit: true, canDelete: true }, { recordEditability: 'ADMIN_ONLY' });
    await submitted(request, asMember, target, record.id);
    // The admin is owner-exempt for edit and delete (MODIFY_ALL_DATA); the member is not.
    expect(json((await readApproval(request, admin, target, record.id))?.pending).locked).toEqual({ update: false, delete: false });
    expect(json((await readApproval(request, asMember, target, record.id))?.pending).locked).toEqual({ update: true, delete: true });
  });

  test('an approver counts and lists what waits on them', async ({ request }) => {
    const asMember = need(member, 'MEMBER_TOKEN is not set');
    const { target, record, memberId, adminId } = await setUp(request, 'member');
    const second = await postRecord(request, admin, target, { title: 'second', amount: 20 });
    const before = await pendingCount(request, asMember, memberId);
    const first = await submitted(request, admin, target, record.id);
    await submitted(request, admin, target, second.id);
    expect(await pendingCount(request, asMember, memberId)).toBe(before + 2);

    const listed = await call(
      request,
      asMember,
      'GET',
      `/api/approval-assignments?filter[approver][eq]=${memberId}&filter[status][eq]=PENDING&sort=createdAt&page[size]=100`,
    );
    expect(listed.status, show(listed)).toBe(200);
    const mine = resourcesOf(listed).filter((row) => row.attributes.collection === target.name);
    expect(mine.map((row) => relatedId(row, 'record'))).toEqual([record.id, second.id]);
    for (const row of mine) {
      expect(row.attributes.step).toBe('Review');
      expect(relatedId(row, 'submittedBy')).toBe(adminId);
      expect(typeof row.attributes.createdAt).toBe('string');
    }

    const [decision] = (await assignments(request, asMember, first.id)).filter((row) => row.attributes.status === 'PENDING');
    expect((await decide(request, asMember, decision.id, 'APPROVED')).status).toBe(200);
    expect(await pendingCount(request, asMember, memberId)).toBe(before + 1);
  });

  test("a record's readers see its runs' status and never their data", async ({ request }) => {
    const asMember = need(member, 'MEMBER_TOKEN is not set');
    const target = await scratch(request);
    await grantMember(request, target, {});
    const record = await postRecord(request, admin, target, { title: 'claim' });
    const made = await flow(request, { displayName: 'Acceptance reader flow', trigger: manualOn(target.name) });
    const on = { type: target.name, id: record.id };
    const launchedRun = await launchOn(request, admin, made.id, on, { input: { note: 'admin only' } });
    expect(launchedRun.status, show(launchedRun)).toBe(201);
    const runId = resourceOf(launchedRun).id;
    const testRun = await launchOn(request, admin, made.id, on, { test: true });
    expect(testRun.status, show(testRun)).toBe(201);
    await finishedRun(request, admin, runId);

    const seen = await recordRuns(request, asMember, target, record.id);
    expect(seen.status, show(seen)).toBe(200);
    const rows = resourcesOf(seen);
    expect(rows.map((run) => run.id), 'test runs are left out').toEqual([runId]);
    const [run] = rows;
    expect(Object.keys(run.attributes).every((name) => PROJECTED.includes(name)), show(seen)).toBe(true);
    expect(run.attributes).toMatchObject({ status: 'SUCCEEDED', flowDisplayName: 'Acceptance reader flow' });
    expect(run.attributes.trigger).toEqual({ type: 'launch' });
    const relationships = (run.relationships ?? {}) as Record<string, unknown>;
    expect(Object.keys(relationships).every((name) => ['actor', 'record'].includes(name)), show(seen)).toBe(true);
    for (const value of Object.values(relationships)) expect(Object.keys(json(value)), show(seen)).toEqual(['data']);
    const raw = json((seen.body.data as unknown[])[0]);
    expect(raw.meta, 'no resource meta').toBeUndefined();
    expect(Object.keys(json(raw.links)), show(seen)).toEqual(['self']);

    // The admin reads the same runs whole; test runs only with filter[test]=true (spec p3/03 C18).
    const whole = resourcesOf(await recordRuns(request, admin, target, record.id));
    expect(whole.map((item) => item.id)).toEqual([runId]);
    expect(whole[0]?.attributes.input).toEqual({ note: 'admin only' });
    const tests = resourcesOf(await recordRuns(request, admin, target, record.id, '&filter[test]=true'));
    expect(tests.map((item) => item.id)).toEqual([resourceOf(testRun).id]);

    // What the projection leaves out is a hidden field of spec p2/24: dropped from fields, 403 elsewhere.
    const sparse = await recordRuns(request, asMember, target, record.id, '&fields[flow-runs]=input,status');
    expect(sparse.status, show(sparse)).toBe(200);
    expect(resourcesOf(sparse)[0]?.attributes).toEqual({ status: 'SUCCEEDED' });
    expectError(await recordRuns(request, asMember, target, record.id, '&filter[input][eq]=x'), 403, 'FORBIDDEN');
    expectError(await recordRuns(request, asMember, target, record.id, '&filter[test]=true'), 403, 'FORBIDDEN');
    expectError(await recordRuns(request, asMember, target, record.id, '&include=flow'), 403, 'FORBIDDEN');
    expect((await recordRuns(request, asMember, target, record.id, '&filter[status][eq]=SUCCEEDED&sort=-queuedAt')).status).toBe(200);
    const grouped = await call(request, asMember, 'GET', `/api/flow-runs/_aggregate?filter[collection]=${target.name}&filter[record]=${record.id}&groupBy=status`);
    expect(grouped.status, show(grouped)).toBe(200);
    expectError(
      await call(request, asMember, 'GET', `/api/flow-runs/_aggregate?filter[collection]=${target.name}&filter[record]=${record.id}&groupBy=error`),
      403,
      'FORBIDDEN',
    );
    expectError(await call(request, asMember, 'GET', '/api/flow-runs'), 403, 'FORBIDDEN');
    expect([403, 404]).toContain((await call(request, asMember, 'GET', `/api/flow-runs/${runId}`)).status);

    // A record the member cannot read, or an unknown collection, answers an empty page.
    const hidden = await scratch(request);
    const secret = await postRecord(request, admin, hidden, { title: 'hidden' });
    const hiddenFlow = await flow(request, { trigger: manualOn(hidden.name) });
    const hiddenRun = await launchOn(request, admin, hiddenFlow.id, { type: hidden.name, id: secret.id });
    expect(hiddenRun.status, show(hiddenRun)).toBe(201);
    for (const none of [
      await recordRuns(request, asMember, hidden, secret.id),
      await call(request, asMember, 'GET', `/api/flow-runs?filter[collection]=${target.name}_absent&filter[record]=${record.id}`),
    ]) {
      expect(none.status, show(none)).toBe(200);
      expect(resourcesOf(none)).toEqual([]);
    }
  });

  test('the record scope takes one record by eq only', async ({ request }) => {
    const asMember = need(member, 'MEMBER_TOKEN is not set');
    const target = await scratch(request);
    await grantMember(request, target, {});
    const record = await postRecord(request, admin, target, { title: 'claim' });
    const other = await postRecord(request, admin, target, { title: 'other' });
    const base = `/api/flow-runs?filter[collection]=${target.name}`;
    expect((await call(request, asMember, 'GET', `/api/flow-runs?filter[collection][eq]=${target.name}&filter[record][eq]=${record.id}`)).status).toBe(200);
    for (const query of [
      `&filter[record][neq]=${record.id}`,
      `&filter[record][in]=${record.id},${other.id}`,
      '&filter[record][isnull]=false',
      `&filter[record]=${record.id}&filter[record]=${other.id}`,
    ]) {
      expectError(await call(request, asMember, 'GET', `${base}${query}`), 400, 'INVALID_QUERY');
    }
    expectError(
      await call(request, asMember, 'GET', `/api/flow-runs?filter[collection][neq]=${target.name}&filter[record]=${record.id}`),
      400,
      'INVALID_QUERY',
    );
  });

  test('a run whose trigger reads a field the reader cannot see is left out', async ({ request }) => {
    const asMember = need(member, 'MEMBER_TOKEN is not set');
    const target = await scratch(request);
    await grantMember(request, target, {});
    const field = await call(request, admin, 'GET', `/api/fields?filter[collectionId][eq]=${target.id}&filter[name][eq]=amount`);
    expect(field.status, show(field)).toBe(200);
    const hiding = await create(request, admin, '/api/profile-field-permissions', 'profile-field-permissions', { visibility: 'HIDDEN' }, {
      profileId: { data: { type: 'profiles', id: await profileId(request, 'Standard User') } },
      fieldId: { data: { type: 'fields', id: resourcesOf(field)[0]?.id } },
    });
    expect(hiding.status, show(hiding)).toBe(201);
    configs.push({ type: 'profile-field-permissions', id: resourceOf(hiding).id });
    const onFields = (fields: string[]): Json => ({ type: 'record', config: { collection: target.name, changeTypes: ['UPDATED'], fields } });
    const byAmount = await flow(request, { trigger: onFields(['amount']) });
    const byCondition = await flow(request, {
      trigger: { type: 'record', config: { collection: target.name, changeTypes: ['UPDATED'], condition: 'amount > 10' } },
    });
    const byTitle = await flow(request, { trigger: onFields(['title']) });
    const record = await postRecord(request, admin, target, { title: 'claim', amount: 1 });
    expect((await patchRecord(request, admin, target, record.id, { title: 'changed', amount: 500 })).status).toBe(200);

    const all = await until(
      () => recordRuns(request, admin, target, record.id),
      (result) => result.status === 200 && resourcesOf(result).length === 3,
      15_000,
    );
    expect(resourcesOf(all).map((run) => relatedId(run, 'flow')).sort(), show(all)).toEqual([byAmount.id, byCondition.id, byTitle.id].sort());
    // Once the member's grants hide amount, only the run whose trigger reads title is theirs to see.
    await expect
      .poll(async () => json(json((await getRecord(request, asMember, target, record.id)).body.data).attributes).amount, { timeout: 15_000 })
      .toBeUndefined();
    const seen = await recordRuns(request, asMember, target, record.id);
    expect(seen.status, show(seen)).toBe(200);
    expect(resourcesOf(seen).map((run) => run.attributes.flowName), show(seen)).toEqual([byTitle.attributes.name]);
  });

  test("a launch names a record of its flow's collection", async ({ request }) => {
    const target = await scratch(request);
    const elsewhere = await scratch(request);
    const record = await postRecord(request, admin, target, { title: 'claim' });
    const stranger = await postRecord(request, admin, elsewhere, { title: 'elsewhere' });
    const made = await flow(request, { displayName: 'Acceptance record flow', definition: READS_RECORD, trigger: manualOn(target.name) });
    const result = await launchOn(request, admin, made.id, { type: target.name, id: record.id });
    expect(result.status, show(result)).toBe(201);
    const run = await finishedRun(request, admin, resourceOf(result).id);
    expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
    expect(relatedId(run, 'record')).toBe(record.id);
    expect(run.attributes.flowDisplayName).toBe('Acceptance record flow');
    expect(json(run.attributes.trigger).type).toBe('launch');
    expect(json(outputOf(run).seen).title).toBe('claim');

    // Spec p3/07 C9's one rule: unknown or unreadable 404, another collection reference, no collection recordNotAllowed.
    // An id with another collection's prefix is refused before any lookup (spec p10/09 R22).
    const unknown = wire(record.id.slice(0, 3), '01900000-0000-7000-8000-000000000000');
    const missing = await launchOn(request, admin, made.id, { type: target.name, id: unknown });
    expect(missing.status, show(missing)).toBe(404);
    expectError(await launchOn(request, admin, made.id, { type: target.name, id: stranger.id }), 400, 'INVALID_ID', '/data/relationships/record/data/id');
    expectError(await launchOn(request, admin, made.id, { type: elsewhere.name, id: stranger.id }), 400, 'reference', '/data/relationships/record');
    expectError(await launchOn(request, admin, made.id, { type: `${target.name}_absent`, id: record.id }), 400, 'reference', '/data/relationships/record');
    const plain = await flow(request, {});
    expectError(await launchOn(request, admin, plain.id, { type: target.name, id: record.id }), 400, 'recordNotAllowed', '/data/relationships/record');
  });

  test("the timeline's approval and run sources are package rows", async ({ request }) => {
    const expected: Record<string, Json> = {
      'approval-submissions': { kind: 'entries', path: '/api/approval-requests', timeField: 'submittedAt', actorField: 'submittedBy', titleMessage: 'core.activity.approvalSubmitted', detailField: 'comment' },
      'approval-decisions': { kind: 'entries', path: '/api/approval-assignments', timeField: 'decidedAt', actorField: 'approver', titleMessage: 'core.activity.approvalDecision', titleVariant: 'status', detailField: 'comment' },
      'approval-endings': { kind: 'entries', path: '/api/approval-requests', timeField: 'completedAt', actorField: 'completedBy', titleMessage: 'core.activity.approvalEnded', titleVariant: 'status', detailField: 'completionComment' },
      'flow-runs': { kind: 'entries', path: '/api/flow-runs', timeField: 'queuedAt', actorField: 'actor', titleMessage: 'core.activity.flowRun', titleVariant: 'status' },
    };
    const result = await call(request, admin, 'GET', '/api/activity-sources?page[size]=100');
    expect(result.status, show(result)).toBe(200);
    const byName = new Map(resourcesOf(result).map((item) => [String(item.attributes.name), item.attributes]));
    for (const [name, attributes] of Object.entries(expected)) {
      expect(byName.get(name), `activity source ${name}`).toMatchObject(attributes);
      const params = json(byName.get(name)?.params);
      expect(Object.values(params)).toEqual(expect.arrayContaining(['{collection}', '{id}']));
    }
    expect(json(byName.get('approval-decisions')?.params)['filter[status][in]']).toBe('APPROVED,REJECTED');
    expect(json(byName.get('approval-endings')?.params)['filter[status][in]']).toBe('RECALLED,CANCELLED');

    // Every title and variant is copy every user reads (area app).
    const keys = [
      'core.activity.approvalSubmitted',
      'core.activity.approvalDecision.APPROVED',
      'core.activity.approvalDecision.REJECTED',
      'core.activity.approvalEnded.RECALLED',
      'core.activity.approvalEnded.CANCELLED',
      ...['QUEUED', 'RUNNING', 'WAITING', 'SUCCEEDED', 'FAILED', 'CANCELLED'].map((status) => `core.activity.flowRun.${status}`),
    ];
    for (const key of keys) {
      const message = await call(request, admin, 'GET', `/api/ui-messages?filter[key][eq]=${key}&filter[locale][eq]=en`);
      expect(message.status, show(message)).toBe(200);
      expect(resourcesOf(message).map((item) => item.attributes.area), key).toEqual(['app']);
    }
  });

  test('each timeline source answers a reader of the record', async ({ request }) => {
    const asMember = need(member, 'MEMBER_TOKEN is not set');
    const { target, record, memberId } = await setUp(request, 'member');
    const rejected = await submitted(request, admin, target, record.id, { comment: 'Please review' });
    expect((await decide(request, asMember, (await pendingFor(request, rejected.id, memberId)).id, 'REJECTED', 'Over budget')).status).toBe(200);
    const recalled = await submitted(request, admin, target, record.id);
    expect((await recall(request, admin, recalled.id)).status).toBe(200);
    const ran = await flow(request, { trigger: manualOn(target.name) });
    const launchedRun = await launchOn(request, admin, ran.id, { type: target.name, id: record.id });
    expect(launchedRun.status, show(launchedRun)).toBe(201);

    // Each row's request as kn-sdk-web's sourceRequest fills it, with the block's paging, as the member.
    const rows = await call(request, admin, 'GET', '/api/activity-sources?page[size]=100');
    expect(rows.status, show(rows)).toBe(200);
    const byName = new Map(resourcesOf(rows).map((item) => [String(item.attributes.name), item.attributes]));
    for (const name of ['approval-submissions', 'approval-decisions', 'approval-endings', 'flow-runs']) {
      const source = byName.get(name);
      expect(source, `activity source ${name}`).toBeDefined();
      const fill = (value: string): string => value.replaceAll('{collection}', target.name).replaceAll('{id}', record.id);
      const path = String(source?.path).replaceAll('{collection}', encodeURIComponent(target.name)).replaceAll('{id}', encodeURIComponent(record.id));
      const query = Object.entries(json(source?.params)).map(([key, value]) => `${key}=${encodeURIComponent(fill(String(value)))}`).join('&');
      const answered = await call(request, asMember, 'GET', `${path}?${query}${TIMELINE_PAGE}`);
      expect(answered.status, `${name}: ${show(answered)}`).toBe(200);
      expect(resourcesOf(answered).length, `${name}: ${show(answered)}`).toBeGreaterThan(0);
    }
  });

  test('the inbox, its route, its menu link and the record actions are seeded', async ({ request }) => {
    const route = (await row(request, 'ui-routes', 'core.app.approvals')).attributes;
    expect(route).toMatchObject({ path: '/app/approvals', area: 'app', target: { kind: 'view', ref: 'core.approvals.inbox' } });
    expect((route.permissions as unknown[] | undefined) ?? []).toEqual([]);

    const view = (await row(request, 'ui-views', 'core.approvals.inbox')).attributes;
    expect(view).toMatchObject({ area: 'app', active: true, published: true });
    // One `kn.page` holds the header and the two lists (kn-dev spec p8/35 R6).
    const [frame] = (json(view.definition).nodes as unknown[]).map(json);
    expect(frame?.type).toBe('kn.page');
    const lists = (json(frame?.slots).children as unknown[]).map(json).filter((node) => node.type === 'kn.record-list');
    const byId = new Map(lists.map((node) => [String(node.id), json(node.props)]));
    expect(byId.get('waiting')).toMatchObject({
      collection: 'approval-assignments',
      fixedFilters: expect.arrayContaining([
        { field: 'approver', op: 'eq', value: { $user: 'id' } },
        { field: 'status', op: 'eq', value: 'PENDING' },
      ]),
      rowParams: { collection: 'collection', id: 'record' },
    });
    expect(byId.get('submitted')).toMatchObject({
      collection: 'approval-requests',
      fixedFilters: [{ field: 'submittedBy', op: 'eq', value: { $user: 'id' } }],
      rowParams: { collection: 'collection', id: 'record' },
    });

    const menu = (await row(request, 'ui-menus', 'default')).attributes;
    const link = (menu.items as unknown[]).map(json).find((item) => item.key === 'approvals');
    expect(link).toMatchObject({ route: 'core.app.approvals', count: { collection: 'approval-assignments' } });

    const record = (await row(request, 'ui-routes', 'core.app.record')).attributes;
    expect(json(json(record.target).params).actions).toEqual(expect.arrayContaining(RECORD_ACTIONS));
  });

  test('a menu count is checked on save', async ({ request }) => {
    const target = await scratch(request);
    const menu = (count: Json): Json => ({
      name: `acc-${suffix()}`,
      displayName: 'Acceptance menu',
      region: 'app',
      sortOrder: 99,
      enabled: false,
      items: [{ key: 'counted', route: 'core.app.home', count }],
    });
    const valid = { collection: target.name, filters: [{ field: 'title', op: 'eq', value: { $user: 'id' } }] };
    const pointer = '/data/attributes/items/0/count';
    expectError(await config(request, 'ui-menus', menu({ ...valid, collection: `${target.name}_absent` })), 400, 'reference', `${pointer}/collection`);
    expectError(await config(request, 'ui-menus', menu({ ...valid, filters: [{ field: 'absent', op: 'eq', value: 'x' }] })), 400, 'unknownAttribute', `${pointer}/filters/0/field`);
    expectError(await config(request, 'ui-menus', menu({ ...valid, filters: [{ field: 'title', op: 'gt', value: 'x' }] })), 400, 'enum', `${pointer}/filters/0/op`);
    expectError(await config(request, 'ui-menus', menu({ ...valid, filters: [{ field: 'title', op: 'eq', value: { $route: 'id' } }] })), 400, 'invalidToken', `${pointer}/filters/0/value`);
    expectError(await config(request, 'ui-menus', menu({ ...valid, filters: [{ field: 'title', op: 'eq', value: { $user: 'email' } }] })), 400, 'invalidToken', `${pointer}/filters/0/value`);
    // More counts than the setting's ceiling (20) is over any tenant's value.
    const many = Array.from({ length: 21 }, (_, index) => ({ key: `counted-${index}`, route: 'core.app.home', count: valid }));
    expectError(await config(request, 'ui-menus', { ...menu(valid), items: many }), 400, 'maxItems', '/data/attributes/items');
    const saved = await config(request, 'ui-menus', menu(valid));
    expect(saved.status, show(saved)).toBe(201);
    // The count's collection is a graph edge (C10).
    expectError(await call(request, admin, 'DELETE', `/api/collections/${target.id}?confirmDestructive=true`), 409, 'IN_USE');
  });

  test("a published view's flow launch names an existing flow", async ({ request }) => {
    const made = await flow(request, {});
    const name = String(made.attributes.name);
    const view = (flowName: unknown, published = true): Json => ({
      name: `tenant.acc-${suffix()}`,
      displayName: 'Acceptance launch view',
      area: 'app',
      active: true,
      published,
      definition: definition([button('go', 'Run flow', ['run'])], { run: launchAction(flowName) }),
    });
    const at = '/data/attributes/definition/actions/run/input/flow';
    // Unresolved is an error on publish and a warning on a draft (spec p2/29); bound is always an error.
    const unresolved = expectError(await config(request, 'ui-views', view(`${name}-absent`)), 422, 'VIEW_INVALID', at);
    expect(json(unresolved.meta).diagnostic).toBe('VIEW_ACTION_UNRESOLVED');
    const draft = await config(request, 'ui-views', view(`${name}-absent`, false));
    expect(draft.status, show(draft)).toBe(201);
    const bound = expectError(await config(request, 'ui-views', view({ $route: 'flow' })), 422, 'VIEW_INVALID', at);
    expect(json(bound.meta).diagnostic).toBe('VIEW_ACTION_INVALID');
    const saved = await config(request, 'ui-views', view(name));
    expect(saved.status, show(saved)).toBe(201);
    expectError(await call(request, admin, 'DELETE', `/api/flows/${made.id}`), 409, 'IN_USE');
  });

  // ---------------------------------------------------------------------------------------------
  // Browser, as tenant A's admin
  // ---------------------------------------------------------------------------------------------

  test('the inbox lists what waits on me live and opens the record', async ({ page, request }) => {
    const asMember = need(member, 'MEMBER_TOKEN is not set');
    const { target, record } = await setUp(request, 'admin', { canEdit: true });
    await signIn(page);
    await page.goto(uiPath('/app/approvals'));
    const waiting = page.getByTestId('record-list').filter({ has: page.getByRole('heading', { name: 'Waiting on me' }) });
    // The first load ends before the submit, so the row below can only arrive live.
    await expect(waiting.getByTestId('empty-state').or(waiting.getByRole('table'))).toBeVisible();
    const rowOf = waiting.getByRole('row').filter({ hasText: target.name });
    await expect(rowOf).toHaveCount(0);

    // The member submits; the row arrives without a reload (C11).
    await submitted(request, asMember, target, record.id);
    await expect(rowOf).toHaveCount(1, { timeout: 15_000 });
    await expect(rowOf).toContainText('Review');
    // A plain cell: the row opens its record; the submitter's cell links the user instead.
    await rowOf.getByRole('cell', { name: 'Review' }).click();
    await expect(page).toHaveURL(new RegExp(`/app/o/${target.name}/${record.id}$`));
    await expect(page.getByTestId('record-approval')).toBeVisible();
  });

  // Kn-dev spec p8/36 R31–R33: the strip says what waits, who asked and why, and holds the decision.
  test('the strip shows who asked and why, and approves', async ({ page, request }) => {
    const asMember = need(member, 'MEMBER_TOKEN is not set');
    const { target, record, adminId } = await setUp(request, 'admin', { canEdit: true });
    const made = await submitted(request, asMember, target, record.id, { comment: 'Needed by Friday' });
    await signIn(page);
    await page.goto(uiPath(`/app/o/${target.name}/${record.id}`));
    const strip = page.getByTestId('record-approval');
    await expect(strip).toBeVisible();
    await expect(strip.getByTestId('record-approval-step')).toHaveText('Review');
    await expect(strip.getByTestId('record-approval-asked')).toContainText(/\S/);
    await expect(strip.getByTestId('record-approval-comment')).toHaveText('Needed by Friday');
    await expect(strip.getByRole('button')).toHaveText(['Reject', 'Approve']);
    // R32: what the strip offers is not in the menu too.
    await page.getByRole('button', { name: 'More actions' }).click();
    await expect(page.getByRole('menuitem', { name: 'Approve', exact: true })).toHaveCount(0);
    await expect(page.getByRole('menuitem', { name: 'Reject', exact: true })).toHaveCount(0);
    await page.keyboard.press('Escape');

    await strip.getByRole('button', { name: 'Approve' }).click();
    await page.getByTestId('approval-comment').fill('Looks right');
    await expect(page.getByTestId('approval-confirm'), 'the button names the decision').toHaveText('Approve');
    await page.getByTestId('approval-confirm').click();
    await expect(strip).toHaveCount(0, { timeout: 15_000 });

    expect((await readRequest(request, admin, made.id)).attributes.status).toBe('APPROVED');
    const decided = (await assignments(request, admin, made.id)).find((row) => relatedId(row, 'approver') === adminId);
    expect(decided?.attributes).toMatchObject({ status: 'APPROVED', comment: 'Looks right' });
  });

  test('a reader sees the strip with no buttons', async ({ browser, request }) => {
    test.skip(SECOND_ADMIN === '', 'SECOND_ADMIN_USERNAME is not set');
    const { target, record } = await setUp(request, { user: SECOND_ADMIN });
    await submitted(request, admin, target, record.id, { comment: 'Please review' });
    const context = await browser.newContext();
    try {
      const page = await context.newPage();
      await signIn(page, true);
      await page.goto(uiPath(`/app/o/${target.name}/${record.id}`));
      const strip = page.getByTestId('record-approval');
      await expect(strip.getByTestId('record-approval-comment')).toHaveText('Please review');
      await expect(strip.getByRole('button')).toHaveCount(0);
    } finally { await context.close(); }
  });

  test('a submitter submits and recalls on the record page, and the lock hides Edit', async ({ page, request }) => {
    const { target, record } = await setUp(request, 'member');
    await signIn(page);
    await page.goto(uiPath(`/app/o/${target.name}/${record.id}`));
    await expect(page.getByTestId('edit-button')).toBeVisible();

    await chooseAction(page, 'Submit for approval');
    await page.getByTestId('approval-comment').fill('Please review');
    await page.getByTestId('approval-confirm').click();
    await expect(page.getByTestId('record-approval')).toBeVisible({ timeout: 15_000 });
    await expect(page.getByTestId('edit-button')).toHaveCount(0);
    const pending = await call(
      request,
      admin,
      'GET',
      `/api/approval-requests?filter[collection][eq]=${target.name}&filter[record][eq]=${record.id}&filter[status][eq]=PENDING`,
    );
    const [made] = resourcesOf(pending);
    expect(made?.attributes.comment, show(pending)).toBe('Please review');

    await page.getByTestId('record-approval').getByRole('button', { name: 'Recall' }).click();
    await page.getByTestId('approval-confirm').click();
    await expect(page.getByTestId('record-approval')).toHaveCount(0, { timeout: 15_000 });
    await expect(page.getByTestId('edit-button')).toBeVisible();
    expect((await readRequest(request, admin, made.id)).attributes.status).toBe('RECALLED');
  });

  test('the timeline shows the submission, the decision and the run', async ({ page, request }) => {
    const asMember = need(member, 'MEMBER_TOKEN is not set');
    const { target, record, memberId } = await setUp(request, 'member');
    const made = await submitted(request, admin, target, record.id, { comment: 'Please review' });
    const assignment = await pendingFor(request, made.id, memberId);
    expect((await decide(request, asMember, assignment.id, 'REJECTED', 'Over budget')).status).toBe(200);
    const displayName = `Acceptance timeline ${suffix()}`;
    const ran = await flow(request, { displayName, trigger: manualOn(target.name) });
    const launchedRun = await launchOn(request, admin, ran.id, { type: target.name, id: record.id });
    expect(launchedRun.status, show(launchedRun)).toBe(201);
    await finishedRun(request, admin, resourceOf(launchedRun).id);

    await signIn(page);
    await page.goto(uiPath(`/app/o/${target.name}/${record.id}`));
    // The Activity section is collapsed and loads on open (#740): the default page's side column
    // item (kn-dev spec ops/ui-ledger R23), else the panel below the fields.
    await page
      .getByTestId('kn-accordion-trigger')
      .filter({ hasText: /^Activity$/ })
      .or(page.locator('summary', { hasText: /^Activity$/ }))
      .first()
      .click();
    const activity = page.getByTestId('record-activity');
    const entry = (text: string) => activity.getByTestId('activity-entry').filter({ hasText: text });
    await expect(entry('Submitted for approval')).toContainText('Please review');
    await expect(entry('Rejected at Review')).toContainText('Over budget');
    await expect(entry(`${displayName} succeeded`)).toHaveCount(1);
  });

  test('the menu counts what waits on me and follows it live', async ({ page, request }) => {
    const asMember = need(member, 'MEMBER_TOKEN is not set');
    const { target, record, adminId } = await setUp(request, 'admin', { canEdit: true });
    const second = await postRecord(request, admin, target, { title: 'second', amount: 20 });
    // One pending before the page loads, so a shown badge proves the first count arrived.
    const first = await submitted(request, asMember, target, record.id);
    const before = await pendingCount(request, admin, adminId);
    const shown = (count: number): string => (count > 99 ? '99+' : String(count));
    await signIn(page);
    await page.goto(uiPath('/app/home'));
    // The link is on the page with its own count (spec p8/36 R3); the button that summed them is gone.
    await expect(page.getByTestId('nav-item-approvals')).toBeVisible();
    const badge = page.getByTestId('nav-count-approvals');
    await expect(badge).toHaveText(shown(before), { timeout: 15_000 });

    const made = await submitted(request, asMember, target, second.id);
    await expect(badge).toHaveText(shown(before + 1), { timeout: 15_000 });

    for (const id of [made.id, first.id]) {
      const assignment = await pendingFor(request, id, adminId);
      expect((await decide(request, admin, assignment.id, 'APPROVED')).status).toBe(200);
    }
    if (before === 1) {
      await expect(badge).toHaveCount(0, { timeout: 15_000 });
    } else {
      await expect(badge).toHaveText(shown(before - 1), { timeout: 15_000 });
    }
  });

  /** A published app view with one `flow.launch` button and its route `/<segment>/:collection/:id`. */
  async function launchPage(request: APIRequestContext, flowName: string): Promise<string> {
    const viewName = `tenant.acc-${suffix()}`;
    const segment = `acc-${suffix()}`;
    const view = await config(request, 'ui-views', {
      name: viewName,
      displayName: 'Acceptance launch view',
      area: 'app',
      active: true,
      published: true,
      definition: definition([button('go', 'Run flow', ['run', 'done'])], {
        run: launchAction(flowName),
        done: { kind: 'toast', message: 'Flow started', severity: 'success' },
      }),
    });
    expect(view.status, show(view)).toBe(201);
    const route = await config(request, 'ui-routes', {
      name: `tenant.${segment}`,
      path: `/${segment}/:collection/:id`,
      area: 'app',
      chrome: 'app',
      target: { kind: 'view', ref: viewName },
      permissions: [],
      title: 'Acceptance launch',
      enabled: true,
    });
    expect(route.status, show(route)).toBe(201);
    return segment;
  }

  test('a view button launches a flow on its record after confirming', async ({ page, request }) => {
    const target = await scratch(request);
    const record = await postRecord(request, admin, target, { title: 'claim' });
    const displayName = `Acceptance button flow ${suffix()}`;
    const made = await flow(request, { displayName, definition: READS_RECORD, trigger: manualOn(target.name) });
    const segment = await launchPage(request, String(made.attributes.name));

    await signIn(page);
    await page.goto(uiPath(`/${segment}/${target.name}/${record.id}`));
    await page.getByRole('button', { name: 'Run flow' }).click();
    // The confirmation names the flow as the server serves it (spec p2/41 R19).
    await expect(page.getByTestId('flow-launch-dialog')).toBeVisible();
    await expect(page.getByTestId('flow-launch-name')).toHaveText(displayName);
    await page.getByTestId('flow-launch-confirm').click();
    await expect(page.getByText('Flow started')).toBeVisible({ timeout: 15_000 });

    const runs = await until(
      () => recordRuns(request, admin, target, record.id),
      (result) => result.status === 200 && resourcesOf(result).length === 1,
      15_000,
    );
    const [run] = resourcesOf(runs);
    expect(run, show(runs)).toBeDefined();
    expect(relatedId(run, 'flow')).toBe(made.id);
    expect(json(run.attributes.trigger).type).toBe('launch');
    const done = await finishedRun(request, admin, run.id);
    expect(relatedId(done, 'actor')).toBe((await me(request, admin)).id);
    expect(json(outputOf(done).seen).title).toBe('claim');
  });

  test('a refused flow launch starts no run', async ({ page, request }) => {
    const target = await scratch(request);
    const record = await postRecord(request, admin, target, { title: 'claim' });
    // An inactive flow is not in the caller's launchable flows, even for the admin, so the click
    // fails at that read, before any dialog or launch (spec p8/19 R14, R16).
    const made = await flow(request, { active: false, trigger: manualOn(target.name) });
    const segment = await launchPage(request, String(made.attributes.name));
    const launches: string[] = [];
    page.on('request', (sent) => {
      if (sent.method() === 'POST' && sent.url().includes('/api/flow-runs')) launches.push(sent.url());
    });

    await signIn(page);
    await page.goto(uiPath(`/${segment}/${target.name}/${record.id}`));
    await page.getByRole('button', { name: 'Run flow' }).click();
    await expect(page.getByRole('alert').getByText('That action did not complete')).toBeVisible();
    // The failure ends the action list: no dialog, no launch, no toast and no run.
    await expect(page.getByTestId('flow-launch-dialog')).toHaveCount(0);
    expect(launches).toEqual([]);
    await expect(page.getByText('Flow started')).toHaveCount(0);
    const runs = await recordRuns(request, admin, target, record.id);
    expect(runs.status, show(runs)).toBe(200);
    expect(resourcesOf(runs)).toEqual([]);
  });

  test('the inbox and an approval dialog have no axe violations', async ({ page, request }) => {
    const asMember = need(member, 'MEMBER_TOKEN is not set');
    const { target, record } = await setUp(request, 'admin', { canEdit: true });
    await submitted(request, asMember, target, record.id);
    await signIn(page);
    await page.goto(uiPath('/app/approvals'));
    await expect(page.getByRole('heading', { name: 'Waiting on me' })).toBeVisible();
    expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([]);

    await page.goto(uiPath(`/app/o/${target.name}/${record.id}`));
    await page.getByTestId('record-approval').getByRole('button', { name: 'Reject' }).click();
    await expect(page.getByTestId('approval-comment')).toBeVisible();
    expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([]);
  });
});
