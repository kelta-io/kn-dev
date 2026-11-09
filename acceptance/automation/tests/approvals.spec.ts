/**
 * P3.11 — approvals: processes, requests, decisions and the record lock
 * (spec: kn-dev/specs/p3/11-approvals.md, §6).
 *
 * Kelta Next only. Black-box through `/api/approval-processes`, `/api/approval-requests`,
 * `/api/approval-assignments`, `/api/flows`, `/api/flow-runs` and the record routes of scratch
 * collections. Status (2026-11-08): written with the spec, not yet run; every case skips until
 * slice p3/11 is built. Environment: support/api.ts.
 *
 * The admin (System Administrator: `MANAGE_APPROVALS`, `MODIFY_ALL_DATA`, `VIEW_ALL_DATA`) defines
 * processes and submits; the member (Standard User) approves, after the case grants their profile
 * the collection. Each case makes its own scratch collection and drops it with its processes.
 * Most cases need MEMBER_TOKEN; the cross-tenant case needs tenant B.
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
  update,
  type ApiResult,
  type Client,
  type Resource,
  type Scratch,
  type ScratchField,
} from '../support/api';
import { createFlow, deleteFlow, errorNameOf, finishedRun, launched, outputOf, relatedId } from '../support/flows';
import { forSlice } from '../support/slices';

/** The fields most cases use: a title, an amount, a status only approvals write, a manager. */
const FIELDS: readonly ScratchField[] = [
  { name: 'title', type: 'STRING' },
  { name: 'amount', type: 'INTEGER' },
  { name: 'stage', type: 'STRING', systemMaintained: true },
  { name: 'manager', type: 'LOOKUP', referenceTarget: 'users' },
];

/** The four outcomes' field updates: `stage` names the outcome. */
const STAGES = {
  submit: [{ field: 'stage', value: 'Submitted' }],
  approve: [{ field: 'stage', value: 'Approved' }],
  reject: [{ field: 'stage', value: 'Rejected' }],
  recall: [{ field: 'stage', value: 'Recalled' }],
};

interface Crud {
  readonly canCreate?: boolean;
  readonly canRead?: boolean;
  readonly canEdit?: boolean;
  readonly canDelete?: boolean;
}

async function me(request: APIRequestContext, client: Client): Promise<Resource> {
  const result = await call(request, client, 'GET', '/api/me');
  expect(result.status, show(result)).toBe(200);
  return resourceOf(result);
}

async function emailOf(request: APIRequestContext, client: Client): Promise<string> {
  return String((await me(request, client)).attributes.email);
}

async function profileId(request: APIRequestContext, name: string): Promise<string> {
  const result = await call(request, admin, 'GET', `/api/profiles?filter[name][eq]=${encodeURIComponent(name)}`);
  expect(result.status, show(result)).toBe(200);
  const [profile] = resourcesOf(result);
  expect(profile, show(result)).toBeDefined();
  return profile.id;
}

/** Grants the Standard User profile `crud` on `scratch` and waits until the member reads it. */
async function grantMember(request: APIRequestContext, scratch: Scratch, crud: Crud): Promise<void> {
  const asMember = need(member, 'MEMBER_TOKEN is not set');
  const grant = await call(request, admin, 'POST', '/api/profile-object-permissions', {
    data: {
      type: 'profile-object-permissions',
      attributes: { canCreate: false, canRead: true, canEdit: false, canDelete: false, ...crud },
      relationships: {
        profileId: { data: { type: 'profiles', id: await profileId(request, 'Standard User') } },
        collectionId: { data: { type: 'collections', id: scratch.id } },
      },
    },
  });
  expect(grant.status, show(grant)).toBe(201);
  await expect
    .poll(async () => (await call(request, asMember, 'GET', `/api/${scratch.name}?page[size]=1`)).status, { timeout: 15_000 })
    .toBe(200);
}

async function postRecord(
  request: APIRequestContext,
  client: Client,
  scratch: Scratch,
  attributes: Record<string, unknown>,
  relationships?: Record<string, unknown>,
): Promise<Resource> {
  const result = await create(request, client, `/api/${scratch.name}`, scratch.name, attributes, relationships);
  expect(result.status, show(result)).toBe(201);
  return resourceOf(result);
}

function getRecord(request: APIRequestContext, client: Client, scratch: Scratch, id: string): Promise<ApiResult> {
  return call(request, client, 'GET', `/api/${scratch.name}/${id}`);
}

function patchRecord(
  request: APIRequestContext,
  client: Client,
  scratch: Scratch,
  id: string,
  attributes: Record<string, unknown>,
): Promise<ApiResult> {
  return update(request, client, `/api/${scratch.name}/${id}`, scratch.name, id, attributes);
}

/** POST /api/approval-processes; asserts nothing. */
function postProcess(
  request: APIRequestContext,
  scratch: Scratch,
  attributes: Record<string, unknown>,
): Promise<ApiResult> {
  return create(request, admin, '/api/approval-processes', 'approval-processes', {
    name: uniqueName('acc-approval').replace(/_/g, '-'),
    displayName: 'Acceptance approval',
    collection: scratch.name,
    fieldUpdates: STAGES,
    ...attributes,
  });
}

/** One step whose approvers are `approvers`. */
function step(name: string, approvers: readonly Record<string, string>[], extra: Record<string, unknown> = {}) {
  return { name, approvers, ...extra };
}

/** POST /api/approval-requests for `record`; asserts nothing. */
function submit(
  request: APIRequestContext,
  client: Client,
  scratch: Scratch,
  recordId: string,
  extra: { process?: string; comment?: string } = {},
): Promise<ApiResult> {
  const relationships: Record<string, unknown> = { record: { data: { type: scratch.name, id: recordId } } };
  if (extra.process !== undefined) relationships.process = { data: { type: 'approval-processes', id: extra.process } };
  return create(
    request,
    client,
    '/api/approval-requests',
    'approval-requests',
    extra.comment === undefined ? {} : { comment: extra.comment },
    relationships,
  );
}

async function submitted(
  request: APIRequestContext,
  client: Client,
  scratch: Scratch,
  recordId: string,
  extra: { process?: string; comment?: string } = {},
): Promise<Resource> {
  const result = await submit(request, client, scratch, recordId, extra);
  expect(result.status, show(result)).toBe(201);
  return resourceOf(result);
}

async function readRequest(request: APIRequestContext, client: Client, id: string): Promise<Resource> {
  const result = await call(request, client, 'GET', `/api/approval-requests/${id}`);
  expect(result.status, show(result)).toBe(200);
  return resourceOf(result);
}

/** The request's assignments, as `client` reads them. */
async function assignments(request: APIRequestContext, client: Client, requestId: string): Promise<Resource[]> {
  const result = await call(request, client, 'GET', `/api/approval-assignments?filter[request][eq]=${requestId}`);
  expect(result.status, show(result)).toBe(200);
  return resourcesOf(result);
}

/** The one pending assignment of `approverId` on the request. */
async function pendingFor(request: APIRequestContext, requestId: string, approverId: string): Promise<Resource> {
  const pending = (await assignments(request, admin, requestId)).filter(
    (row) => row.attributes.status === 'PENDING' && relatedId(row, 'approver') === approverId,
  );
  expect(pending, `one pending assignment of ${approverId}`).toHaveLength(1);
  return pending[0];
}

function decide(
  request: APIRequestContext,
  client: Client,
  assignmentId: string,
  status: 'APPROVED' | 'REJECTED',
  comment?: string,
): Promise<ApiResult> {
  return update(request, client, `/api/approval-assignments/${assignmentId}`, 'approval-assignments', assignmentId, {
    status,
    ...(comment === undefined ? {} : { comment }),
  });
}

function recall(request: APIRequestContext, client: Client, requestId: string): Promise<ApiResult> {
  return update(request, client, `/api/approval-requests/${requestId}`, 'approval-requests', requestId, { status: 'RECALLED' });
}

test.describe('P3.11 approvals', forSlice('p3/11'), () => {
  const scratches: Scratch[] = [];
  const processes: string[] = [];
  const flows: string[] = [];
  test.afterEach(async ({ request }) => {
    for (const id of flows.splice(0)) await deleteFlow(request, admin, id);
    // A pending request blocks its process's deletion (C4): recall what is still pending first.
    for (const id of processes.splice(0).reverse()) {
      const pending = await call(request, admin, 'GET', `/api/approval-requests?filter[process][eq]=${id}&filter[status][eq]=PENDING`);
      if (pending.status === 200) for (const row of resourcesOf(pending)) await recall(request, admin, row.id);
      await call(request, admin, 'DELETE', `/api/approval-processes/${id}`);
    }
    for (const scratch of scratches.splice(0)) await dropScratch(request, admin, scratch);
  });

  async function scratch(request: APIRequestContext, fields: readonly ScratchField[] = FIELDS): Promise<Scratch> {
    const made = await scratchCollection(request, admin, fields);
    scratches.push(made);
    return made;
  }

  async function process(request: APIRequestContext, target: Scratch, attributes: Record<string, unknown>): Promise<Resource> {
    const result = await postProcess(request, target, attributes);
    expect(result.status, show(result)).toBe(201);
    const made = resourceOf(result);
    processes.push(made.id);
    return made;
  }

  /** A collection the member reads (and edits, when asked), with one record and a one-step process the member approves. */
  async function memberApproves(
    request: APIRequestContext,
    processAttributes: Record<string, unknown> = {},
    crud: Crud = {},
  ): Promise<{ target: Scratch; record: Resource; made: Resource; memberId: string; memberEmail: string }> {
    const asMember = need(member, 'MEMBER_TOKEN is not set');
    const target = await scratch(request);
    await grantMember(request, target, crud);
    const memberUser = await me(request, asMember);
    const memberEmail = String(memberUser.attributes.email);
    const made = await process(request, target, {
      steps: [step('Review', [{ user: memberEmail }])],
      ...processAttributes,
    });
    const record = await postRecord(request, admin, target, { title: 'claim', amount: 500 });
    return { target, record, made, memberId: memberUser.id, memberEmail };
  }

  test('a process is checked on save: fields, approvers, conditions and its collection', async ({ request }) => {
    const target = await scratch(request, [...FIELDS, { name: 'doubled', type: 'FORMULA', formula: { expression: 'amount * 2', returnType: 'NUMBER' } }]);
    const adminEmail = await emailOf(request, admin);
    const steps = [step('Review', [{ user: adminEmail }])];
    expectError(
      await postProcess(request, target, { steps, fieldUpdates: { approve: [{ field: 'nope', value: 1 }] } }),
      400,
      'unknownAttribute',
      '/data/attributes/fieldUpdates/approve/0/field',
    );
    expectError(
      await postProcess(request, target, { steps, fieldUpdates: { approve: [{ field: 'doubled', value: 1 }] } }),
      400,
      'computed',
      '/data/attributes/fieldUpdates/approve/0/field',
    );
    expectError(
      await postProcess(request, target, { steps, fieldUpdates: { approve: [{ field: 'amount', value: 'many' }] } }),
      400,
      'type',
      '/data/attributes/fieldUpdates/approve/0/value',
    );
    expectError(
      await postProcess(request, target, { steps: [step('Review', [{ field: 'title' }])] }),
      400,
      'userFieldRequired',
      '/data/attributes/steps/0/approvers/0/field',
    );
    expectError(
      await postProcess(request, target, { steps: [step('Review', [{ user: 'nobody@example.com' }])] }),
      400,
      'reference',
      '/data/attributes/steps/0/approvers/0/user',
    );
    expectError(await postProcess(request, target, { steps, condition: 'amount >' }), 400, 'FORMULA_INVALID', '/data/attributes/condition');
    expectError(
      await postProcess(request, target, { steps: [step('Review', [{ user: adminEmail }], { condition: 'amount + 1' })] }),
      400,
      'FORMULA_INVALID',
      '/data/attributes/steps/0/condition',
    );
    expectError(await postProcess(request, target, { steps: [] }), 400, 'minItems', '/data/attributes/steps');
    const system = await create(request, admin, '/api/approval-processes', 'approval-processes', {
      name: uniqueName('acc-approval').replace(/_/g, '-'),
      displayName: 'On a system collection',
      collection: 'users',
      steps,
    });
    expectError(system, 400, 'userCollectionRequired', '/data/attributes/collection');
    // A valid process saves, and the field it writes cannot be deleted under it.
    const made = await process(request, target, { steps });
    expect(made.attributes).toMatchObject({ collection: target.name, active: true, recordEditability: 'LOCKED', allowRecall: true });
    const fields = await call(request, admin, 'GET', `/api/fields?filter[name][eq]=stage&filter[collectionId][eq]=${target.id}`);
    const [stage] = resourcesOf(fields);
    expect(stage, show(fields)).toBeDefined();
    expectError(await call(request, admin, 'DELETE', `/api/fields/${stage.id}`), 409, 'IN_USE');
  });

  test('submitting locks the record and assigns the first step', async ({ request }) => {
    const { target, record, memberId } = await memberApproves(request);
    const created = await submitted(request, admin, target, record.id, { comment: 'please' });
    expect(created.attributes).toMatchObject({ status: 'PENDING', collection: target.name, currentStep: 'Review', comment: 'please' });
    expect(relatedId(created, 'submittedBy')).toBe((await me(request, admin)).id);
    expect(relatedId(created, 'record')).toBe(record.id);
    const [assignment] = await assignments(request, admin, created.id);
    expect(assignment.attributes).toMatchObject({ status: 'PENDING', step: 'Review' });
    expect(relatedId(assignment, 'approver')).toBe(memberId);
    expect(resourceOf(await getRecord(request, admin, target, record.id)).attributes.stage).toBe('Submitted');
    // The admin holds MODIFY_ALL_DATA, but the process is LOCKED: nobody writes the record.
    expectError(await patchRecord(request, admin, target, record.id, { title: 'changed' }), 409, 'RECORD_LOCKED');
    expectError(await call(request, admin, 'DELETE', `/api/${target.name}/${record.id}`), 409, 'RECORD_LOCKED');
    expect(resourceOf(await getRecord(request, admin, target, record.id)).attributes.title).toBe('claim');
  });

  test('approving the last step approves the request, writes the outcome and unlocks', async ({ request }) => {
    const asMember = need(member, 'MEMBER_TOKEN is not set');
    const { target, memberId } = await memberApproves(request);
    const tracked = await call(request, admin, 'PATCH', `/api/collections/${target.id}`, {
      data: { type: 'collections', id: target.id, attributes: { trackHistory: true } },
    });
    expect(tracked.status, show(tracked)).toBe(200);
    // The flag reaches the writer through the definition version: wait for the first version.
    const record = await postRecord(request, admin, target, { title: 'claim', amount: 500 });
    const first = await until(
      () => call(request, admin, 'GET', `/api/${target.name}/${record.id}/_history`),
      (result) => resourcesOf(result).length > 0,
      30_000,
    );
    expect(resourcesOf(first).length, show(first)).toBeGreaterThan(0);
    const created = await submitted(request, admin, target, record.id);
    const assignment = await pendingFor(request, created.id, memberId);
    const decided = await decide(request, asMember, assignment.id, 'APPROVED', 'looks right');
    expect(decided.status, show(decided)).toBe(200);
    expect(resourceOf(decided).attributes).toMatchObject({ status: 'APPROVED', comment: 'looks right' });
    expect(typeof resourceOf(decided).attributes.decidedAt).toBe('string');
    const done = await readRequest(request, admin, created.id);
    expect(done.attributes.status).toBe('APPROVED');
    expect(typeof done.attributes.completedAt).toBe('string');
    expect(resourceOf(await getRecord(request, admin, target, record.id)).attributes.stage).toBe('Approved');
    // The outcome's history row names the approval and the approver, not a platform.
    const versions = await call(request, admin, 'GET', `/api/${target.name}/${record.id}/_history`);
    expect(versions.status, show(versions)).toBe(200);
    const approval = resourcesOf(versions).find((row) => row.attributes.changeSource === 'APPROVAL');
    expect(approval, show(versions)).toBeDefined();
    expect(relatedId(approval as Resource, 'changedBy')).toBe(memberId);
    expect(relatedId(approval as Resource, 'approvalRequest')).toBe(created.id);
    // Unlocked.
    const edited = await patchRecord(request, admin, target, record.id, { title: 'after' });
    expect(edited.status, show(edited)).toBe(200);
    // A decided assignment cannot be decided again.
    expectError(await decide(request, asMember, assignment.id, 'REJECTED'), 409, 'APPROVAL_NOT_PENDING');
  });

  test('a rejection ends the request with the rejection updates', async ({ request }) => {
    const asMember = need(member, 'MEMBER_TOKEN is not set');
    const { target, record, memberId } = await memberApproves(request, {
      steps: [step('First', [{ user: await emailOf(request, asMember) }]), step('Second', [{ user: await emailOf(request, admin) }])],
    });
    const created = await submitted(request, admin, target, record.id);
    const first = await pendingFor(request, created.id, memberId);
    expect((await decide(request, asMember, first.id, 'REJECTED', 'no')).status).toBe(200);
    const done = await readRequest(request, admin, created.id);
    expect(done.attributes.status).toBe('REJECTED');
    expect((await assignments(request, admin, created.id)).map((row) => row.attributes.step), 'the second step never started').toEqual(['First']);
    expect(resourceOf(await getRecord(request, admin, target, record.id)).attributes.stage).toBe('Rejected');
    expect((await patchRecord(request, admin, target, record.id, { title: 'fixed' })).status).toBe(200);
  });

  test('the submitter recalls; an approver cannot', async ({ request }) => {
    const asMember = need(member, 'MEMBER_TOKEN is not set');
    // The admin submits and the member approves: the approver reads the request but may not recall it.
    const { target, record } = await memberApproves(request, {}, { canCreate: true, canEdit: true });
    const theirs = await submitted(request, admin, target, record.id);
    expect((await recall(request, asMember, theirs.id)).status).toBe(403);
    // The member submits to the admin: a plain submitter, without MANAGE_APPROVALS, recalls.
    const adminEmail = await emailOf(request, admin);
    const own = await process(request, target, { order: -1, condition: 'amount < 100', steps: [step('Admin', [{ user: adminEmail }])] });
    const mine = await postRecord(request, asMember, target, { title: 'mine', amount: 10 });
    const created = await submitted(request, asMember, target, mine.id);
    expect(relatedId(created, 'process')).toBe(own.id);
    const recalled = await recall(request, asMember, created.id);
    expect(recalled.status, show(recalled)).toBe(200);
    expect(resourceOf(recalled).attributes.status).toBe('RECALLED');
    expect(relatedId(resourceOf(recalled), 'completedBy')).toBe((await me(request, asMember)).id);
    expect((await assignments(request, asMember, created.id)).map((row) => row.attributes.status)).toEqual(['CANCELLED']);
    expect(resourceOf(await getRecord(request, admin, target, mine.id)).attributes.stage).toBe('Recalled');
    expectError(await recall(request, asMember, created.id), 409, 'APPROVAL_NOT_PENDING');
  });

  test('an approvals admin cancels a request without its updates', async ({ request }) => {
    const asMember = need(member, 'MEMBER_TOKEN is not set');
    const { target, record } = await memberApproves(request);
    const created = await submitted(request, admin, target, record.id);
    const path = `/api/approval-requests/${created.id}`;
    expect((await update(request, asMember, path, 'approval-requests', created.id, { status: 'CANCELLED' })).status).toBe(403);
    const cancelled = await update(request, admin, path, 'approval-requests', created.id, {
      status: 'CANCELLED',
      completionComment: 'approver left',
    });
    expect(cancelled.status, show(cancelled)).toBe(200);
    expect(resourceOf(cancelled).attributes).toMatchObject({ status: 'CANCELLED', completionComment: 'approver left' });
    expect((await assignments(request, admin, created.id)).map((row) => row.attributes.status)).toEqual(['CANCELLED']);
    // No outcome's field updates apply: the record keeps the submit update, and is unlocked.
    expect(resourceOf(await getRecord(request, admin, target, record.id)).attributes.stage).toBe('Submitted');
    expect((await patchRecord(request, admin, target, record.id, { title: 'free' })).status).toBe(200);
  });

  test('without recall the submitter is refused and an approvals admin recalls', async ({ request }) => {
    const asMember = need(member, 'MEMBER_TOKEN is not set');
    const target = await scratch(request);
    await grantMember(request, target, { canCreate: true, canEdit: true });
    await process(request, target, { allowRecall: false, steps: [step('Review', [{ user: await emailOf(request, admin) }])] });
    const record = await postRecord(request, asMember, target, { title: 'mine', amount: 10 });
    const created = await submitted(request, asMember, target, record.id);
    expect((await recall(request, asMember, created.id)).status).toBe(403);
    const freed = await recall(request, admin, created.id);
    expect(freed.status, show(freed)).toBe(200);
    expect(resourceOf(freed).attributes.status).toBe('RECALLED');
  });

  test('the entry condition is evaluated and the first process that applies is taken', async ({ request }) => {
    const target = await scratch(request);
    const adminEmail = await emailOf(request, admin);
    const steps = [step('Review', [{ user: adminEmail }])];
    const large = await process(request, target, { order: 1, condition: 'amount > 1000', allowSelfApproval: true, steps });
    const any = await process(request, target, { order: 2, condition: 'amount > 100', allowSelfApproval: true, steps });
    const small = await postRecord(request, admin, target, { title: 'small', amount: 50 });
    expectError(await submit(request, admin, target, small.id), 409, 'APPROVAL_NOT_APPLICABLE');
    expectError(await submit(request, admin, target, small.id, { process: any.id }), 409, 'APPROVAL_NOT_APPLICABLE');
    const middle = await postRecord(request, admin, target, { title: 'middle', amount: 500 });
    expect(relatedId(await submitted(request, admin, target, middle.id), 'process')).toBe(any.id);
    const big = await postRecord(request, admin, target, { title: 'big', amount: 5000 });
    expect(relatedId(await submitted(request, admin, target, big.id), 'process')).toBe(large.id);
    // An inactive process never applies.
    const off = await update(request, admin, `/api/approval-processes/${any.id}`, 'approval-processes', any.id, { active: false });
    expect(off.status, show(off)).toBe(200);
    const another = await postRecord(request, admin, target, { title: 'another', amount: 500 });
    expectError(await submit(request, admin, target, another.id), 409, 'APPROVAL_NOT_APPLICABLE');
  });

  test('a submitter field limits who submits, and a reader who cannot update is refused', async ({ request }) => {
    const asMember = need(member, 'MEMBER_TOKEN is not set');
    const target = await scratch(request);
    await grantMember(request, target, { canEdit: true });
    const memberId = (await me(request, asMember)).id;
    await process(request, target, { submitterField: 'manager', steps: [step('Admin', [{ user: await emailOf(request, admin) }])] });
    const record = await postRecord(request, admin, target, { title: 'theirs' }, { manager: { data: { type: 'users', id: memberId } } });
    expectError(await submit(request, admin, target, record.id), 409, 'APPROVAL_NOT_APPLICABLE');
    const created = await submitted(request, asMember, target, record.id);
    expect(relatedId(created, 'submittedBy')).toBe(memberId);
    // A collection the member reads but may not update.
    const readOnly = await scratch(request);
    await grantMember(request, readOnly, {});
    await process(request, readOnly, { steps: [step('Admin', [{ user: await emailOf(request, admin) }])] });
    const other = await postRecord(request, admin, readOnly, { title: 'read only' });
    expect((await submit(request, asMember, readOnly, other.id)).status).toBe(403);
  });

  test('a record has one pending request', async ({ request }) => {
    const { target, record } = await memberApproves(request);
    await submitted(request, admin, target, record.id);
    expectError(await submit(request, admin, target, record.id), 409, 'APPROVAL_PENDING');
  });

  test('only the assigned approver decides', async ({ request }) => {
    const asMember = need(member, 'MEMBER_TOKEN is not set');
    const { target, record, memberId } = await memberApproves(request);
    const created = await submitted(request, admin, target, record.id);
    const assignment = await pendingFor(request, created.id, memberId);
    // The submitter is an approvals admin and reads the assignment, but it is not theirs.
    expect((await decide(request, admin, assignment.id, 'APPROVED')).status).toBe(403);
    const other = await update(request, asMember, `/api/approval-assignments/${assignment.id}`, 'approval-assignments', assignment.id, {
      status: 'APPROVED',
      step: 'Elsewhere',
    });
    expectError(other, 400, 'immutable', '/data/attributes/step');
    expect((await readRequest(request, admin, created.id)).attributes.status).toBe('PENDING');
    expect((await decide(request, asMember, assignment.id, 'APPROVED')).status).toBe(200);
  });

  test('a field approver is the user the record names, and none refuses the submit', async ({ request }) => {
    const asMember = need(member, 'MEMBER_TOKEN is not set');
    const target = await scratch(request);
    await grantMember(request, target, {});
    const memberId = (await me(request, asMember)).id;
    await process(request, target, { steps: [step('Manager', [{ field: 'manager' }])] });
    const managed = await postRecord(request, admin, target, { title: 'managed' }, { manager: { data: { type: 'users', id: memberId } } });
    const created = await submitted(request, admin, target, managed.id);
    expect(relatedId(await pendingFor(request, created.id, memberId), 'approver')).toBe(memberId);
    const unmanaged = await postRecord(request, admin, target, { title: 'unmanaged' });
    expectError(await submit(request, admin, target, unmanaged.id), 409, 'APPROVER_UNAVAILABLE');
    const left = await call(request, admin, 'GET', `/api/approval-requests?filter[collection][eq]=${target.name}&filter[record][eq]=${unmanaged.id}`);
    expect(resourcesOf(left), 'a refused submit leaves no request').toEqual([]);
    expect(resourceOf(await getRecord(request, admin, target, unmanaged.id)).attributes.stage ?? null).toBeNull();
  });

  test('a submitter is not their own approver unless the process allows it', async ({ request }) => {
    const target = await scratch(request);
    const adminId = (await me(request, admin)).id;
    const adminEmail = await emailOf(request, admin);
    // The submitter names themselves in the field the step reads.
    await process(request, target, { order: 1, condition: 'amount < 100', steps: [step('Manager', [{ field: 'manager' }])] });
    const own = await postRecord(request, admin, target, { title: 'own', amount: 10 }, { manager: { data: { type: 'users', id: adminId } } });
    const refused = await submit(request, admin, target, own.id);
    expectError(refused, 409, 'APPROVER_UNAVAILABLE');
    expect(resourceOf(await getRecord(request, admin, target, own.id)).attributes.stage ?? null, 'nothing changed').toBeNull();
    const allowed = await process(request, target, {
      order: 2,
      condition: 'amount >= 100',
      allowSelfApproval: true,
      steps: [step('Self', [{ user: adminEmail }])],
    });
    const big = await postRecord(request, admin, target, { title: 'big', amount: 500 });
    const created = await submitted(request, admin, target, big.id);
    expect(relatedId(created, 'process')).toBe(allowed.id);
    expect(relatedId(await pendingFor(request, created.id, adminId), 'approver')).toBe(adminId);
  });

  test('steps run in order and a false step condition skips its step', async ({ request }) => {
    const asMember = need(member, 'MEMBER_TOKEN is not set');
    const target = await scratch(request);
    await grantMember(request, target, {});
    const memberId = (await me(request, asMember)).id;
    const adminId = (await me(request, admin)).id;
    const memberEmail = await emailOf(request, asMember);
    const adminEmail = await emailOf(request, admin);
    await process(request, target, {
      allowSelfApproval: true,
      steps: [
        step('Member', [{ user: memberEmail }]),
        step('Large only', [{ user: adminEmail }], { condition: 'amount > 1000' }),
        step('Admin', [{ user: adminEmail }]),
      ],
    });
    const record = await postRecord(request, admin, target, { title: 'ordered', amount: 10 });
    const created = await submitted(request, admin, target, record.id);
    expect((await decide(request, asMember, (await pendingFor(request, created.id, memberId)).id, 'APPROVED')).status).toBe(200);
    expect((await readRequest(request, admin, created.id)).attributes).toMatchObject({ status: 'PENDING', currentStep: 'Admin' });
    expect((await decide(request, admin, (await pendingFor(request, created.id, adminId)).id, 'APPROVED')).status).toBe(200);
    expect((await readRequest(request, admin, created.id)).attributes.status).toBe('APPROVED');
    expect((await assignments(request, admin, created.id)).map((row) => row.attributes.step).sort()).toEqual(['Admin', 'Member']);
  });

  test('requireAll waits for every approver; otherwise the first decides', async ({ request }) => {
    const asMember = need(member, 'MEMBER_TOKEN is not set');
    const target = await scratch(request);
    await grantMember(request, target, {});
    const memberId = (await me(request, asMember)).id;
    const adminId = (await me(request, admin)).id;
    const both = [{ user: await emailOf(request, asMember) }, { user: await emailOf(request, admin) }];
    const all = await process(request, target, { order: 1, condition: 'amount > 100', allowSelfApproval: true, steps: [step('Both', both, { requireAll: true })] });
    const first = await process(request, target, { order: 2, condition: 'amount < 100', allowSelfApproval: true, steps: [step('Either', both)] });
    const everyone = await postRecord(request, admin, target, { title: 'all', amount: 500 });
    const allRequest = await submitted(request, admin, target, everyone.id);
    expect(relatedId(allRequest, 'process')).toBe(all.id);
    expect((await decide(request, asMember, (await pendingFor(request, allRequest.id, memberId)).id, 'APPROVED')).status).toBe(200);
    expect((await readRequest(request, admin, allRequest.id)).attributes.status, 'one of two approvals').toBe('PENDING');
    expect((await decide(request, admin, (await pendingFor(request, allRequest.id, adminId)).id, 'APPROVED')).status).toBe(200);
    expect((await readRequest(request, admin, allRequest.id)).attributes.status).toBe('APPROVED');
    const anyone = await postRecord(request, admin, target, { title: 'first', amount: 50 });
    const firstRequest = await submitted(request, admin, target, anyone.id);
    expect(relatedId(firstRequest, 'process')).toBe(first.id);
    const theirs = await pendingFor(request, firstRequest.id, memberId);
    const mine = await pendingFor(request, firstRequest.id, adminId);
    expect((await decide(request, admin, mine.id, 'APPROVED')).status).toBe(200);
    expect((await readRequest(request, admin, firstRequest.id)).attributes.status).toBe('APPROVED');
    const cancelled = await call(request, asMember, 'GET', `/api/approval-assignments/${theirs.id}`);
    expect(resourceOf(cancelled).attributes.status).toBe('CANCELLED');
    expectError(await decide(request, asMember, theirs.id, 'APPROVED'), 409, 'APPROVAL_NOT_PENDING');
  });

  test('ADMIN_ONLY lets an owner-exempt admin edit a pending record', async ({ request }) => {
    const asMember = need(member, 'MEMBER_TOKEN is not set');
    const { target, record } = await memberApproves(request, { recordEditability: 'ADMIN_ONLY' }, { canEdit: true });
    await submitted(request, admin, target, record.id);
    expectError(await patchRecord(request, asMember, target, record.id, { title: 'by the member' }), 409, 'RECORD_LOCKED');
    const edited = await patchRecord(request, admin, target, record.id, { title: 'by the admin' });
    expect(edited.status, show(edited)).toBe(200);
    // The admin's delete cancels the pending request with the record.
    const requests = `/api/approval-requests?filter[collection][eq]=${target.name}&filter[record][eq]=${record.id}`;
    const [pending] = resourcesOf(await call(request, admin, 'GET', requests));
    expect((await call(request, admin, 'DELETE', `/api/${target.name}/${record.id}`)).status).toBe(204);
    expect((await readRequest(request, admin, pending.id)).attributes.status).toBe('CANCELLED');
  });

  test('a flow cannot update a locked record', async ({ request }) => {
    const { target, record } = await memberApproves(request);
    await submitted(request, admin, target, record.id);
    const made = await createFlow(request, admin, {
      definition: {
        startAt: 'Do',
        states: {
          Do: {
            type: 'task',
            tool: 'record.update',
            parameters: { collection: target.name, id: record.id, attributes: { title: 'by a flow' } },
            end: true,
          },
        },
      },
    });
    flows.push(made.id);
    const run = await finishedRun(request, admin, await launched(request, admin, made.id, {}));
    expect(run.attributes.status).toBe('FAILED');
    expect(errorNameOf(run)).toBe('Record.Conflict');
    const error = run.attributes.error as Record<string, unknown>;
    expect(error.details).toEqual(expect.arrayContaining([expect.objectContaining({ code: 'RECORD_LOCKED' })]));
    expect(resourceOf(await getRecord(request, admin, target, record.id)).attributes.title).toBe('claim');
  });

  test("a request is read only by those involved and the record's readers", async ({ request }) => {
    const asMember = need(member, 'MEMBER_TOKEN is not set');
    const target = await scratch(request);
    const adminEmail = await emailOf(request, admin);
    await process(request, target, { allowSelfApproval: true, steps: [step('Self', [{ user: adminEmail }])] });
    const record = await postRecord(request, admin, target, { title: 'private' });
    const created = await submitted(request, admin, target, record.id);
    const path = `/api/approval-requests/${created.id}`;
    const byRecord = `/api/approval-requests?filter[collection][eq]=${target.name}&filter[record][eq]=${record.id}`;
    // The member is neither submitter nor approver and cannot read the record.
    expect((await call(request, asMember, 'GET', path)).status).toBe(404);
    const listed = await call(request, asMember, 'GET', '/api/approval-requests?page[size]=200');
    expect(listed.status, show(listed)).toBe(200);
    expect(resourcesOf(listed).map((row) => row.id)).not.toContain(created.id);
    expect(resourcesOf(await call(request, asMember, 'GET', byRecord))).toEqual([]);
    const [assignment] = await assignments(request, admin, created.id);
    expect((await call(request, asMember, 'GET', `/api/approval-assignments/${assignment.id}`)).status).toBe(404);
    // Once the member reads the record, they read its requests.
    await grantMember(request, target, {});
    expect(resourcesOf(await call(request, asMember, 'GET', byRecord)).map((row) => row.id)).toEqual([created.id]);
    expect((await call(request, asMember, 'GET', path)).status).toBe(200);
    // The pinned process is not served.
    expect(resourceOf(await call(request, asMember, 'GET', path)).attributes).not.toHaveProperty('fieldUpdates');
    expect((await call(request, admin, 'DELETE', path)).status).toBe(405);
    const forged = await create(request, admin, '/api/approval-assignments', 'approval-assignments', { status: 'APPROVED' }, {
      request: { data: { type: 'approval-requests', id: created.id } },
    });
    expect(forged.status, show(forged)).toBe(405);
  });

  test('a pending approver reads an owner-scoped record until they decide', async ({ request }) => {
    const asMember = need(member, 'MEMBER_TOKEN is not set');
    const { target, record, memberId } = await memberApproves(request);
    const scoped = await call(request, admin, 'PATCH', `/api/collections/${target.id}`, {
      data: { type: 'collections', id: target.id, attributes: { ownerField: 'createdBy', ownerScope: 'ALL', ownerScopeReads: true } },
    });
    expect(scoped.status, show(scoped)).toBe(200);
    await expect.poll(async () => (await getRecord(request, asMember, target, record.id)).status, { timeout: 15_000 }).toBe(404);
    const created = await submitted(request, admin, target, record.id);
    const seen = await getRecord(request, asMember, target, record.id);
    expect(seen.status, show(seen)).toBe(200);
    const listed = await call(request, asMember, 'GET', `/api/${target.name}?page[size]=200`);
    expect(resourcesOf(listed).map((row) => row.id)).toContain(record.id);
    expect((await patchRecord(request, asMember, target, record.id, { title: 'mine now' })).status, 'reads only').not.toBe(200);
    expect((await decide(request, asMember, (await pendingFor(request, created.id, memberId)).id, 'APPROVED')).status).toBe(200);
    expect((await getRecord(request, asMember, target, record.id)).status).toBe(404);
  });

  test('a flow submits a record as its actor', async ({ request }) => {
    const { target, record, made, memberId } = await memberApproves(request);
    const tool = await call(request, admin, 'GET', '/api/flow-tools?filter[key]=approval.submit');
    const [entry] = resourcesOf(tool);
    expect(entry, show(tool)).toBeDefined();
    expect(entry.attributes).toMatchObject({ kind: 'core', category: 'approvals', idempotent: true, maxTimeoutSeconds: 60 });
    expect(entry.attributes.errors).toEqual(expect.arrayContaining(['Approval.NotApplicable', 'Record.NotFound', 'Record.Forbidden']));
    const flow = await createFlow(request, admin, {
      definition: {
        startAt: 'Submit',
        states: {
          Submit: {
            type: 'task',
            tool: 'approval.submit',
            parameters: { collection: target.name, 'id.$': '$.input.id', process: made.attributes.name, comment: 'from a flow' },
            resultPath: '$.request',
            end: true,
          },
        },
      },
    });
    flows.push(flow.id);
    const run = await finishedRun(request, admin, await launched(request, admin, flow.id, { id: record.id }));
    expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
    const output = outputOf(run).request;
    expect(isRecord(output) && typeof output.id === 'string', JSON.stringify(output)).toBe(true);
    const created = await readRequest(request, admin, String((output as Record<string, unknown>).id));
    expect(created.attributes).toMatchObject({ status: 'PENDING', comment: 'from a flow' });
    expect(relatedId(created, 'submittedBy')).toBe((await me(request, admin)).id);
    expect(relatedId(await pendingFor(request, created.id, memberId), 'approver')).toBe(memberId);
    // A second run finds the record pending.
    const again = await finishedRun(request, admin, await launched(request, admin, flow.id, { id: record.id }));
    expect(errorNameOf(again)).toBe('Approval.NotApplicable');
  });

  test('a pending request keeps its process and blocks its deletion', async ({ request }) => {
    const asMember = need(member, 'MEMBER_TOKEN is not set');
    const { target, record, made, memberId } = await memberApproves(request);
    const created = await submitted(request, admin, target, record.id);
    const edited = await update(request, admin, `/api/approval-processes/${made.id}`, 'approval-processes', made.id, {
      fieldUpdates: { ...STAGES, approve: [{ field: 'stage', value: 'Approved v2' }] },
    });
    expect(edited.status, show(edited)).toBe(200);
    expectError(await call(request, admin, 'DELETE', `/api/approval-processes/${made.id}`), 409, 'IN_USE');
    expect((await decide(request, asMember, (await pendingFor(request, created.id, memberId)).id, 'APPROVED')).status).toBe(200);
    expect(resourceOf(await getRecord(request, admin, target, record.id)).attributes.stage, 'the pinned version applied').toBe('Approved');
    const removed = await call(request, admin, 'DELETE', `/api/approval-processes/${made.id}`);
    expect(removed.status, show(removed)).toBe(204);
  });

  test("another tenant's record cannot be submitted", async ({ request }) => {
    const other = need(tenantB, 'TENANT_B_BASE_URL and TENANT_B_TOKEN are not set');
    const theirs = await scratchCollection(request, other, [{ name: 'title', type: 'STRING' }]);
    try {
      const record = await create(request, other, `/api/${theirs.name}`, theirs.name, { title: 'tenant B' });
      expect(record.status, show(record)).toBe(201);
      const ours = await scratch(request);
      await process(request, ours, { steps: [step('Review', [{ user: await emailOf(request, admin) }])] });
      expect((await submit(request, admin, ours, resourceOf(record).id)).status).toBe(404);
      expect((await submit(request, admin, theirs, resourceOf(record).id)).status).toBe(404);
    } finally {
      await dropScratch(request, other, theirs);
    }
  });

  test('MANAGE_APPROVALS says what it grants', async ({ request }) => {
    const listed = await call(request, admin, 'GET', '/api/permissions?filter[name][eq]=MANAGE_APPROVALS');
    expect(listed.status, show(listed)).toBe(200);
    const [permission] = resourcesOf(listed);
    expect(permission, show(listed)).toBeDefined();
    expect(String(permission.attributes.description)).toContain('Admin-grade');
    expect(permission.attributes.setupGrade).toBe(true);
  });
});
