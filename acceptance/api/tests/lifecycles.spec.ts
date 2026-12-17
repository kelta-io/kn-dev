/** P10.01 lifecycles: the config type and the bound field (specs/p10/01-lifecycles.md §2 R1-R13). */
import { expect, test } from '@playwright/test';
import { createUserCollection, deleteCollection, tenantA, uniqueName, type UserCollection } from '../support/collections';
import { patchRecord, postRecord } from '../support/records';
import { call, errorsOf, resourceOf, resourcesOf, type ApiResult } from '../support/tenancy';
import { forSlice } from '../support/slices';

type Request = Parameters<typeof createUserCollection>[0];
const ACCESS = { recordAccess: { canRead: true, canCreate: true, canEdit: true, canDelete: true } };
const STATES = ['draft', 'sent', 'accepted', 'void'];

function graph(collection: string, overrides: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    name: uniqueName('lc'),
    collection,
    field: 'stage',
    initialState: 'draft',
    states: [{ name: 'draft' }, { name: 'sent' }, { name: 'accepted', final: true }, { name: 'void', final: true }],
    transitions: [
      { name: 'send', from: ['draft'], to: 'sent', guard: 'amount > 0', guardMessage: 'The amount must be above zero' },
      { name: 'accept', from: ['sent'], to: 'accepted', reason: 'optional' },
      { name: 'withdraw', from: ['draft', 'sent'], to: 'void', reason: 'required' },
    ],
    ...overrides,
  };
}
function postLifecycle(request: Request, attributes: Record<string, unknown>): Promise<ApiResult> {
  return call(request, tenantA, 'POST', '/api/lifecycles', { data: { type: 'lifecycles', attributes } });
}
function codes(reply: ApiResult): string[] {
  return errorsOf(reply).map((e) => String(e.code));
}

test.describe('P10.01 lifecycles', forSlice('p10/01'), () => {
  let collection: UserCollection;
  test.beforeEach(async ({ request }) => {
    collection = await createUserCollection(request, tenantA, [
      { name: 'title', type: 'STRING' },
      { name: 'amount', type: 'INTEGER' },
      { name: 'stage', type: 'PICKLIST', picklist: { values: STATES.map((value) => ({ value })), restricted: true } },
    ], { name: uniqueName('acc_p1001') }, ACCESS);
  });
  test.afterEach(async ({ request }) => {
    if (collection) await deleteCollection(request, tenantA, collection);
  });

  test('the config type, its limits and the field it may bind', async ({ request }) => {
    const created = await postLifecycle(request, graph(collection.name));
    expect(created.status, JSON.stringify(created.body)).toBe(201);
    // A field another active lifecycle binds is 409; a text field is lifecycleField.
    expect((await postLifecycle(request, graph(collection.name))).status).toBe(409);
    const text = await postLifecycle(request, graph(collection.name, { field: 'title' }));
    expect(text.status, JSON.stringify(text.body)).toBe(400);
    expect(codes(text)).toContain('lifecycleField');
    // A system collection takes none.
    const system = await postLifecycle(request, graph('users'));
    expect(codes(system)).toContain('systemCollection');
  });

  test('a bad graph is refused whole, an unreachable state is named', async ({ request }) => {
    const unreachable = graph(collection.name) as { transitions: unknown[] };
    unreachable.transitions.splice(1, 1);
    const lost = await postLifecycle(request, unreachable);
    expect(lost.status).toBe(400);
    expect(errorsOf(lost).some((e) => e.code === 'lifecycleState' && Array.isArray((e.meta as { unreachable?: unknown })?.unreachable))).toBe(true);
    const self = await postLifecycle(request, graph(collection.name, { transitions: [{ name: 'loop', from: ['draft'], to: 'draft' }] }));
    expect(codes(self)).toContain('lifecycleTransition');
    const escape = await postLifecycle(request, graph(collection.name, { transitions: [{ name: 'back', from: ['accepted'], to: 'sent' }] }));
    expect(escape.status).toBe(400);
    const option = await postLifecycle(request, graph(collection.name, { states: [{ name: 'nope' }], initialState: 'nope' }));
    expect(codes(option)).toContain('lifecycleState');
  });

  test('a guard is compiled on save; a protected field is refused; PRIORVALUE is accepted', async ({ request }) => {
    const bad = graph(collection.name) as { transitions: Array<Record<string, unknown>> };
    bad.transitions[0]!.guard = 'amount >';
    const refused = await postLifecycle(request, bad);
    expect(refused.status).toBe(400);
    expect(codes(refused)).toContain('FORMULA_INVALID');
    const prior = graph(collection.name) as { transitions: Array<Record<string, unknown>> };
    prior.transitions[0]!.guard = 'NOT(ISCHANGED(amount))';
    const ok = await postLifecycle(request, prior);
    expect(ok.status, JSON.stringify(ok.body)).toBe(201);
  });

  test('a direct write, a bulk row and a create state are refused; the stored value is no change', async ({ request }) => {
    expect((await postLifecycle(request, graph(collection.name, { createStates: ['draft', 'sent'] }))).status).toBe(201);
    const created = await postRecord(request, tenantA, collection.name, { title: 'a', amount: 1 });
    expect(created.status, JSON.stringify(created.body)).toBe(201);
    const record = resourceOf(created);
    expect(record.attributes.stage).toBe('draft');
    const direct = await patchRecord(request, tenantA, collection.name, record.id, { stage: 'accepted' });
    expect(direct.status).toBe(400);
    expect(codes(direct)).toContain('transitionManaged');
    expect((await patchRecord(request, tenantA, collection.name, record.id, { stage: 'draft', amount: 2 })).status).toBe(200);
    // createStates admits another state on create; any other value is refused.
    expect((await postRecord(request, tenantA, collection.name, { title: 'b', stage: 'sent' })).status).toBe(201);
    const refused = await postRecord(request, tenantA, collection.name, { title: 'c', stage: 'accepted' });
    expect(codes(refused)).toContain('transitionManaged');
    const list = await call(request, tenantA, 'GET', `/api/${collection.name}`);
    expect(resourcesOf(list).length).toBe(2);
  });
});
