/** P2.47 seal rule contract (specs/p2/47-seal-rules.md). */
import { expect, test } from '@playwright/test';
import { createUserCollection, deleteCollection, relationTo, targetOf, tenantA, uniqueName, type UserCollection } from '../support/collections';
import { readAttributes } from '../support/field-types';
import { createRecord, patchRecord, postRecord } from '../support/records';
import { call, errorsOf, member, resourceOf, resourcesOf, type ApiResult, type Client } from '../support/tenancy';
import { forSlice } from '../support/slices';

type Request = Parameters<typeof createUserCollection>[0];
const ACCESS = { recordAccess: { canRead: true, canCreate: true, canEdit: true, canDelete: true } };

function postSeal(request: Request, client: Client, collectionId: string, attributes: Record<string, unknown>): Promise<ApiResult> {
  return call(request, client, 'POST', '/api/seal-rules', {
    data: { type: 'seal-rules', attributes,
      relationships: { collectionId: { data: { type: 'collections', id: collectionId } } } },
  });
}
async function addSeal(request: Request, collection: UserCollection, attributes: Record<string, unknown>): Promise<string> {
  const reply = await postSeal(request, tenantA, collection.id, { errorMessage: 'This record is sealed', ...attributes });
  expect(reply.status, JSON.stringify(reply.body)).toBe(201);
  return resourceOf(reply).id;
}
function sealed(reply: ApiResult) {
  expect(reply.status, JSON.stringify(reply.body)).toBe(409);
  const [error] = errorsOf(reply).filter((e) => e.code === 'RECORD_SEALED');
  expect(error, JSON.stringify(reply.body)).toBeDefined();
  return error!;
}

async function auditDetails(request: Request, event: string, target: string, details: Record<string, string>) {
  const path = `/api/audit-events?filter[eventType][eq]=${event}&filter[targetId][eq]=${encodeURIComponent(target)}`;
  await expect.poll(async () => {
    const result = await call(request, tenantA, 'GET', path);
    expect(result.status, JSON.stringify(result.body)).toBe(200);
    return resourcesOf(result).map((row) => row.attributes.details);
  }, { timeout: 15_000 }).toContainEqual(expect.objectContaining(details));
}

test.describe('P2.47 seal rules', forSlice('p2/47'), () => {
  let collection: UserCollection;
  test.beforeEach(async ({ request }) => {
    collection = await createUserCollection(request, tenantA, [
      { name: 'status', type: 'STRING' },
      { name: 'amount', type: 'INTEGER' },
      { name: 'note', type: 'STRING' },
    ], { name: uniqueName('acc_p247') }, ACCESS);
  });
  test.afterEach(async ({ request }) => {
    if (collection) await deleteCollection(request, tenantA, collection);
  });

  test('the config type, its limit and its references', async ({ request }) => {
    const id = await addSeal(request, collection, { name: 'issued', condition: "status = 'ISSUED'" });
    const read = await call(request, tenantA, 'GET', `/api/seal-rules/${id}`);
    expect(read.status).toBe(200);
    expect(resourceOf(read).attributes).toMatchObject({ name: 'issued', active: true, operations: ['update', 'delete'], allowedFields: [] });
    // A name is unique in its collection.
    expect((await postSeal(request, tenantA, collection.id, { name: 'issued', condition: 'false', errorMessage: 'x' })).status).toBe(409);
    // A field the condition reads cannot be deleted.
    const refused = await call(request, tenantA, 'DELETE', `/api/fields/${collection.fieldIds.status}`);
    expect(refused.status, JSON.stringify(refused.body)).toBe(409);
    // A system collection takes no seal rule.
    const users = resourcesOf(await call(request, tenantA, 'GET', '/api/collections?filter[name][eq]=users'))[0];
    expect(users).toBeDefined();
    const system = await postSeal(request, tenantA, users!.id, { name: 'no', condition: 'true', errorMessage: 'x' });
    expect(system.status, JSON.stringify(system.body)).toBe(400);
    expect(errorsOf(system)[0]?.code).toBe('systemCollection');
    // The limit is a setting.
    const setting = await call(request, tenantA, 'POST', '/api/admin/setting-values', {
      data: { type: 'setting-values', attributes: { key: 'metadata.seal-rules.max-per-collection', scope: 'tenant', value: 1 } },
    });
    expect(setting.status, JSON.stringify(setting.body)).toBe(201);
    try {
      const over = await postSeal(request, tenantA, collection.id, { name: 'second', condition: 'false', errorMessage: 'x' });
      expect(over.status).toBe(409);
      expect(errorsOf(over)[0]?.code).toBe('SEAL_RULE_LIMIT');
    } finally {
      await call(request, tenantA, 'DELETE', `/api/admin/setting-values/${resourceOf(setting).id}`);
    }
  });

  test('a bad condition is refused', async ({ request }) => {
    for (const [condition, diagnostic] of [
      ['amount <', 'SYNTAX'],
      ['missing > 1', 'UNKNOWN_FIELD'],
      ['amount + 1', 'RETURN_TYPE'],
      ['ISCHANGED(amount)', 'PRIOR_VALUE_UNAVAILABLE'],
    ] as const) {
      const reply = await postSeal(request, tenantA, collection.id, { name: uniqueName('bad'), condition, errorMessage: 'x' });
      expect(reply.status, condition).toBe(400);
      const [error] = errorsOf(reply);
      expect(error).toMatchObject({ code: 'FORMULA_INVALID', source: { pointer: '/data/attributes/condition' } });
      expect(JSON.stringify(error?.meta)).toContain(diagnostic);
    }
    const operations = await postSeal(request, tenantA, collection.id, { name: uniqueName('bad'), condition: 'true', operations: [], errorMessage: 'x' });
    expect(operations.status).toBe(400);
    const allowed = await postSeal(request, tenantA, collection.id, { name: uniqueName('bad'), condition: 'true', allowedFields: ['missing'], errorMessage: 'x' });
    expect(allowed.status).toBe(400);
  });

  test('the write that makes the condition true passes, the next write is refused', async ({ request }) => {
    await addSeal(request, collection, { name: 'issued', condition: "status = 'ISSUED'" });
    const item = await createRecord(request, tenantA, collection.name, { status: 'DRAFT', amount: 1 });
    expect((await patchRecord(request, tenantA, collection.name, item.id, { amount: 2 })).status).toBe(200);
    expect((await patchRecord(request, tenantA, collection.name, item.id, { status: 'ISSUED' })).status).toBe(200);
    const error = sealed(await patchRecord(request, tenantA, collection.name, item.id, { amount: 3 }));
    expect(error).toMatchObject({ detail: 'This record is sealed' });
    expect(error.meta).toMatchObject({ rule: 'issued', collection: collection.name, fields: ['amount'] });
    expect((await readAttributes(request, tenantA, collection.name, item.id)).amount).toBe(2);
    // A create is never refused by a seal.
    expect((await postRecord(request, tenantA, collection.name, { status: 'ISSUED' })).status).toBe(201);
  });

  test('allowed fields pass, others and delete are refused with the conflict', async ({ request }) => {
    await addSeal(request, collection, { name: 'issued', condition: "status = 'ISSUED'", allowedFields: ['note'] });
    const item = await createRecord(request, tenantA, collection.name, { status: 'ISSUED', amount: 1 });
    expect((await patchRecord(request, tenantA, collection.name, item.id, { note: 'ok' })).status).toBe(200);
    sealed(await patchRecord(request, tenantA, collection.name, item.id, { note: 'ok again', amount: 9 }));
    const removed = sealed(await call(request, tenantA, 'DELETE', `/api/${collection.name}/${item.id}`));
    expect(removed.meta?.fields).toBeUndefined();
  });

  test('operations limit what a rule seals, and an inactive rule seals nothing', async ({ request }) => {
    const id = await addSeal(request, collection, { name: 'no-delete', condition: 'true', operations: ['delete'] });
    const item = await createRecord(request, tenantA, collection.name, { status: 'X', amount: 1 });
    expect((await patchRecord(request, tenantA, collection.name, item.id, { amount: 2 })).status).toBe(200);
    sealed(await call(request, tenantA, 'DELETE', `/api/${collection.name}/${item.id}`));
    const off = await call(request, tenantA, 'PATCH', `/api/seal-rules/${id}`, { data: { type: 'seal-rules', id, attributes: { active: false } } });
    expect(off.status, JSON.stringify(off.body)).toBe(200);
    expect((await call(request, tenantA, 'DELETE', `/api/${collection.name}/${item.id}`)).status).toBe(204);
  });

  test('an override passes and is audited; a caller without it is refused', async ({ request }) => {
    await addSeal(request, collection, { name: 'issued', condition: "status = 'ISSUED'", overrideBy: 'OVERRIDE_SEAL' });
    await addSeal(request, collection, { name: 'final', condition: "status = 'FINAL'" });
    const item = await createRecord(request, tenantA, collection.name, { status: 'ISSUED', amount: 1 });
    // The administrator's profile holds OVERRIDE_SEAL.
    expect((await patchRecord(request, tenantA, collection.name, item.id, { amount: 2 })).status).toBe(200);
    await auditDetails(request, 'record.seal-overridden', item.id, { operation: 'update' });
    // A rule with no overrideBy cannot be overridden by anyone.
    const final = await createRecord(request, tenantA, collection.name, { status: 'FINAL', amount: 1 });
    sealed(await patchRecord(request, tenantA, collection.name, final.id, { amount: 2 }));
    // A caller without the permission is refused, and the refusal never names it.
    if (member !== null) {
      const refused = await patchRecord(request, member, collection.name, item.id, { amount: 3 });
      expect([403, 404, 409]).toContain(refused.status);
      if (refused.status === 409) expect(JSON.stringify(refused.body)).not.toContain('OVERRIDE_SEAL');
    }
  });

  test('a seal is judged before the stale-write check', async ({ request }) => {
    await addSeal(request, collection, { name: 'issued', condition: "status = 'ISSUED'" });
    const item = await createRecord(request, tenantA, collection.name, { status: 'ISSUED', amount: 1 });
    const reply = await call(request, tenantA, 'PATCH', `/api/${collection.name}/${item.id}`, {
      data: { type: collection.name, id: item.id, attributes: { amount: 2 } },
    }, { 'If-Match': '"stale"' });
    sealed(reply);
  });

  test('a sealed child rolls back the parent cascade', async ({ request }) => {
    const children = await createUserCollection(request, tenantA, [
      { name: 'parent', type: 'MASTER_DETAIL', relationships: targetOf(collection.id) },
    ], { name: uniqueName('acc_p247_child') }, ACCESS);
    try {
      await addSeal(request, children, { name: 'keep', condition: 'true', operations: ['delete'] });
      const parent = await createRecord(request, tenantA, collection.name, { status: 'open' });
      const added = await postRecord(request, tenantA, children.name, {}, { parent: relationTo(collection.name, parent.id) });
      expect(added.status, JSON.stringify(added.body)).toBe(201);
      const child = resourceOf(added);

      sealed(await call(request, tenantA, 'DELETE', `/api/${collection.name}/${parent.id}`));
      expect((await call(request, tenantA, 'GET', `/api/${collection.name}/${parent.id}`)).status).toBe(200);
      expect((await call(request, tenantA, 'GET', `/api/${children.name}/${child.id}`)).status).toBe(200);
    } finally {
      await deleteCollection(request, tenantA, children);
    }
  });

  test('changing a rule is audited as a seal-rule change', async ({ request }) => {
    const id = await addSeal(request, collection, { name: 'issued', condition: "status = 'ISSUED'" });
    const relaxed = await call(request, tenantA, 'PATCH', `/api/seal-rules/${id}`, { data: { type: 'seal-rules', id, attributes: { allowedFields: ['note'] } } });
    expect(relaxed.status, JSON.stringify(relaxed.body)).toBe(200);
    await auditDetails(request, 'seal-rule.changed', id, { change: 'updated' });
  });
});
