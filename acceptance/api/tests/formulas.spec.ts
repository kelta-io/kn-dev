/** P2.16 extraction: computed-field/check API contract. Not a deployed pass. */
import { expect, test } from '@playwright/test';
import { createUserCollection, deleteCollection, postField, tenantA, uniqueName, type UserCollection } from '../support/collections';
import { readAttributes } from '../support/field-types';
import { createRecord, patchRecord, postRecord } from '../support/records';
import { call, errorsOf, resourceOf, resourcesOf, member, tenantB, type ApiResult } from '../support/tenancy';
import { forSlice } from '../support/slices';

type Request = Parameters<typeof createUserCollection>[0];
function error(reply: ApiResult, code: string, pointer?: string) {
  expect(reply.status, JSON.stringify(reply.body)).toBe(400);
  expect(errorsOf(reply)).toEqual(expect.arrayContaining([expect.objectContaining({ code,
    ...(pointer ? { source: expect.objectContaining({ pointer }) } : {}),
  })]));
}

test.describe('P2.16 formulas', forSlice('p2/16'), () => {
  let collection: UserCollection;
  test.beforeEach(async ({ request }) => {
    collection = await createUserCollection(request, tenantA, [
      { name: 'quantity', type: 'INTEGER' },
      { name: 'notes', type: 'STRING' },
      { name: 'double_value', type: 'FORMULA', formula: { expression: 'quantity * 2', returnType: 'NUMBER' }, fieldOrder: 90 },
      { name: 'summary', type: 'FORMULA', formula: { expression: "TEXT(double_value) + ' units'", returnType: 'TEXT' }, fieldOrder: 1 },
    ], { name: uniqueName('acc_p216') }, {recordAccess: {canRead: true, canCreate: true, canEdit: true}});
  });
  test.afterEach(async ({ request }) => {
    if (collection) await deleteCollection(request, tenantA, collection);
  });
  async function patchFormula(request: Request, name: string, formula: Record<string, unknown>) {
    const id = collection.fieldIds[name];
    return call(request, tenantA, 'PATCH', `/api/fields/${id}`, {
      data: { type: 'fields', id, attributes: { formula } },
    });
  }
  async function check(request: Request, expression: string, returnType = 'NUMBER', values?: Record<string, unknown>) {
    const reply = await call(request, tenantA, 'POST', '/api/formula-checks', {
      data: { type: 'formula-checks', attributes: { expression, returnType, ...(values ? { values } : {}) },
        relationships: { collectionId: { data: { type: 'collections', id: collection.id } } } },
    });
    expect(reply.status, JSON.stringify(reply.body)).toBe(201);
    expect(reply.headers['cache-control']).toContain('no-store');
    return resourceOf(reply).attributes;
  }
  test('computed values and dependency order survive source PATCH', async ({ request }) => {
    const item = await createRecord(request, tenantA, collection.name, { quantity: 3 });
    expect(await readAttributes(request, tenantA, collection.name, item.id)).toMatchObject({ double_value: 6, summary: '6 units' });
    const patched = await patchRecord(request, tenantA, collection.name, item.id, { quantity: 5 });
    expect(patched.status).toBe(200);
    expect(resourceOf(patched).attributes).toMatchObject({ double_value: 10, summary: '10 units' });
    expect(await readAttributes(request, tenantA, collection.name, item.id)).toMatchObject({ quantity: 5, double_value: 10, summary: '10 units' });
  });
  test('caller cannot inject computed values', async ({ request }) => {
    error(await postRecord(request, tenantA, collection.name, { quantity: 3, double_value: 999 }), 'computed', '/data/attributes/double_value');
    const item = await createRecord(request, tenantA, collection.name, { quantity: 3 });
    error(await patchRecord(request, tenantA, collection.name, item.id, { quantity: 4, double_value: 8 }), 'computed', '/data/attributes/double_value');
    expect((await readAttributes(request, tenantA, collection.name, item.id)).quantity).toBe(3);
  });
  test('sparse formula reads resolve omitted dependencies', async ({ request }) => {
    const item = await createRecord(request, tenantA, collection.name, { quantity: 7 });
    const reply = await call(request, tenantA, 'GET', `/api/${collection.name}/${item.id}?fields[${collection.name}]=summary`);
    expect(reply.status).toBe(200);
    expect(resourceOf(reply).attributes).toEqual({ summary: '14 units' });
    const listed = await call(request, tenantA, 'GET', `/api/${collection.name}?fields[${collection.name}]=summary`);
    expect(resourcesOf(listed).map((record) => record.attributes)).toEqual([{ summary: '14 units' }]);
  });
  test('invalid references types and cycles fail before mutation', async ({ request }) => {
    for (const expression of ['missing_field * 2', 'NOT(', "UPPER(quantity) * TRUE", 'summary + 1']) {
      error(await patchFormula(request, 'double_value', { expression, returnType: 'NUMBER' }), 'FORMULA_INVALID', '/data/attributes/formula');
    }
    const invalid = await postField(request, tenantA, collection.id, {
      name: 'invalid_boolean', type: 'FORMULA', formula: { expression: 'quantity * 2', returnType: 'BOOLEAN' },
    });
    error(invalid, 'FORMULA_INVALID', '/data/attributes/formula');
    const field = await call(request, tenantA, 'GET', `/api/fields/${collection.fieldIds.double_value}`);
    expect(resourceOf(field).attributes.formula).toMatchObject({ expression: 'quantity * 2', returnType: 'NUMBER' });
  });
  test('immutable return type and rejected formula queries', async ({ request }) => {
    error(await patchFormula(request, 'double_value', { expression: 'TEXT(quantity)', returnType: 'TEXT' }), 'FORMULA_RETURN_TYPE_IMMUTABLE');
    for (const query of ['filter[double_value][eq]=2', 'sort=double_value']) {
      const reply = await call(request, tenantA, 'GET', `/api/${collection.name}?${query}`);
      error(reply, 'INVALID_QUERY');
      expect(errorsOf(reply).some((entry) => entry.source !== undefined && 'parameter' in entry.source)).toBe(true);
    }
  });
  test('runtime error is typed null with per-resource diagnostics', async ({ request }) => {
    expect((await patchFormula(request, 'double_value', { expression: '10 / quantity', returnType: 'NUMBER' })).status).toBe(200);
    const item = await createRecord(request, tenantA, collection.name, { quantity: 0 });
    const reply = await call(request, tenantA, 'GET', `/api/${collection.name}/${item.id}`);
    expect(reply.status).toBe(200);
    expect(resourceOf(reply).attributes).toMatchObject({ quantity: 0, double_value: null, summary: null });
    expect(reply.body.errors).toBeUndefined();
    expect(reply.body.data).toMatchObject({ meta: { formulaErrors: {
      double_value: { code: 'DIVISION_BY_ZERO' }, summary: { code: 'DEPENDENCY_ERROR' },
    } } });
    expect((await patchRecord(request, tenantA, collection.name, item.id, { quantity: 2 })).status).toBe(200);
    const fixed = await call(request, tenantA, 'GET', `/api/${collection.name}/${item.id}`);
    expect(resourceOf(fixed).attributes).toMatchObject({ double_value: 5, summary: '5 units' });
    expect(JSON.stringify(fixed.body)).not.toContain('DIVISION_BY_ZERO');
  });
  test('lazy guards and decimal values match native language contract', async ({ request }) => {
    const vectors = [
      { expression: 'IF(quantity = 0, 0, 10 / quantity)', returnType: 'NUMBER', value: 0 },
      { expression: '0.1 + 0.2 = 0.3', returnType: 'BOOLEAN', value: true },
      { expression: 'ROUND(1.005, 2)', returnType: 'NUMBER', value: 1.01 },
      { expression: 'TEXT(2 + 3)', returnType: 'TEXT', value: '5' },
      { expression: "LEN('😀')", returnType: 'NUMBER', value: 2 },
      { expression: '1234567890123456.12', returnType: 'NUMBER', value: '1234567890123456.12' },
    ];
    for (const vector of vectors) {
      const checked = await check(request, vector.expression, vector.returnType, { quantity: 0 });
      expect(checked.valid, vector.expression).toBe(true);
      expect(checked.preview, vector.expression).toMatchObject({ value: vector.value });
    }
  });
  test('editor checks return structured diagnostics and environment', async ({ request }) => {
    for (const [expression, code] of [['BOGUS(1)', 'UNKNOWN_FUNCTION'], ['unknown_name + 1', 'UNKNOWN_FIELD'], ['IF(quantity)', 'ARITY']]) {
      const checked = await check(request, expression);
      expect(checked.valid).toBe(false);
      expect(checked.diagnostics).toEqual(expect.arrayContaining([expect.objectContaining({ code })]));
    }
    const valid = await check(request, 'quantity + quantity', 'NUMBER', { quantity: 3 });
    expect(valid).toMatchObject({ valid: true, inferredType: 'NUMBER', fieldRefs: ['quantity'], preview: { value: 6 } });
    expect(valid.environment).toMatchObject({ tz: expect.any(String), now: expect.any(String) });
    expect(valid.engineVersion).toEqual(expect.any(String));
    expect(valid.tzdbVersion).toEqual(expect.any(String));
    expect(valid.limits).toMatchObject({ maxExpressionBytes: expect.any(Number), maxNesting: expect.any(Number) });
    const maxNesting = (valid.limits as { maxNesting: number }).maxNesting;
    const bounded = await check(request, '('.repeat(maxNesting + 1) + '1' + ')'.repeat(maxNesting + 1));
    expect(bounded.valid).toBe(false);
    expect(bounded.diagnostics).toEqual(expect.arrayContaining([expect.objectContaining({ code: 'LIMIT' })]));
    const clock = await check(request, "TEXT(NOW()) + '|' + TEXT(NOW())", 'TEXT', {});
    const instant = (clock.environment as { now: string }).now;
    expect(clock.preview).toMatchObject({ value: `${instant}|${instant}` });
    expect((await call(request, tenantA, 'GET', '/api/formula-checks')).status).toBe(404);
  });
  test('metadata expression edits affect existing records', async ({ request }) => {
    const item = await createRecord(request, tenantA, collection.name, { quantity: 3 });
    expect((await patchFormula(request, 'double_value', { expression: 'quantity * 3', returnType: 'NUMBER' })).status).toBe(200);
    for (let n = 0; n < 8; n++) {
      expect(await readAttributes(request, tenantA, collection.name, item.id)).toMatchObject({ quantity: 3, double_value: 9, summary: '9 units' });
    }
  });
  test('check endpoint enforces tenant and setup permission', async ({ request }) => {
    expect(member, 'selected milestone requires MEMBER_TOKEN').not.toBeNull();
    expect(tenantB, 'selected milestone requires tenant B credentials').not.toBeNull();
    const body = { data: { type: 'formula-checks', attributes: { expression: 'quantity * 2', returnType: 'NUMBER' },
      relationships: { collectionId: { data: { type: 'collections', id: collection.id } } } } };
    expect((await call(request, member!, 'POST', '/api/formula-checks', body)).status).toBe(403);
    expect((await call(request, tenantB!, 'POST', '/api/formula-checks', body)).status).toBe(404);
  });
});
