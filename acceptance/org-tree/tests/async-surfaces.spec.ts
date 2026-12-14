/**
 * Bulk jobs, approvals and the caller's own async surfaces at a node
 * (kn-dev/specs/p9/06-async-and-module-surfaces.md R26–R34, R49, R66).
 *
 * The world is slice 03's (support/reach.ts): root → A → {A1, A2}, root → B, a person holding System
 * Administrator at A and A1 and signed in at each. Each binding is the same user, so owner scope
 * never decides: every refusal below is the tree's.
 */
import { expect, test } from '@playwright/test';

import {
  addStageField,
  assignmentsOfRequest,
  bulkResults,
  createProcess,
  csvFile,
  decide,
  deleteProcess,
  errorCodesOf,
  finishedBulk,
  postBulk,
  relatedId,
  show,
  submit,
} from '../support/async';
import { admin, call, checkHeadroom, expectError, expectStatus, resourceOf, resourcesOf } from '../support/org-tree';
import { buildWorld, recordAt, tearDown, type World } from '../support/reach';
import { issuer, oidcClient, SIGN_IN_WAIT } from '../support/sign-in';
import { forSlice } from '../support/slices';

test.describe('P9.06 bulk jobs, approvals and own surfaces at a node', forSlice('p9/06'), () => {
  test.describe.configure({ mode: 'serial' });
  test.skip(issuer === null || oidcClient === null, SIGN_IN_WAIT);

  let world: World | undefined;
  const ids: Record<string, string> = {};
  const processes: string[] = [];
  const w = (): World => world as World;

  test.beforeAll(async ({ playwright, request }) => {
    test.setTimeout(240_000);
    await checkHeadroom(request);
    world = await buildWorld(playwright, request, 'as');
    const { tree, nodeCol } = w();
    for (const [name, node] of [['at-a', tree.a], ['at-a1', tree.a1], ['at-a2', tree.a2]] as const) {
      ids[name] = await recordAt(request, nodeCol, name, node);
    }
  });

  test.afterAll(async ({ request }) => {
    for (const id of processes) await deleteProcess(request, id);
    await tearDown(request, world);
  });

  test("a bulk job at a node cannot touch a sibling's record", async ({ request }) => {
    // R30, R31: the job sits at A1; its batch runs at A1 as the person's A1 assignment, so A2's
    // record is not found and only A1's row is written
    const file = csvFile(`id,name\n${ids['at-a2']},changed-a2\n${ids['at-a1']},changed-a1\n`);
    const created = await postBulk(request, w().atA1, { operation: 'update', collection: w().nodeCol.name, file });
    expect(created.status, show(created)).toBe(201);
    const job = await finishedBulk(request, w().atA1, resourceOf(created).id);
    ids.jobAtA1 = job.id;
    expect(job.attributes.status, JSON.stringify(job.attributes)).toBe('COMPLETED');
    expect(relatedId(job, 'orgNode')).toBe(w().tree.a1);
    const results = await bulkResults(request, w().atA1, job.id);
    expect(results.map((r) => [r.attributes.row, r.attributes.outcome])).toEqual([
      [1, 'FAILED'],
      [2, 'SUCCEEDED'],
    ]);
    expect(errorCodesOf(results[0])).toContain('NOT_FOUND');
    const sibling = resourceOf(await call(request, admin, 'GET', `/api/${w().nodeCol.name}/${ids['at-a2']}`));
    expect(sibling.attributes.name, "A2's record is unchanged").toBe('at-a2');
  });

  test('bulk jobs are listed in reach', async ({ request }) => {
    // R30: a job at A is not seen from A1 (an ancestor's), while A sees A1's job (its subtree)
    const file = csvFile('name\nbulk-at-a\n');
    const created = await postBulk(request, w().atA, { operation: 'insert', collection: w().nodeCol.name, file });
    expect(created.status, show(created)).toBe(201);
    const atA = await finishedBulk(request, w().atA, resourceOf(created).id);
    const fromA1 = await call(request, w().atA1, 'GET', '/api/bulk-jobs?page[size]=200');
    expectStatus(fromA1, 200);
    const seenFromA1 = resourcesOf(fromA1).map((job) => job.id);
    expect(seenFromA1).toContain(ids.jobAtA1);
    expect(seenFromA1).not.toContain(atA.id);
    expectError(await call(request, w().atA1, 'GET', `/api/bulk-jobs/${atA.id}`), 404, 'NOT_FOUND');
    expectError(await call(request, w().atA1, 'GET', `/api/bulk-jobs/${atA.id}/results`), 404, 'NOT_FOUND');
    const fromA = await call(request, w().atA, 'GET', '/api/bulk-jobs?page[size]=200');
    expect(resourcesOf(fromA).map((job) => job.id)).toEqual(expect.arrayContaining([atA.id, ids.jobAtA1]));
  });

  test("an approval request sits at its record's node", async ({ request }) => {
    // R26, R28, R29: a request on A2's record sits at A2. The person approves through the A
    // assignment, which covers A2; bound at A1 (A2's sibling) the request and its assignment are
    // not found, and a decision from there is refused
    await addStageField(request, w().nodeCol);
    processes.push(await createProcess(request, w().nodeCol, w().person.email));
    const pending = await submit(request, w().nodeCol, ids['at-a2']);
    expect(relatedId(pending, 'orgNode')).toBe(w().tree.a2);
    const [assignment] = await assignmentsOfRequest(request, pending.id);
    expect(relatedId(assignment, 'orgNode')).toBe(w().tree.a2);
    expectError(await call(request, w().atA1, 'GET', `/api/approval-requests/${pending.id}`), 404, 'NOT_FOUND');
    expectError(await call(request, w().atA1, 'GET', `/api/approval-assignments/${assignment.id}`), 404, 'NOT_FOUND');
    expectError(await decide(request, w().atA1, assignment.id, 'APPROVED'), 404, 'NOT_FOUND');
    const listed = await call(request, w().atA1, 'GET', '/api/approval-assignments?page[size]=200');
    expectStatus(listed, 200);
    expect(resourcesOf(listed).map((row) => row.id)).not.toContain(assignment.id);
    const decided = await decide(request, w().atA, assignment.id, 'APPROVED');
    expect(decided.status, show(decided)).toBe(200);
    const record = resourceOf(await call(request, admin, 'GET', `/api/${w().nodeCol.name}/${ids['at-a2']}`));
    expect(record.attributes.stage).toBe('Approved');
    // an ancestor's request (A's record) is not seen from A1 either; the root sees it
    const atA = await submit(request, w().nodeCol, ids['at-a']);
    expect(relatedId(atA, 'orgNode')).toBe(w().tree.a);
    expectError(await call(request, w().atA1, 'GET', `/api/approval-requests/${atA.id}`), 404, 'NOT_FOUND');
    const [ancestorAssignment] = await assignmentsOfRequest(request, atA.id);
    expectError(await call(request, w().atA1, 'GET', `/api/approval-assignments/${ancestorAssignment.id}`), 404, 'NOT_FOUND');
    expectStatus(await decide(request, w().atA, ancestorAssignment.id, 'REJECTED'), 200);
  });

  test("a pending request's record cannot move", async ({ request }) => {
    // R27: whoever writes, a move of a record with a PENDING request is RECORD_LOCKED
    const pending = await submit(request, w().nodeCol, ids['at-a1']);
    const moved = await call(request, admin, 'PATCH', `/api/${w().nodeCol.name}/${ids['at-a1']}`, {
      data: { type: w().nodeCol.name, id: ids['at-a1'], attributes: {}, relationships: { orgNode: { data: { type: 'org-nodes', id: w().tree.a2 } } } },
    });
    expectError(moved, 409, 'RECORD_LOCKED');
    const recalled = await call(request, admin, 'PATCH', `/api/approval-requests/${pending.id}`, {
      data: { type: 'approval-requests', id: pending.id, attributes: { status: 'RECALLED' } },
    });
    expect(recalled.status, show(recalled)).toBe(200);
  });

  test('launchable flows, agent views and operation plans open as self', async ({ request }) => {
    // R33, R34, R66: the caller's own surfaces answer below the root
    for (const path of ['/api/launchable-flows', '/api/agent-views', '/api/operation-plans']) {
      expectStatus(await call(request, w().atA1, 'GET', path), 200);
    }
    // R33: below the root, only the caller's own plans drafted at this binding are listed, never
    // VIEW_SETUP's every plan of the tenant
    const plans = await call(request, w().atA1, 'GET', '/api/operation-plans?page[size]=200');
    for (const plan of resourcesOf(plans)) {
      expect(relatedId(plan, 'requestedBy'), `plan ${plan.id}`).toBe(w().person.id);
    }
  });

  test('module action calls stay root-only below the root', async ({ request }) => {
    // R49, §5 Q4: the module acts as its install principal, so these stay closed below the root
    expectError(await call(request, w().atA1, 'GET', '/api/module-actions'), 403, 'ORG_NODE_NOT_ENFORCED');
    const call_ = await call(request, w().atA1, 'POST', '/api/module-action-calls', { data: { type: 'module-action-calls', attributes: {} } });
    expectError(call_, 403, 'ORG_NODE_NOT_ENFORCED');
  });
});
