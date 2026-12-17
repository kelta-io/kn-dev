/** P10.01 record transitions: firing, history and reads (specs/p10/01-lifecycles.md §2 R14-R29). */
import { expect, test } from '@playwright/test';
import { createUserCollection, deleteCollection, tenantA, uniqueName, type UserCollection } from '../support/collections';
import { postRecord } from '../support/records';
import { call, errorsOf, resourceOf, resourcesOf, type ApiResult } from '../support/tenancy';
import { forSlice } from '../support/slices';

type Request = Parameters<typeof createUserCollection>[0];
const ACCESS = { recordAccess: { canRead: true, canCreate: true, canEdit: true, canDelete: true } };
const STATES = ['draft', 'sent', 'accepted', 'void'];

function fire(request: Request, collection: string, id: string, transition: string, attributes: Record<string, unknown> = {}): Promise<ApiResult> {
  return call(request, tenantA, 'POST', '/api/record-transitions', {
    data: {
      type: 'record-transitions',
      attributes: { transition, ...attributes },
      relationships: { record: { data: { type: collection, id } } },
    },
  });
}

test.describe('P10.01 record transitions', forSlice('p10/01'), () => {
  let collection: UserCollection;
  let lifecycle: string;
  test.beforeEach(async ({ request }) => {
    collection = await createUserCollection(request, tenantA, [
      { name: 'title', type: 'STRING' },
      { name: 'amount', type: 'INTEGER' },
      { name: 'stage', type: 'PICKLIST', picklist: { values: STATES.map((value) => ({ value })), restricted: true } },
    ], { name: uniqueName('acc_p1001t') }, ACCESS);
    const made = await call(request, tenantA, 'POST', '/api/lifecycles', {
      data: {
        type: 'lifecycles',
        attributes: {
          name: uniqueName('lc'), collection: collection.name, field: 'stage', initialState: 'draft',
          states: [{ name: 'draft' }, { name: 'sent' }, { name: 'accepted', final: true }, { name: 'void', final: true }],
          transitions: [
            { name: 'send', from: ['draft'], to: 'sent', guard: 'amount > 0', guardMessage: 'The amount must be above zero' },
            { name: 'accept', from: ['sent'], to: 'accepted', reason: 'optional' },
            { name: 'withdraw', from: ['draft', 'sent'], to: 'void', reason: 'required' },
          ],
        },
      },
    });
    expect(made.status, JSON.stringify(made.body)).toBe(201);
    lifecycle = resourceOf(made).id;
  });
  test.afterEach(async ({ request }) => {
    if (lifecycle) await call(request, tenantA, 'DELETE', `/api/lifecycles/${lifecycle}`);
    if (collection) await deleteCollection(request, tenantA, collection);
  });

  test('a firing writes the record, its version and one transition record together', async ({ request }) => {
    const id = resourceOf(await postRecord(request, tenantA, collection.name, { title: 'q', amount: 5 })).id;
    const fired = await fire(request, collection.name, id, 'send');
    expect(fired.status, JSON.stringify(fired.body)).toBe(201);
    const row = resourceOf(fired);
    expect(row.type).toBe('record-transitions');
    expect(row.attributes).toMatchObject({ transition: 'send', fromState: 'draft', toState: 'sent' });
    const read = await call(request, tenantA, 'GET', `/api/${collection.name}/${id}`);
    expect(resourceOf(read).attributes.stage).toBe('sent');
  });

  test('a record in another state is 409 with the allowed list', async ({ request }) => {
    const id = resourceOf(await postRecord(request, tenantA, collection.name, { title: 'q', amount: 5 })).id;
    expect((await fire(request, collection.name, id, 'send')).status).toBe(201);
    const again = await fire(request, collection.name, id, 'send');
    expect(again.status).toBe(409);
    const [error] = errorsOf(again);
    expect(error?.code).toBe('TRANSITION_NOT_ALLOWED');
    expect(error?.meta).toMatchObject({ state: 'sent', allowedTransitions: ['accept', 'withdraw'] });
  });

  test('a guard, a required reason and an unknown transition are refused', async ({ request }) => {
    const id = resourceOf(await postRecord(request, tenantA, collection.name, { title: 'q', amount: 0 })).id;
    const guard = await fire(request, collection.name, id, 'send');
    expect(guard.status).toBe(422);
    expect(errorsOf(guard)[0]?.code).toBe('TRANSITION_GUARD_FAILED');
    expect(errorsOf(guard)[0]?.detail).toBe('The amount must be above zero');
    const reason = await fire(request, collection.name, id, 'withdraw');
    expect(reason.status).toBe(400);
    const unknown = await fire(request, collection.name, id, 'nope');
    expect(unknown.status).toBe(400);
    expect((await fire(request, collection.name, id, 'withdraw', { reason: 'late' })).status).toBe(201);
  });

  test('the stage history is append-only and follows the record', async ({ request }) => {
    const id = resourceOf(await postRecord(request, tenantA, collection.name, { title: 'q', amount: 5 })).id;
    const fired = resourceOf(await fire(request, collection.name, id, 'send'));
    const history = await call(request, tenantA, 'GET', `/api/record-transitions?filter[collection][eq]=${collection.name}&filter[record][eq]=${id}`);
    expect(history.status, JSON.stringify(history.body)).toBe(200);
    expect(resourcesOf(history).length).toBe(2);
    const patch = await call(request, tenantA, 'PATCH', `/api/record-transitions/${fired.id}`, {
      data: { type: 'record-transitions', id: fired.id, attributes: { reason: 'x' } },
    });
    expect(patch.status).toBe(403);
    expect((await call(request, tenantA, 'DELETE', `/api/record-transitions/${fired.id}`)).status).toBe(403);
  });
});
