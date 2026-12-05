/**
 * P8.13 conditional fields (specs/p8/13-conditional-fields.md). Runs on Kelta Next only; every
 * case waits for the slice (`forSlice('p8/13')`).
 *
 * Fixture (per case): `<p>` with `country` STRING, `employmentType` STRING, `ssn` STRING required
 * when `country = 'US'`, `nhsNumber` STRING when `country = 'GB'`, `note` STRING. The protected
 * and security cases build their own collections.
 */
import { expect, test } from '@playwright/test';
import { createUserCollection, definitionOf, deleteCollection, postField, tenantA, uniqueName, type UserCollection } from '../support/collections';
import { readAttributes } from '../support/field-types';
import { createRecord, patchRecord, postRecord } from '../support/records';
import { call, errorsOf, identityOf, member, resourceOf, type ApiResult } from '../support/tenancy';
import { forSlice } from '../support/slices';

type Request = Parameters<typeof createUserCollection>[0];
const ACCESS = { recordAccess: { canRead: true, canCreate: true, canEdit: true } };
const SSN = '123-45-6789';
const NHS = '9434765919';

/** The employee fields of the slice's example (spec §1), as data. */
function employeeFields(extra: Record<string, Record<string, unknown>> = {}) {
  return [
    { name: 'country', type: 'STRING' },
    { name: 'employmentType', type: 'STRING' },
    { name: 'ssn', type: 'STRING', required: true, applicableWhen: "country = 'US'", ...extra.ssn },
    { name: 'nhsNumber', type: 'STRING', applicableWhen: "country = 'GB'", ...extra.nhsNumber },
    { name: 'note', type: 'STRING' },
  ];
}

function refused(reply: ApiResult, code: string, field: string, status = 400) {
  expect(reply.status, JSON.stringify(reply.body)).toBe(status);
  expect(errorsOf(reply)).toEqual(expect.arrayContaining([expect.objectContaining({
    code, source: expect.objectContaining({ pointer: `/data/attributes/${field}` }),
  })]));
}

function patchField(request: Request, collection: UserCollection, name: string, attributes: Record<string, unknown>): Promise<ApiResult> {
  const id = collection.fieldIds[name];
  return call(request, tenantA, 'PATCH', `/api/fields/${id}`, { data: { type: 'fields', id, attributes } });
}

test.describe('P8.13 conditional fields', forSlice('p8/13'), () => {
  let collection: UserCollection;
  test.beforeEach(async ({ request }) => {
    collection = await createUserCollection(request, tenantA, employeeFields(), { name: uniqueName('acc_p813') }, ACCESS);
  });
  test.afterEach(async ({ request }) => {
    if (collection) await deleteCollection(request, tenantA, collection);
  });

  test('a required field that applies must be given', async ({ request }) => {
    // R8
    refused(await postRecord(request, tenantA, collection.name, { country: 'US' }), 'nullable', 'ssn');
    expect((await postRecord(request, tenantA, collection.name, { country: 'US', ssn: SSN })).status).toBe(201);
    // Neither condition holds: nothing is required and nothing is asked for.
    expect((await postRecord(request, tenantA, collection.name, { country: 'FR' })).status).toBe(201);
    expect((await postRecord(request, tenantA, collection.name, {})).status).toBe(201);
  });

  test('a field that does not apply refuses a value', async ({ request }) => {
    // R7, R10
    const reply = await postRecord(request, tenantA, collection.name, { country: 'GB', ssn: SSN, nhsNumber: NHS });
    refused(reply, 'notApplicable', 'ssn');
    expect(errorsOf(reply).find((e) => e.code === 'notApplicable')?.detail).toBe('Field does not apply to this record');
    expect(errorsOf(reply).some((e) => e.source?.pointer === '/data/attributes/nhsNumber')).toBe(false);
    refused(await postRecord(request, tenantA, collection.name, { nhsNumber: NHS }), 'notApplicable', 'nhsNumber');
    // An explicit null is empty.
    expect((await postRecord(request, tenantA, collection.name, { country: 'GB', ssn: null, nhsNumber: NHS })).status).toBe(201);
  });

  test('changing the controller refuses a stale value unless it is cleared', async ({ request }) => {
    // R7, Q1
    const item = await createRecord(request, tenantA, collection.name, { country: 'US', ssn: SSN });
    refused(await patchRecord(request, tenantA, collection.name, item.id, { country: 'GB' }), 'notApplicable', 'ssn');
    expect(await readAttributes(request, tenantA, collection.name, item.id)).toMatchObject({ country: 'US', ssn: SSN });
    expect((await patchRecord(request, tenantA, collection.name, item.id, { country: 'GB', ssn: null, nhsNumber: NHS })).status).toBe(200);
    expect(await readAttributes(request, tenantA, collection.name, item.id)).toMatchObject({ country: 'GB', ssn: null, nhsNumber: NHS });
  });

  test('switching into a condition asks for the field in the same write', async ({ request }) => {
    // R8 on the merged record (C5)
    const item = await createRecord(request, tenantA, collection.name, { country: 'FR' });
    refused(await patchRecord(request, tenantA, collection.name, item.id, { country: 'US' }), 'nullable', 'ssn');
    expect((await patchRecord(request, tenantA, collection.name, item.id, { country: 'US', ssn: SSN })).status).toBe(200);
    // Clearing a required field that applies is refused too.
    refused(await patchRecord(request, tenantA, collection.name, item.id, { ssn: null }), 'nullable', 'ssn');
  });

  test('a record from before the condition takes unrelated edits', async ({ request }) => {
    // R9, Q2
    const before = await createUserCollection(request, tenantA, [
      { name: 'country', type: 'STRING' },
      { name: 'nhsNumber', type: 'STRING' },
      { name: 'note', type: 'STRING' },
    ], { name: uniqueName('acc_p813_old') }, ACCESS);
    try {
      const item = await createRecord(request, tenantA, before.name, { country: 'US', nhsNumber: NHS });
      expect((await patchField(request, before, 'nhsNumber', { applicableWhen: "country = 'GB'" })).status).toBe(200);
      expect((await patchRecord(request, tenantA, before.name, item.id, { note: 'unrelated' })).status).toBe(200);
      expect(await readAttributes(request, tenantA, before.name, item.id)).toMatchObject({ nhsNumber: NHS, note: 'unrelated' });
      refused(await patchRecord(request, tenantA, before.name, item.id, { country: 'FR' }), 'notApplicable', 'nhsNumber');
      refused(await patchRecord(request, tenantA, before.name, item.id, { nhsNumber: '1111111111' }), 'notApplicable', 'nhsNumber');
    } finally {
      await deleteCollection(request, tenantA, before);
    }
  });

  test('a condition may combine fields', async ({ request }) => {
    // C3
    expect((await patchField(request, collection, 'nhsNumber', { applicableWhen: "country = 'GB' && employmentType = 'FULL_TIME'" })).status).toBe(200);
    refused(await postRecord(request, tenantA, collection.name, { country: 'GB', employmentType: 'CONTRACT', nhsNumber: NHS }), 'notApplicable', 'nhsNumber');
    expect((await postRecord(request, tenantA, collection.name, { country: 'GB', employmentType: 'FULL_TIME', nhsNumber: NHS })).status).toBe(201);
  });

  test('a condition that does not check is refused on save', async ({ request }) => {
    // R1
    for (const [applicableWhen, diagnostic] of [["country = 'US' &&", 'SYNTAX'], ['missing = 1', 'UNKNOWN_FIELD'], ['country', 'RETURN_TYPE']] as const) {
      const reply = await patchField(request, collection, 'note', { applicableWhen });
      expect(reply.status, applicableWhen).toBe(400);
      const [error] = errorsOf(reply);
      expect(error).toMatchObject({ code: 'FORMULA_INVALID', source: { pointer: '/data/attributes/applicableWhen' } });
      expect(JSON.stringify(error?.meta)).toContain(diagnostic);
    }
    const check = await call(request, tenantA, 'POST', '/api/formula-checks', {
      data: { type: 'formula-checks', attributes: { expression: "country = 'US'", returnType: 'BOOLEAN' },
        relationships: { collectionId: { data: { type: 'collections', id: collection.id } } } },
    });
    expect(check.status, JSON.stringify(check.body)).toBe(201);
  });

  test('conditions may chain but not cycle', async ({ request }) => {
    // R3
    expect((await patchField(request, collection, 'employmentType', { applicableWhen: 'NOT(ISBLANK(country))' })).status).toBe(200);
    expect((await patchField(request, collection, 'note', { applicableWhen: 'NOT(ISBLANK(employmentType))' })).status).toBe(200);
    refused(await postRecord(request, tenantA, collection.name, { note: 'x' }), 'notApplicable', 'note');
    expect((await postRecord(request, tenantA, collection.name, { country: 'FR', employmentType: 'CONTRACT', note: 'x' })).status).toBe(201);
    const cycle = await patchField(request, collection, 'country', { applicableWhen: 'NOT(ISBLANK(note))' });
    expect(cycle.status, JSON.stringify(cycle.body)).toBe(400);
    expect(errorsOf(cycle)[0]).toMatchObject({ code: 'VALIDATION_FAILED', source: { pointer: '/data/attributes/applicableWhen' } });
    refused(await patchField(request, collection, 'note', { applicableWhen: 'ISBLANK(note)' }), 'FORMULA_INVALID', 'applicableWhen');
  });

  test('a field a condition reads cannot be deleted', async ({ request }) => {
    // R4
    const reply = await call(request, tenantA, 'DELETE', `/api/fields/${collection.fieldIds.country}`);
    expect(reply.status, JSON.stringify(reply.body)).toBe(409);
    expect(errorsOf(reply)[0]?.code).toBe('IN_USE');
    expect((await patchField(request, collection, 'ssn', { applicableWhen: null })).status).toBe(200);
    expect((await patchField(request, collection, 'nhsNumber', { applicableWhen: null })).status).toBe(200);
    expect((await call(request, tenantA, 'DELETE', `/api/fields/${collection.fieldIds.country}`)).status).toBe(204);
  });

  test('a computed field takes no condition', async ({ request }) => {
    // R5
    const reply = await postField(request, tenantA, collection.id, {
      name: 'label', type: 'FORMULA', formula: { expression: "country + '-'", returnType: 'TEXT' }, applicableWhen: "country = 'US'",
    });
    refused(reply, 'VALIDATION_FAILED', 'applicableWhen');
  });

  test('a condition may not read an encrypted field', async ({ request }) => {
    // R2
    const added = await postField(request, tenantA, collection.id, { name: 'taxCode', type: 'STRING', encrypted: true, classification: 'pii' });
    expect(added.status, JSON.stringify(added.body)).toBe(201);
    const reply = await patchField(request, collection, 'note', { applicableWhen: 'NOT(ISBLANK(taxCode))' });
    refused(reply, 'FORMULA_INVALID', 'applicableWhen');
    expect(JSON.stringify(errorsOf(reply)[0]?.meta)).toContain('PROTECTED_FIELD');
  });

  test('an encrypted field is judged by whether it holds a value', async ({ request }) => {
    // R12: the server never opens the stored SSN, yet knows it is there.
    const sealed = await createUserCollection(request, tenantA, employeeFields({
      ssn: { encrypted: true, classification: 'pii' },
      nhsNumber: { encrypted: true, classification: 'pii' },
    }), { name: uniqueName('acc_p813_sealed') }, ACCESS);
    try {
      const us = await createRecord(request, tenantA, sealed.name, { country: 'US', ssn: SSN });
      refused(await patchRecord(request, tenantA, sealed.name, us.id, { country: 'GB' }), 'notApplicable', 'ssn');
      expect((await patchRecord(request, tenantA, sealed.name, us.id, { note: 'unrelated' })).status).toBe(200);
      expect((await patchRecord(request, tenantA, sealed.name, us.id, { country: 'GB', ssn: null })).status).toBe(200);
      const fr = await createRecord(request, tenantA, sealed.name, { country: 'FR' });
      refused(await patchRecord(request, tenantA, sealed.name, fr.id, { country: 'US' }), 'nullable', 'ssn');
    } finally {
      await deleteCollection(request, tenantA, sealed);
    }
  });

  test('reads, filters and sparse fieldsets are unchanged', async ({ request }) => {
    // R15
    const us = await createRecord(request, tenantA, collection.name, { country: 'US', ssn: SSN });
    await createRecord(request, tenantA, collection.name, { country: 'GB', nhsNumber: NHS });
    const filtered = await call(request, tenantA, 'GET', `/api/${collection.name}?filter[ssn][isnull]=false&fields[${collection.name}]=ssn,nhsNumber`);
    expect(filtered.status).toBe(200);
    const rows = (filtered.body.data as Array<{ id: string; attributes: Record<string, unknown> }>);
    expect(rows.map((r) => r.id)).toEqual([us.id]);
    expect(rows[0]?.attributes).toEqual({ ssn: SSN, nhsNumber: null });
  });

  test('the definition serves the condition', async ({ request }) => {
    // R16
    const definition = definitionOf(await call(request, tenantA, 'GET', `/api/collection-definitions/${collection.name}`));
    const fields = definition.fields as Array<Record<string, unknown>>;
    expect(fields.find((f) => f.name === 'ssn')).toMatchObject({ applicableWhen: "country = 'US'", required: true });
    expect(fields.find((f) => f.name === 'note')?.applicableWhen ?? null).toBeNull();
  });

  test('a caller who cannot read the condition\'s source cannot write the field', async ({ request }) => {
    // R13, R16
    expect(member, 'selected milestone requires MEMBER_TOKEN').not.toBeNull();
    const profile = (await identityOf(request, member!)).profileId;
    expect(profile, 'the member has a profile').not.toBeNull();
    const target = await createUserCollection(request, tenantA, employeeFields({ ssn: { required: false } }), { name: uniqueName('acc_p813_fls') }, ACCESS);
    const grant = await call(request, tenantA, 'POST', '/api/profile-field-permissions', {
      data: { type: 'profile-field-permissions', attributes: { visibility: 'HIDDEN' }, relationships: {
        profileId: { data: { type: 'profiles', id: profile } },
        fieldId: { data: { type: 'fields', id: target.fieldIds.country } },
      } },
    });
    expect(grant.status, JSON.stringify(grant.body)).toBe(201);
    // The member's own access to the new collection: the fixture grants only the admin's profile.
    const access = await call(request, tenantA, 'POST', '/api/profile-object-permissions', {
      data: { type: 'profile-object-permissions', attributes: { canCreate: true, canRead: true, canEdit: true, canDelete: false },
        relationships: { profileId: { data: { type: 'profiles', id: profile } }, collectionId: { data: { type: 'collections', id: target.id } } } },
    });
    expect(access.status, JSON.stringify(access.body)).toBe(201);
    try {
      await expect.poll(async () => (await call(request, member!, 'GET', `/api/${target.name}`)).status, { timeout: 15_000 }).toBe(200);
      const write = await postRecord(request, member!, target.name, { ssn: SSN });
      expect(write.status, JSON.stringify(write.body)).toBe(403);
      expect(JSON.stringify(write.body)).not.toContain('notApplicable');
      expect((await postRecord(request, member!, target.name, { note: 'fine' })).status).toBe(201);
      const definition = definitionOf(await call(request, member!, 'GET', `/api/collection-definitions/${target.name}`));
      const ssn = (definition.fields as Array<Record<string, unknown>>).find((f) => f.name === 'ssn');
      expect(ssn?.applicableWhen ?? null).toBeNull();
    } finally {
      await call(request, tenantA, 'DELETE', `/api/profile-object-permissions/${resourceOf(access).id}`);
      await call(request, tenantA, 'DELETE', `/api/profile-field-permissions/${resourceOf(grant).id}`);
      await deleteCollection(request, tenantA, target);
    }
  });
});
