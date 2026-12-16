/**
 * P10.10 Part A: reach relations (spec: kn-dev/specs/p10/10-relationship-reach.md → R1-R3, R5).
 * Black-box through `/api/reach-relations` and `/api/approval-processes`; each case makes its own
 * scratch collections. Environment: support/api.ts.
 */
import { expect, test } from '@playwright/test';

import { admin, call, create, dropScratch, expectError, resourceOf, scratchCollection, show, uniqueName, type Scratch } from '../support/api';
import { postProcess, step } from '../support/approvals';
import { forSlice } from '../support/slices';

const RELATIONS = '/api/reach-relations';

type Api = Parameters<typeof call>[0];

function relation(api: Api, attributes: Record<string, unknown>) {
  return create(api, admin, RELATIONS, 'reach-relations', { name: uniqueName('acc-reach').replace(/_/g, '-'), ...attributes });
}

test.describe('P10.10 reach relations', forSlice('p10/10'), () => {
  const scratches: Scratch[] = [];
  test.afterEach(async ({ request: api }) => {
    for (const s of scratches.splice(0)) await dropScratch(api, admin, s);
  });

  test('a relation names a tenant collection with a user field and a subject field', async ({ request: api }) => {
    const subjects = await scratchCollection(api, admin, [{ name: 'title', type: 'STRING' }]);
    scratches.push(subjects);
    const lines = await scratchCollection(api, admin, [
      { name: 'who', type: 'LOOKUP', referenceTarget: 'users' },
      { name: 'subject', type: 'LOOKUP', referenceTarget: subjects.name },
      { name: 'note', type: 'STRING' },
    ]);
    scratches.push(lines);
    // The scratch collection is a node-scoped one: R2 wants every binding to read the same rows.
    expectError(
      await relation(api, { collection: lines.name, userField: 'who', subjectField: 'subject' }),
      400,
      'reachRelationScope',
      '/data/attributes/collection',
    );
    const patched = await call(api, admin, 'PATCH', `/api/collections/${lines.id}`, {
      data: { type: 'collections', id: lines.id, attributes: { treeScope: 'tenant' } },
    });
    expect([200, 204], show(patched)).toContain(patched.status);
    const made = await relation(api, { collection: lines.name, userField: 'who', subjectField: 'subject' });
    expect(made.status, show(made)).toBe(201);
    const id = resourceOf(made).id;
    // The two fields are distinct and the user field is a LOOKUP to users.
    expectError(await relation(api, { collection: lines.name, userField: 'subject', subjectField: 'subject' }), 400, 'reference');
    expectError(await relation(api, { collection: lines.name, userField: 'note', subjectField: 'subject' }), 400, 'reference', '/data/attributes/userField');
    // A process entry names the relation and a subject field of the right target (R3).
    const records = await scratchCollection(api, admin, [{ name: 'account', type: 'LOOKUP', referenceTarget: subjects.name }, { name: 'other', type: 'LOOKUP', referenceTarget: 'users' }]);
    scratches.push(records);
    const ok = await postProcess(api, records, { steps: [step('Review', [{ reach: resourceOf(made).attributes.name as string, subject: 'account' }])] });
    expect(ok.status, show(ok)).toBe(201);
    const bad = await postProcess(api, records, { steps: [step('Review', [{ reach: resourceOf(made).attributes.name as string, subject: 'other' }])] });
    expectError(bad, 400, 'reachSubjectMismatch');
    const missing = await postProcess(api, records, { steps: [step('Review', [{ reach: 'no-such-relation', subject: 'account' }])] });
    expectError(missing, 400, 'reference');
    await call(api, admin, 'DELETE', `/api/approval-processes/${resourceOf(ok).id}`);
    await call(api, admin, 'DELETE', `${RELATIONS}/${id}`);
  });
});
