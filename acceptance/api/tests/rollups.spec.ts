/** P2.27 rollup summary contract (specs/p2/27-rollup-auto-number.md). */
import { expect, test } from '@playwright/test';
import { createUserCollection, deleteCollection, postField, relationTo, targetOf, tenantA, uniqueName, type UserCollection } from '../support/collections';
import { readAttributes } from '../support/field-types';
import { createRecord, patchRecord, postRecord } from '../support/records';
import { call, errorsOf, member, resourceOf, resourcesOf, type ApiResult } from '../support/tenancy';
import { forSlice } from '../support/slices';

type Request = Parameters<typeof createUserCollection>[0];
const ACCESS = { recordAccess: { canRead: true, canCreate: true, canEdit: true, canDelete: true } };

test.describe('P2.27 rollup summary', forSlice('p2/27'), () => {
  let parent: UserCollection;
  let child: UserCollection;
  const rollup = (name: string, spec: Record<string, unknown>, type = 'ROLLUP_SUMMARY') => ({
    name, type, rollup: { childCollection: child.name, relationshipField: 'owner', ...spec },
  });
  async function addRollup(request: Request, name: string, spec: Record<string, unknown>, type?: string): Promise<void> {
    const reply = await postField(request, tenantA, parent.id, rollup(name, spec, type));
    expect(reply.status, JSON.stringify(reply.body)).toBe(201);
  }
  const line = (request: Request, owner: string, attributes: Record<string, unknown>) =>
    createRecord(request, tenantA, child.name, attributes, { owner: relationTo(parent.name, owner) });
  const value = async (request: Request, id: string, name: string) => (await readAttributes(request, tenantA, parent.name, id))[name];

  test.beforeEach(async ({ request }) => {
    parent = await createUserCollection(request, tenantA, [
      { name: 'state', type: 'STRING' },
    ], { name: uniqueName('acc_p227_p') }, ACCESS);
    child = await createUserCollection(request, tenantA, [
      { name: 'amount', type: 'INTEGER' },
      { name: 'status', type: 'STRING' },
      { name: 'due', type: 'DATE' },
      { name: 'owner', type: 'MASTER_DETAIL', relationships: targetOf(parent.id) },
    ], { name: uniqueName('acc_p227_c') }, ACCESS);
  });
  test.afterEach(async ({ request }) => {
    // A rollup holds its child collection (409 IN_USE), so it goes first.
    const fields = await call(request, tenantA, 'GET', `/api/fields?filter[collectionId][eq]=${parent.id}&page[size]=200`);
    for (const field of resourcesOf(fields).filter((f) => f.attributes.rollup)) {
      await call(request, tenantA, 'DELETE', `/api/fields/${field.id}`);
    }
    if (child) await deleteCollection(request, tenantA, child);
    if (parent) await deleteCollection(request, tenantA, parent);
  });

  test('each function aggregates the children', async ({ request }) => {
    await addRollup(request, 'lines', { function: 'COUNT' });
    await addRollup(request, 'total', { function: 'SUM', field: 'amount' });
    await addRollup(request, 'mean', { function: 'AVG', field: 'amount' });
    await addRollup(request, 'low', { function: 'MIN', field: 'amount' });
    await addRollup(request, 'high', { function: 'MAX', field: 'amount' });
    await addRollup(request, 'latest', { function: 'MAX', field: 'due' }, 'ROLLUP_SUMMARY_DATE');
    const order = await createRecord(request, tenantA, parent.name, { state: 'open' });
    await line(request, order.id, { amount: 5, due: '2026-01-01' });
    await line(request, order.id, { amount: 7, due: '2026-03-01' });
    expect(await readAttributes(request, tenantA, parent.name, order.id)).toMatchObject({ lines: 2, total: 12, mean: 6, low: 5, high: 7, latest: '2026-03-01' });
  });

  test('a new parent starts at zero, and empty aggregates are null', async ({ request }) => {
    await addRollup(request, 'lines', { function: 'COUNT' });
    await addRollup(request, 'total', { function: 'SUM', field: 'amount' });
    await addRollup(request, 'mean', { function: 'AVG', field: 'amount' });
    await addRollup(request, 'high', { function: 'MAX', field: 'amount' });
    const order = await createRecord(request, tenantA, parent.name, {});
    expect(await readAttributes(request, tenantA, parent.name, order.id)).toMatchObject({ lines: 0, total: 0, mean: null, high: null });
  });

  test('a filter restricts the children, and a child leaving the filter leaves the value', async ({ request }) => {
    await addRollup(request, 'open', { function: 'COUNT', filter: [{ field: 'status', op: 'eq', value: 'open' }] });
    const order = await createRecord(request, tenantA, parent.name, {});
    const item = await line(request, order.id, { status: 'open' });
    await line(request, order.id, { status: 'done' });
    expect(await value(request, order.id, 'open')).toBe(1);
    expect((await patchRecord(request, tenantA, child.name, item.id, { status: 'done' })).status).toBe(200);
    expect(await value(request, order.id, 'open')).toBe(0);
  });

  test('a rollup follows child create, update, delete and move, with no wait', async ({ request }) => {
    await addRollup(request, 'total', { function: 'SUM', field: 'amount' });
    const first = await createRecord(request, tenantA, parent.name, {});
    const second = await createRecord(request, tenantA, parent.name, {});
    const item = await line(request, first.id, { amount: 5 });
    expect(await value(request, first.id, 'total')).toBe(5);
    expect((await patchRecord(request, tenantA, child.name, item.id, { amount: 8 })).status).toBe(200);
    expect(await value(request, first.id, 'total')).toBe(8);
    const moved = await patchRecord(request, tenantA, child.name, item.id, {}, { relationships: { owner: relationTo(parent.name, second.id) } });
    expect(moved.status, JSON.stringify(moved.body)).toBe(200);
    expect(await value(request, first.id, 'total')).toBe(0);
    expect(await value(request, second.id, 'total')).toBe(8);
    expect((await call(request, tenantA, 'DELETE', `/api/${child.name}/${item.id}`)).status).toBe(204);
    expect(await value(request, second.id, 'total')).toBe(0);
  });

  test('concurrent children all count', async ({ request }) => {
    await addRollup(request, 'total', { function: 'SUM', field: 'amount' });
    const order = await createRecord(request, tenantA, parent.name, {});
    // The tenant's concurrency limit may answer 503 and store nothing; such a write is sent again.
    const post = async (): Promise<ApiResult> => {
      for (;;) {
        const reply = await postRecord(request, tenantA, child.name, { amount: 1 }, { owner: relationTo(parent.name, order.id) });
        if (reply.status !== 503) return reply;
      }
    };
    const replies = await Promise.all(Array.from({ length: 20 }, post));
    expect(replies.map((r: ApiResult) => r.status)).toEqual(Array.from({ length: 20 }, () => 201));
    expect(await value(request, order.id, 'total')).toBe(20);
  });

  test('rollups filter and sort as stored fields', async ({ request }) => {
    await addRollup(request, 'total', { function: 'SUM', field: 'amount' });
    const small = await createRecord(request, tenantA, parent.name, {});
    const big = await createRecord(request, tenantA, parent.name, {});
    await line(request, small.id, { amount: 1 });
    await line(request, big.id, { amount: 100 });
    const filtered = await call(request, tenantA, 'GET', `/api/${parent.name}?filter[total][gt]=50`);
    expect(resourcesOf(filtered).map((r) => r.id)).toEqual([big.id]);
    const sorted = await call(request, tenantA, 'GET', `/api/${parent.name}?sort=-total`);
    expect(resourcesOf(sorted).map((r) => r.id)).toEqual([big.id, small.id]);
  });

  test('a rollup change keeps the parent\'s ETag', async ({ request }) => {
    await addRollup(request, 'total', { function: 'SUM', field: 'amount' });
    const order = await createRecord(request, tenantA, parent.name, {});
    const before = await call(request, tenantA, 'GET', `/api/${parent.name}/${order.id}`);
    await line(request, order.id, { amount: 3 });
    const after = await call(request, tenantA, 'GET', `/api/${parent.name}/${order.id}`);
    expect(after.headers.etag).toBe(before.headers.etag);
    const edit = await patchRecord(request, tenantA, parent.name, order.id, { state: 'edited' }, { headers: { 'If-Match': String(before.headers.etag) } });
    expect(edit.status, JSON.stringify(edit.body)).toBe(200);
    expect(resourceOf(edit).attributes).toMatchObject({ total: 3 });
  });

  test('a caller cannot write a rollup', async ({ request }) => {
    await addRollup(request, 'total', { function: 'SUM', field: 'amount' });
    const created = await postRecord(request, tenantA, parent.name, { total: 99 });
    expect(created.status).toBe(400);
    expect(errorsOf(created)[0]).toMatchObject({ code: 'systemMaintained', source: { pointer: '/data/attributes/total' } });
  });

  test('a rule reads the current rollup, and the body cannot bypass it', async ({ request }) => {
    await addRollup(request, 'openTasks', { function: 'COUNT', filter: [{ field: 'status', op: 'eq', value: 'open' }] });
    const rule = await call(request, tenantA, 'POST', '/api/validation-rules', { data: { type: 'validation-rules',
      attributes: { name: 'no-close', errorConditionFormula: "AND(state = 'closed', openTasks > 0)", errorMessage: 'Close the open tasks first', errorField: 'state' },
      relationships: { collectionId: { data: { type: 'collections', id: parent.id } } } } });
    expect(rule.status, JSON.stringify(rule.body)).toBe(201);
    const project = await createRecord(request, tenantA, parent.name, { state: 'open' });
    const task = await line(request, project.id, { status: 'open' });
    expect((await patchRecord(request, tenantA, parent.name, project.id, { state: 'closed' })).status).toBe(422);
    expect((await patchRecord(request, tenantA, parent.name, project.id, { state: 'closed', openTasks: 0 })).status).toBe(400);
    await patchRecord(request, tenantA, child.name, task.id, { status: 'done' });
    expect((await patchRecord(request, tenantA, parent.name, project.id, { state: 'closed' })).status).toBe(200);
  });

  test('a formula reads a rollup', async ({ request }) => {
    await addRollup(request, 'total', { function: 'SUM', field: 'amount' });
    const formula = await postField(request, tenantA, parent.id, { name: 'doubled', type: 'FORMULA', formula: { expression: 'total * 2', returnType: 'NUMBER' } });
    expect(formula.status, JSON.stringify(formula.body)).toBe(201);
    const order = await createRecord(request, tenantA, parent.name, {});
    await line(request, order.id, { amount: 4 });
    expect(await value(request, order.id, 'doubled')).toBe(8);
  });

  test('adding a rollup fills existing parents', async ({ request }) => {
    const order = await createRecord(request, tenantA, parent.name, {});
    await line(request, order.id, { amount: 6 });
    await addRollup(request, 'total', { function: 'SUM', field: 'amount' });
    expect(await value(request, order.id, 'total')).toBe(6);
  });

  test('changing a rollup recomputes it', async ({ request }) => {
    const added = await postField(request, tenantA, parent.id, rollup('figure', { function: 'SUM', field: 'amount' }));
    expect(added.status).toBe(201);
    const order = await createRecord(request, tenantA, parent.name, {});
    await line(request, order.id, { amount: 6 });
    await line(request, order.id, { amount: 2 });
    const id = resourceOf(added).id;
    const changed = await call(request, tenantA, 'PATCH', `/api/fields/${id}`, { data: { type: 'fields', id,
      attributes: { rollup: { childCollection: child.name, relationshipField: 'owner', function: 'MAX', field: 'amount' } } } });
    expect(changed.status, JSON.stringify(changed.body)).toBe(200);
    expect(await value(request, order.id, 'figure')).toBe(6);
  });

  test('deleting a parent leaves survivors exact', async ({ request }) => {
    const second = await createUserCollection(request, tenantA, [
      { name: 'owner', type: 'MASTER_DETAIL', relationships: targetOf(parent.id) },
      { name: 'other', type: 'MASTER_DETAIL', relationships: targetOf(child.id) },
    ], { name: uniqueName('acc_p227_g') }, ACCESS);
    try {
      const added = await postField(request, tenantA, parent.id, { name: 'seconds', type: 'ROLLUP_SUMMARY', rollup: { childCollection: second.name, relationshipField: 'owner', function: 'COUNT' } });
      expect(added.status, JSON.stringify(added.body)).toBe(201);
      const kept = await createRecord(request, tenantA, parent.name, {});
      const gone = await createRecord(request, tenantA, parent.name, {});
      const middle = await line(request, gone.id, {});
      await createRecord(request, tenantA, second.name, {}, { owner: relationTo(parent.name, kept.id), other: relationTo(child.name, middle.id) });
      expect(await value(request, kept.id, 'seconds')).toBe(1);
      expect((await call(request, tenantA, 'DELETE', `/api/${parent.name}/${gone.id}`)).status).toBe(204);
      expect(await value(request, kept.id, 'seconds')).toBe(0);
    } finally {
      await deleteCollection(request, tenantA, second);
    }
  });

  test('a definition that does not fit is refused', async ({ request }) => {
    const refused = [
      rollup('badFn', { function: 'MEDIAN', field: 'amount' }),
      rollup('noField', { function: 'SUM' }),
      rollup('textSum', { function: 'SUM', field: 'status' }),
      rollup('dateSum', { function: 'SUM', field: 'due' }),
      rollup('wrongEntry', { function: 'MAX', field: 'due' }),
      rollup('dateCount', { function: 'COUNT' }, 'ROLLUP_SUMMARY_DATE'),
      rollup('noRelation', { function: 'COUNT', relationshipField: 'amount' }),
      { name: 'noChild', type: 'ROLLUP_SUMMARY', rollup: { childCollection: uniqueName('none'), relationshipField: 'owner', function: 'COUNT' } },
      { name: 'noSpec', type: 'ROLLUP_SUMMARY' },
    ];
    for (const field of refused) {
      const reply = await postField(request, tenantA, parent.id, field);
      expect(reply.status, field.name).toBe(400);
      expect(errorsOf(reply)[0], field.name).toMatchObject({ code: 'ROLLUP_INVALID', source: { pointer: '/data/attributes/rollup' } });
    }
    await addRollup(request, 'total', { function: 'SUM', field: 'amount' });
    const nested = await postField(request, tenantA, child.id, { name: 'selfTotal', type: 'ROLLUP_SUMMARY', rollup: { childCollection: parent.name, relationshipField: 'total', function: 'COUNT' } });
    expect(nested.status).toBe(400);
  });

  test('a rollup over a formula field names the derived alternative', forSlice('p8/16'), async ({ request }) => {
    // Kn-dev spec p8/16 C6: a formula has no column; a derived field is the formula at rest.
    const formula = await postField(request, tenantA, child.id, { name: 'doubled', type: 'FORMULA', formula: { expression: 'amount * 2', returnType: 'NUMBER' } });
    expect(formula.status, JSON.stringify(formula.body)).toBe(201);
    const reply = await postField(request, tenantA, parent.id, rollup('doubledTotal', { function: 'SUM', field: 'doubled' }));
    expect(reply.status, JSON.stringify(reply.body)).toBe(400);
    expect(errorsOf(reply)[0]).toMatchObject({ code: 'ROLLUP_INVALID', source: { pointer: '/data/attributes/rollup' },
      meta: { reason: 'A formula has no column; use a derived field' } });
    const derived = await postField(request, tenantA, child.id, { name: 'twice', type: 'DOUBLE', derive: { expression: 'amount * 2' } });
    expect(derived.status, JSON.stringify(derived.body)).toBe(201);
    await addRollup(request, 'twiceTotal', { function: 'SUM', field: 'twice' });
  });

  test('a child field a rollup uses cannot be deleted', async ({ request }) => {
    await addRollup(request, 'total', { function: 'SUM', field: 'amount' });
    const reply = await call(request, tenantA, 'DELETE', `/api/fields/${child.fieldIds.amount}`);
    expect(reply.status, JSON.stringify(reply.body)).toBe(409);
  });

  test('the config graph holds a rollup\'s child collection and fields', async ({ request }) => {
    // Kn-dev spec p2/27 §3, p2/08: the sources are graph edges, so the rollup is their dependant
    // and the generic guard (G2) refuses their delete at the member that names them.
    await addRollup(request, 'total', { function: 'SUM', field: 'amount' });
    const rollupKey = `${parent.name}.total`;
    for (const [type, key, path] of [
      ['collections', child.name, '/rollup/childCollection'],
      ['fields', `${child.name}.owner`, '/rollup/relationshipField'],
      ['fields', `${child.name}.amount`, '/rollup/field'],
    ] as const) {
      const read = await call(request, tenantA, 'GET', `/api/admin/config/types/${type}/items/${encodeURIComponent(key)}/dependants?maxDepth=1`);
      expect(read.status, JSON.stringify(read.body)).toBe(200);
      const near = (read.body.data as Array<Record<string, unknown>>).find((r) => r.id === `fields/${rollupKey}`);
      expect(near, `${type} ${key}: ${JSON.stringify(read.body)}`).toBeDefined();
      expect(JSON.stringify(near?.meta), JSON.stringify(read.body)).toContain(path);
    }
    const refused = await call(request, tenantA, 'DELETE', `/api/fields/${child.fieldIds.owner}`);
    expect(refused.status, JSON.stringify(refused.body)).toBe(409);
    const error = errorsOf(refused).find((e) => e.code === 'IN_USE');
    expect(error?.meta?.dependants, JSON.stringify(refused.body)).toContainEqual({ type: 'fields', key: rollupKey, path: '/rollup/relationshipField' });
    const collection = await call(request, tenantA, 'DELETE', `/api/collections/${child.id}?confirmDestructive=true`);
    expect(collection.status, JSON.stringify(collection.body)).toBe(409);
    expect(errorsOf(collection).find((e) => e.code === 'IN_USE')?.meta?.dependants).toContainEqual({ type: 'fields', key: rollupKey, path: '/rollup/childCollection' });
  });

  test('a reader who cannot read the child never sees the rollup', async ({ request }) => {
    expect(member, 'selected milestone requires MEMBER_TOKEN').not.toBeNull();
    await addRollup(request, 'total', { function: 'SUM', field: 'amount' });
    const order = await createRecord(request, tenantA, parent.name, {});
    await line(request, order.id, { amount: 3 });
    const profiles = await call(request, tenantA, 'GET', '/api/profiles?filter[name][eq]=Standard%20User');
    const grant = await call(request, tenantA, 'POST', '/api/profile-object-permissions', {
      data: { type: 'profile-object-permissions', attributes: { canCreate: false, canRead: true, canEdit: false, canDelete: false },
        relationships: { profileId: { data: { type: 'profiles', id: resourcesOf(profiles)[0]!.id } }, collectionId: { data: { type: 'collections', id: parent.id } } } },
    });
    expect(grant.status, JSON.stringify(grant.body)).toBe(201);
    let read = await call(request, member!, 'GET', `/api/${parent.name}/${order.id}`);
    await expect.poll(async () => (read = await call(request, member!, 'GET', `/api/${parent.name}/${order.id}`)).status, { timeout: 15_000 }).toBe(200);
    expect(resourceOf(read).attributes).not.toHaveProperty('total');
  });
});
