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
import { expect, test, type APIRequestContext, type Page } from '@playwright/test';

import {
  admin,
  call,
  create,
  dropScratch,
  errorsOf,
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
  grantMember,
  me,
  pendingFor,
  postProcess,
  postRecord,
  readRequest,
  recall,
  step,
  submitted,
  type Crud,
} from '../support/approvals';
import { signIn, uiPath } from '../support/browser';
import { createFlow, deleteFlow, finishedRun, outputOf, relatedId } from '../support/flows';
import { forSlice } from '../support/slices';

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
const PROJECTED = ['status', 'flowName', 'flowDisplayName', 'trigger', 'queuedAt', 'startedAt', 'finishedAt'];

/** A flow that returns the launched record's title as `$.seen.title`. */
const READS_RECORD = {
  startAt: 'Seen',
  states: { Seen: { type: 'pass', parameters: { 'title.$': '$.record.attributes.title' }, resultPath: '$.seen', end: true } },
};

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

function diagnostics(result: ApiResult): unknown[] {
  return errorsOf(result).flatMap((error) => [error.code, json(error.meta).diagnostic]);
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
    approver: 'member' | 'admin',
    crud: Crud = {},
    processAttributes: Json = {},
  ): Promise<{ target: Scratch; record: Resource; memberId: string; adminId: string }> {
    const asMember = need(member, 'MEMBER_TOKEN is not set');
    const target = await scratch(request);
    await grantMember(request, target, crud);
    const memberUser = await me(request, asMember);
    const adminUser = await me(request, admin);
    const email = String((approver === 'member' ? memberUser : adminUser).attributes.email);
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
    const made = await flow(request, { displayName: 'Acceptance reader flow' });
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
    expect(run.attributes).toMatchObject({ status: 'SUCCEEDED', flowDisplayName: 'Acceptance reader flow', trigger: { type: 'launch' } });
    expect(Object.keys(run.relationships ?? {}).every((name) => ['actor', 'record'].includes(name)), show(seen)).toBe(true);

    // The admin reads the same runs whole.
    const whole = resourcesOf(await recordRuns(request, admin, target, record.id));
    expect(whole.map((item) => item.id).sort()).toEqual([runId, resourceOf(testRun).id].sort());
    expect(whole.find((item) => item.id === runId)?.attributes.input).toEqual({ note: 'admin only' });

    // What the projection leaves out is a hidden field; include is refused; nothing else opens.
    expectError(await recordRuns(request, asMember, target, record.id, '&fields[flow-runs]=input'), 403, 'FORBIDDEN');
    expectError(await recordRuns(request, asMember, target, record.id, '&filter[input][eq]=x'), 403, 'FORBIDDEN');
    expectError(await recordRuns(request, asMember, target, record.id, '&include=flow'), 400, 'INVALID_QUERY');
    expect((await recordRuns(request, asMember, target, record.id, '&filter[status][eq]=SUCCEEDED&sort=-queuedAt')).status).toBe(200);
    expect([403, 404]).toContain((await call(request, asMember, 'GET', '/api/flow-runs')).status);
    expect([403, 404]).toContain((await call(request, asMember, 'GET', `/api/flow-runs/${runId}`)).status);

    // A record the member cannot read answers an empty page.
    const hidden = await scratch(request);
    const secret = await postRecord(request, admin, hidden, { title: 'hidden' });
    const hiddenRun = await launchOn(request, admin, made.id, { type: hidden.name, id: secret.id });
    expect(hiddenRun.status, show(hiddenRun)).toBe(201);
    const none = await recordRuns(request, asMember, hidden, secret.id);
    expect(none.status, show(none)).toBe(200);
    expect(resourcesOf(none)).toEqual([]);
  });

  test('a launch names its record', async ({ request }) => {
    const target = await scratch(request);
    const record = await postRecord(request, admin, target, { title: 'claim' });
    const made = await flow(request, { displayName: 'Acceptance record flow', definition: READS_RECORD });
    const result = await launchOn(request, admin, made.id, { type: target.name, id: record.id });
    expect(result.status, show(result)).toBe(201);
    const run = await finishedRun(request, admin, resourceOf(result).id);
    expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
    expect(relatedId(run, 'record')).toBe(record.id);
    expect(run.attributes.flowDisplayName).toBe('Acceptance record flow');
    expect(json(run.attributes.trigger).type).toBe('launch');
    expect(json(outputOf(run).seen).title).toBe('claim');

    // An unknown record or collection is one answer.
    expectError(
      await launchOn(request, admin, made.id, { type: target.name, id: '00000000-0000-7000-8000-000000000000' }),
      400,
      'reference',
      '/data/relationships/record',
    );
    expectError(await launchOn(request, admin, made.id, { type: `${target.name}_absent`, id: record.id }), 400, 'reference', '/data/relationships/record');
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

  test('the inbox, its route, its menu link and the record actions are seeded', async ({ request }) => {
    const route = (await row(request, 'ui-routes', 'core.app.approvals')).attributes;
    expect(route).toMatchObject({ path: '/app/approvals', area: 'app', target: { kind: 'view', ref: 'core.approvals.inbox' } });
    expect((route.permissions as unknown[] | undefined) ?? []).toEqual([]);

    const view = (await row(request, 'ui-views', 'core.approvals.inbox')).attributes;
    expect(view).toMatchObject({ area: 'app', active: true, published: true });
    const lists = (json(view.definition).nodes as unknown[]).map(json).filter((node) => node.type === 'kn.record-list');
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
    const saved = await config(request, 'ui-menus', menu(valid));
    expect(saved.status, show(saved)).toBe(201);
    // The count's collection is a graph edge (C10).
    expectError(await call(request, admin, 'DELETE', `/api/collections/${target.id}?confirmDestructive=true`), 409, 'IN_USE');
  });

  test("a view's flow launch names an existing flow", async ({ request }) => {
    const made = await flow(request, {});
    const name = String(made.attributes.name);
    const view = (flowName: unknown): Json => ({
      name: `tenant.acc-${suffix()}`,
      displayName: 'Acceptance launch view',
      area: 'app',
      active: true,
      published: true,
      definition: definition([button('go', 'Run flow', ['run'])], { run: launchAction(flowName) }),
    });
    expectError(await config(request, 'ui-views', view(`${name}-absent`)), 400, 'reference', '/data/attributes/definition/actions/run/input/flow');
    const bound = await config(request, 'ui-views', view({ $route: 'flow' }));
    expect(bound.status, show(bound)).toBe(400);
    expect(diagnostics(bound)).toContain('VIEW_ACTION_INVALID');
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
    await expect(page.getByRole('heading', { name: 'Waiting on me' })).toBeVisible();
    const rowOf = page.getByRole('row').filter({ hasText: target.name });
    await expect(rowOf).toHaveCount(0);

    // The member submits; the row arrives without a reload (C11).
    await submitted(request, asMember, target, record.id);
    await expect(rowOf).toHaveCount(1, { timeout: 15_000 });
    await expect(rowOf).toContainText('Review');
    await rowOf.click();
    await expect(page).toHaveURL(new RegExp(`/app/o/${target.name}/${record.id}$`));
    await expect(page.getByTestId('record-approval-badge')).toBeVisible();
  });

  test('an approver approves on the record page with a comment', async ({ page, request }) => {
    const asMember = need(member, 'MEMBER_TOKEN is not set');
    const { target, record, adminId } = await setUp(request, 'admin', { canEdit: true });
    const made = await submitted(request, asMember, target, record.id);
    await signIn(page);
    await page.goto(uiPath(`/app/o/${target.name}/${record.id}`));
    await expect(page.getByTestId('record-approval-badge')).toBeVisible();
    await chooseAction(page, 'Approve');
    await page.getByTestId('approval-comment').fill('Looks right');
    await page.getByTestId('approval-confirm').click();
    await expect(page.getByTestId('record-approval-badge')).toHaveCount(0, { timeout: 15_000 });

    expect((await readRequest(request, admin, made.id)).attributes.status).toBe('APPROVED');
    const decided = (await assignments(request, admin, made.id)).find((row) => relatedId(row, 'approver') === adminId);
    expect(decided?.attributes).toMatchObject({ status: 'APPROVED', comment: 'Looks right' });
  });

  test('a submitter submits and recalls on the record page, and the lock hides Edit', async ({ page, request }) => {
    const { target, record } = await setUp(request, 'member');
    await signIn(page);
    await page.goto(uiPath(`/app/o/${target.name}/${record.id}`));
    await expect(page.getByTestId('edit-button')).toBeVisible();

    await chooseAction(page, 'Submit for approval');
    await page.getByTestId('approval-comment').fill('Please review');
    await page.getByTestId('approval-confirm').click();
    await expect(page.getByTestId('record-approval-badge')).toBeVisible({ timeout: 15_000 });
    await expect(page.getByTestId('edit-button')).toHaveCount(0);
    const pending = await call(
      request,
      admin,
      'GET',
      `/api/approval-requests?filter[collection][eq]=${target.name}&filter[record][eq]=${record.id}&filter[status][eq]=PENDING`,
    );
    const [made] = resourcesOf(pending);
    expect(made?.attributes.comment, show(pending)).toBe('Please review');

    await chooseAction(page, 'Recall');
    await page.getByTestId('approval-confirm').click();
    await expect(page.getByTestId('record-approval-badge')).toHaveCount(0, { timeout: 15_000 });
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
    const ran = await flow(request, { displayName });
    const launchedRun = await launchOn(request, admin, ran.id, { type: target.name, id: record.id });
    expect(launchedRun.status, show(launchedRun)).toBe(201);
    await finishedRun(request, admin, resourceOf(launchedRun).id);

    await signIn(page);
    await page.goto(uiPath(`/app/o/${target.name}/${record.id}`));
    const activity = page.getByTestId('record-activity');
    const entry = (text: string) => activity.getByTestId('activity-entry').filter({ hasText: text });
    await expect(entry('Submitted for approval')).toContainText('Please review');
    await expect(entry('Rejected at Review')).toContainText('Over budget');
    await expect(entry(`${displayName} succeeded`)).toHaveCount(1);
  });

  test('the menu counts what waits on me and follows it live', async ({ page, request }) => {
    const asMember = need(member, 'MEMBER_TOKEN is not set');
    const { target, record, adminId } = await setUp(request, 'admin', { canEdit: true });
    const before = await pendingCount(request, admin, adminId);
    const shown = (count: number): string => (count > 99 ? '99+' : String(count));
    await signIn(page);
    await page.goto(uiPath('/app/home'));
    await expect(page.getByTestId('nav-item-approvals')).toBeVisible();
    const badge = page.getByTestId('nav-count-approvals');
    if (before === 0) await expect(badge).toHaveCount(0);
    else await expect(badge).toHaveText(shown(before));

    const made = await submitted(request, asMember, target, record.id);
    await expect(badge).toHaveText(shown(before + 1), { timeout: 15_000 });

    const assignment = await pendingFor(request, made.id, adminId);
    expect((await decide(request, admin, assignment.id, 'APPROVED')).status).toBe(200);
    if (before === 0) await expect(badge).toHaveCount(0, { timeout: 15_000 });
    else await expect(badge).toHaveText(shown(before), { timeout: 15_000 });
  });

  test('a view button launches a flow on its record', async ({ page, request }) => {
    const target = await scratch(request);
    const record = await postRecord(request, admin, target, { title: 'claim' });
    const made = await flow(request, { definition: READS_RECORD });
    const viewName = `tenant.acc-${suffix()}`;
    const segment = `acc-${suffix()}`;
    const view = await config(request, 'ui-views', {
      name: viewName,
      displayName: 'Acceptance launch view',
      area: 'app',
      active: true,
      published: true,
      definition: definition([button('go', 'Run flow', ['run', 'done'])], {
        run: launchAction(String(made.attributes.name)),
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

    await signIn(page);
    await page.goto(uiPath(`/${segment}/${target.name}/${record.id}`));
    await page.getByRole('button', { name: 'Run flow' }).click();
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
    expect(relatedId(await finishedRun(request, admin, run.id), 'actor')).toBe((await me(request, admin)).id);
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
    await chooseAction(page, 'Reject');
    await expect(page.getByTestId('approval-comment')).toBeVisible();
    expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([]);
  });
});
