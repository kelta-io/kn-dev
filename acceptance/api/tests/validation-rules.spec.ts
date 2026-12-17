/** P2.26 validation rule contract (specs/p2/26-validation-rules.md). */
import { expect, test } from '@playwright/test';
import { createUserCollection, definitionOf, deleteCollection, tenantA, uniqueName, type UserCollection } from '../support/collections';
import { readAttributes } from '../support/field-types';
import { createRecord, patchRecord, postRecord } from '../support/records';
import { call, errorsOf, isRecord, member, resourceOf, tenantB, type ApiResult, type Client } from '../support/tenancy';
import { forSlice } from '../support/slices';

type Request = Parameters<typeof createUserCollection>[0];
const ACCESS = { recordAccess: { canRead: true, canCreate: true, canEdit: true } };

function postRule(request: Request, client: Client, collection: UserCollection, attributes: Record<string, unknown>): Promise<ApiResult> {
  return call(request, client, 'POST', '/api/validation-rules', {
    data: { type: 'validation-rules', attributes,
      relationships: { collectionId: { data: { type: 'collections', id: collection.id } } } },
  });
}
async function addRule(request: Request, collection: UserCollection, attributes: Record<string, unknown>): Promise<string> {
  const reply = await postRule(request, tenantA, collection, attributes);
  expect(reply.status, JSON.stringify(reply.body)).toBe(201);
  return resourceOf(reply).id;
}
function refused(reply: ApiResult, code = 'VALIDATION_RULE_FAILED') {
  expect(reply.status, JSON.stringify(reply.body)).toBe(422);
  return errorsOf(reply).filter((e) => e.code === code);
}

test.describe('P2.26 validation rules', forSlice('p2/26'), () => {
  let collection: UserCollection;
  test.beforeEach(async ({ request }) => {
    collection = await createUserCollection(request, tenantA, [
      { name: 'amount', type: 'INTEGER' },
      { name: 'quantity', type: 'INTEGER' },
      { name: 'note', type: 'STRING', constraints: { maxLength: 5 } },
      { name: 'doubled', type: 'FORMULA', formula: { expression: 'amount * 2', returnType: 'NUMBER' } },
    ], { name: uniqueName('acc_p226') }, ACCESS);
  });
  test.afterEach(async ({ request }) => {
    if (collection) await deleteCollection(request, tenantA, collection);
  });

  test('a true rule refuses the write with its message', async ({ request }) => {
    await addRule(request, collection, { name: 'positive', errorConditionFormula: 'amount < 0', errorMessage: 'Amount cannot be negative', errorField: 'amount' });
    const [error] = refused(await postRecord(request, tenantA, collection.name, { amount: -1 }));
    expect(error).toMatchObject({ status: '422', detail: 'Amount cannot be negative', source: { pointer: '/data/attributes/amount' } });
    expect(error?.meta).toMatchObject({ rule: 'positive' });
    expect((await postRecord(request, tenantA, collection.name, { amount: 1 })).status).toBe(201);
  });

  test('every failing rule is reported, and a record-level rule points at _record', async ({ request }) => {
    await addRule(request, collection, { name: 'a-field', errorConditionFormula: 'amount < 0', errorMessage: 'First', errorField: 'amount' });
    await addRule(request, collection, { name: 'b-record', errorConditionFormula: 'quantity < 0', errorMessage: 'Second' });
    const errors = refused(await postRecord(request, tenantA, collection.name, { amount: -1, quantity: -1 }));
    expect(errors.map((e) => e.detail)).toEqual(['First', 'Second']);
    expect(errors[1]?.source).toMatchObject({ pointer: '/data/attributes/_record' });
  });

  test('a field error answers before any rule', async ({ request }) => {
    await addRule(request, collection, { name: 'always', errorConditionFormula: 'true', errorMessage: 'Never shown' });
    const reply = await postRecord(request, tenantA, collection.name, { note: 'too long for five' });
    expect(reply.status).toBe(400);
    expect(errorsOf(reply).some((e) => e.code === 'VALIDATION_RULE_FAILED')).toBe(false);
  });

  test('a rule that does not check is refused on save', async ({ request }) => {
    for (const [errorConditionFormula, diagnostic] of [['amount <', 'SYNTAX'], ['missing > 1', 'UNKNOWN_FIELD'], ['amount + 1', 'RETURN_TYPE']] as const) {
      const reply = await postRule(request, tenantA, collection, { name: uniqueName('bad'), errorConditionFormula, errorMessage: 'x' });
      expect(reply.status, errorConditionFormula).toBe(400);
      const [error] = errorsOf(reply);
      expect(error).toMatchObject({ code: 'FORMULA_INVALID', source: { pointer: '/data/attributes/errorConditionFormula' } });
      expect(JSON.stringify(error?.meta)).toContain(diagnostic);
    }
    const field = await postRule(request, tenantA, collection, { name: uniqueName('bad'), errorConditionFormula: 'true', errorMessage: 'x', errorField: 'missing' });
    expect(field.status).toBe(400);
  });

  test('a field a rule reads cannot be deleted', async ({ request }) => {
    await addRule(request, collection, { name: 'reader', errorConditionFormula: 'quantity < 0', errorMessage: 'x' });
    const id = collection.fieldIds.quantity;
    const reply = await call(request, tenantA, 'DELETE', `/api/fields/${id}`);
    expect(reply.status, JSON.stringify(reply.body)).toBe(409);
  });

  test('an update evaluates the merged record', async ({ request }) => {
    await addRule(request, collection, { name: 'total', errorConditionFormula: 'amount + quantity > 10', errorMessage: 'Too much' });
    const item = await createRecord(request, tenantA, collection.name, { amount: 6, quantity: 1 });
    refused(await patchRecord(request, tenantA, collection.name, item.id, { quantity: 5 }));
    expect((await readAttributes(request, tenantA, collection.name, item.id)).quantity).toBe(1);
  });

  test('a rule reads a formula field', async ({ request }) => {
    await addRule(request, collection, { name: 'computed', errorConditionFormula: 'doubled > 10', errorMessage: 'Too much' });
    refused(await postRecord(request, tenantA, collection.name, { amount: 6 }));
  });

  test('evaluateOn and active select the rules that run', async ({ request }) => {
    await addRule(request, collection, { name: 'create-only', errorConditionFormula: 'amount = 1', errorMessage: 'x', evaluateOn: 'CREATE' });
    await addRule(request, collection, { name: 'update-only', errorConditionFormula: 'amount = 2', errorMessage: 'x', evaluateOn: 'UPDATE' });
    const off = await addRule(request, collection, { name: 'off', errorConditionFormula: 'amount = 3', errorMessage: 'x', active: false });
    refused(await postRecord(request, tenantA, collection.name, { amount: 1 }));
    const item = await createRecord(request, tenantA, collection.name, { amount: 2 });
    expect((await patchRecord(request, tenantA, collection.name, item.id, { amount: 1 })).status).toBe(200);
    refused(await patchRecord(request, tenantA, collection.name, item.id, { amount: 2 }));
    expect((await patchRecord(request, tenantA, collection.name, item.id, { amount: 3 })).status).toBe(200);
    const on = await call(request, tenantA, 'PATCH', `/api/validation-rules/${off}`, { data: { type: 'validation-rules', id: off, attributes: { active: true } } });
    expect(on.status).toBe(200);
    refused(await patchRecord(request, tenantA, collection.name, item.id, { quantity: 1 }));
  });

  test('a warning stores the record and reports the rule', async ({ request }) => {
    await addRule(request, collection, { name: 'soft', errorConditionFormula: 'amount > 5', errorMessage: 'Unusually high', errorField: 'amount', severity: 'WARNING' });
    const reply = await postRecord(request, tenantA, collection.name, { amount: 6 });
    expect(reply.status).toBe(201);
    expect(isRecord(reply.body) ? reply.body.meta : null).toMatchObject({ validationWarnings: [{ rule: 'soft', message: 'Unusually high', field: 'amount' }] });
  });

  test('a rule that fails at run time refuses the write', async ({ request }) => {
    await addRule(request, collection, { name: 'ratio', errorConditionFormula: 'amount / quantity > 2', errorMessage: 'x' });
    const [error] = refused(await postRecord(request, tenantA, collection.name, { amount: 1, quantity: 0 }), 'VALIDATION_RULE_ERROR');
    expect(error?.meta).toMatchObject({ rule: 'ratio' });
    expect(JSON.stringify(error)).toContain('DIVISION_BY_ZERO');
  });

  test('a rule name is unique in its collection, and rules go with the collection', async ({ request }) => {
    const id = await addRule(request, collection, { name: 'once', errorConditionFormula: 'false', errorMessage: 'x' });
    expect((await postRule(request, tenantA, collection, { name: 'once', errorConditionFormula: 'false', errorMessage: 'x' })).status).toBe(409);
    await deleteCollection(request, tenantA, collection);
    expect((await call(request, tenantA, 'GET', `/api/validation-rules/${id}`)).status).toBe(404);
    collection = await createUserCollection(request, tenantA, [], { name: uniqueName('acc_p226') }, ACCESS);
  });

  test('rules of another tenant never apply', async ({ request }) => {
    expect(tenantB, 'selected milestone requires tenant B credentials').not.toBeNull();
    const name = uniqueName('acc_p226_shared');
    const here = await createUserCollection(request, tenantA, [{ name: 'amount', type: 'INTEGER' }], { name }, ACCESS);
    const there = await createUserCollection(request, tenantB!, [{ name: 'amount', type: 'INTEGER' }], { name }, ACCESS);
    try {
      await addRule(request, here, { name: 'block', errorConditionFormula: 'true', errorMessage: 'x' });
      expect((await postRecord(request, tenantB!, name, { amount: 1 })).status).toBe(201);
    } finally {
      await deleteCollection(request, tenantA, here);
      await deleteCollection(request, tenantB!, there);
    }
  });

  test('the definition lists client rules and hides rules over unreadable fields', async ({ request }) => {
    expect(member, 'selected milestone requires MEMBER_TOKEN').not.toBeNull();
    await addRule(request, collection, { name: 'shown', errorConditionFormula: 'amount < 0', errorMessage: 'x', enforceOnClient: true });
    await addRule(request, collection, { name: 'server', errorConditionFormula: 'amount > 99', errorMessage: 'x' });
    await addRule(request, collection, { name: 'off', errorConditionFormula: 'amount = 5', errorMessage: 'x', enforceOnClient: true, active: false });
    const definition = definitionOf(await call(request, tenantA, 'GET', `/api/collection-definitions/${collection.name}`));
    expect(definition.validationRules).toEqual([expect.objectContaining({ name: 'shown', errorConditionFormula: 'amount < 0' })]);
    expect(typeof definition.formulaTimeZone).toBe('string');
    expect((await call(request, member!, 'GET', '/api/validation-rules')).status).toBe(403);
  });

  test('PRIORVALUE and ISCHANGED', forSlice('p2/47'), async ({ request }) => {
    await addRule(request, collection, { name: 'never-down', errorConditionFormula: 'amount < PRIORVALUE(amount)', errorMessage: 'Amount only grows', errorField: 'amount' });
    await addRule(request, collection, { name: 'frozen-note', errorConditionFormula: 'ISCHANGED(note) && NOT(ISBLANK(PRIORVALUE(note)))', errorMessage: 'A note is written once' });
    // A create has no stored record: the prior value is blank and ISCHANGED is true for a value.
    const item = await createRecord(request, tenantA, collection.name, { amount: 5, note: 'a' });
    refused(await patchRecord(request, tenantA, collection.name, item.id, { amount: 4 }));
    expect((await patchRecord(request, tenantA, collection.name, item.id, { amount: 6 })).status).toBe(200);
    refused(await patchRecord(request, tenantA, collection.name, item.id, { note: 'b' }));
    // The same value again is no change.
    expect((await patchRecord(request, tenantA, collection.name, item.id, { note: 'a' })).status).toBe(200);
    // Only a validation rule's formula takes them (spec p2/47 R16).
    const field = await call(request, tenantA, 'POST', '/api/formula-checks', {
      data: { type: 'formula-checks', attributes: { expression: 'ISCHANGED(amount)', returnType: 'BOOLEAN' },
        relationships: { collectionId: { data: { type: 'collections', id: collection.id } } } },
    });
    expect(field.status, JSON.stringify(field.body)).toBe(201);
    expect(JSON.stringify(field.body)).toContain('PRIOR_VALUE_UNAVAILABLE');
  });

  test('a collection cannot pass its rule limit', async ({ request }) => {
    const setting = 'metadata.validation-rules.max-per-collection';
    const created = await call(request, tenantA, 'POST', '/api/admin/setting-values', {
      data: { type: 'setting-values', attributes: { key: setting, scope: 'tenant', value: 1 } },
    });
    expect(created.status, JSON.stringify(created.body)).toBe(201);
    try {
      await addRule(request, collection, { name: 'first', errorConditionFormula: 'false', errorMessage: 'x' });
      const reply = await postRule(request, tenantA, collection, { name: 'second', errorConditionFormula: 'false', errorMessage: 'x' });
      expect(reply.status).toBe(409);
      expect(errorsOf(reply)[0]?.code).toBe('VALIDATION_RULE_LIMIT');
    } finally {
      await call(request, tenantA, 'DELETE', `/api/admin/setting-values/${resourceOf(created).id}`);
    }
  });
});
