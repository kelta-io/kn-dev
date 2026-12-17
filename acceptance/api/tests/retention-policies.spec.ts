/** P10.08 retention policies (specs/p10/08-erasure-retention-legal-hold.md R5-R10). */
import { expect, test } from '@playwright/test';
import { createUserCollection, deleteCollection, tenantA, uniqueName, type UserCollection } from '../support/collections';
import { call, errorsOf, resourceOf } from '../support/tenancy';
import { forSlice } from '../support/slices';

const ACCESS = { recordAccess: { canRead: true, canCreate: true, canEdit: true, canDelete: true } };

test.describe('P10.08 retention policies', forSlice('p10/08'), () => {
  let collection: UserCollection;
  test.beforeEach(async ({ request }) => {
    collection = await createUserCollection(request, tenantA, [{ name: 'closedOn', type: 'DATE' }], { name: uniqueName('acc_p1008r') }, ACCESS);
  });
  test.afterEach(async ({ request }) => {
    if (collection) await deleteCollection(request, tenantA, collection);
  });

  const post = (request: Parameters<typeof call>[0], attributes: Record<string, unknown>) =>
    call(request, tenantA, 'POST', '/api/retention-policies', {
      data: { type: 'retention-policies', attributes,
        relationships: { collectionId: { data: { type: 'collections', id: collection.id } } } },
    });

  test('a policy is inert until activated and its basis must be a date field (R5)', async ({ request }) => {
    const created = await post(request, { name: 'old', basisField: 'closedOn', retainDays: 365, action: 'anonymize' });
    expect(created.status, JSON.stringify(created.body)).toBe(201);
    expect(resourceOf(created).attributes).toMatchObject({ active: false, attachments: 'delete' });
    const bad = await post(request, { name: 'bad', basisField: 'nope', retainDays: 365, action: 'delete' });
    expect(bad.status, JSON.stringify(bad.body)).toBe(400);
    expect(errorsOf(bad)[0]?.source?.pointer).toContain('basisField');
  });
});
