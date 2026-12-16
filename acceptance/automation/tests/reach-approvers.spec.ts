/**
 * P10.10 Part A: the `{reach, subject}` approver entry (spec: kn-dev/specs/p10/10-relationship-reach.md
 * R4, R6-R9, D5). The resolution (distinct users, `activeWhen`, the row cap, extras counting for
 * approvals only) is proven by core-approvals' and core-org-tree's tests with a database; this
 * case drives the approver through the API: a relation resolving to nobody is APPROVER_UNAVAILABLE.
 */
import { expect, test } from '@playwright/test';

import { admin, call, create, dropScratch, expectError, resourceOf, scratchCollection, show, uniqueName, type Scratch } from '../support/api';
import { postProcess, postRecord, step, submit } from '../support/approvals';
import { forSlice } from '../support/slices';

test.describe('P10.10 reach approvers', forSlice('p10/10'), () => {
  const scratches: Scratch[] = [];
  test.afterEach(async ({ request }) => {
    for (const s of scratches.splice(0)) await dropScratch(request, admin, s);
  });

  test('a step whose relation names nobody has no available approver', async ({ request }) => {
    const subjects = await scratchCollection(request, admin, [{ name: 'title', type: 'STRING' }]);
    const lines = await scratchCollection(request, admin, [
      { name: 'who', type: 'LOOKUP', referenceTarget: 'users' },
      { name: 'subject', type: 'LOOKUP', referenceTarget: subjects.name },
    ]);
    const records = await scratchCollection(request, admin, [
      { name: 'title', type: 'STRING' },
      { name: 'stage', type: 'STRING', systemMaintained: true },
      { name: 'account', type: 'LOOKUP', referenceTarget: subjects.name },
    ]);
    scratches.push(records, lines, subjects);
    const patched = await call(request, admin, 'PATCH', `/api/collections/${lines.id}`, {
      data: { type: 'collections', id: lines.id, attributes: { treeScope: 'tenant' } },
    });
    expect([200, 204], show(patched)).toContain(patched.status);
    const name = uniqueName('acc-reach').replace(/_/g, '-');
    const made = await create(request, admin, '/api/reach-relations', 'reach-relations', {
      name,
      collection: lines.name,
      userField: 'who',
      subjectField: 'subject',
    });
    expect(made.status, show(made)).toBe(201);
    const process = await postProcess(request, records, { steps: [step('Review', [{ reach: name, subject: 'account' }])] });
    expect(process.status, show(process)).toBe(201);
    const account = await create(request, admin, `/api/${subjects.name}`, subjects.name, { title: 'Acme' });
    expect(account.status, show(account)).toBe(201);
    const record = await postRecord(request, admin, records, { title: 'Order' }, { account: { data: { type: subjects.name, id: resourceOf(account).id } } });
    expectError(await submit(request, admin, records, record.id), 409, 'APPROVER_UNAVAILABLE');
    await call(request, admin, 'DELETE', `/api/approval-processes/${resourceOf(process).id}`);
    await call(request, admin, 'DELETE', `/api/reach-relations/${resourceOf(made).id}`);
  });
});
