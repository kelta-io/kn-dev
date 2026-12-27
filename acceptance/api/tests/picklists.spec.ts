/** P2.15 extraction. Runs on Kelta Next only; requires the separately implemented slice. */
import { expect, test } from '@playwright/test';
import { createUserCollection, deleteCollection, tenantA, uniqueName, type UserCollection } from '../support/collections';
import { readAttributes } from '../support/field-types';
import { createRecord, patchRecord, postRecord } from '../support/records';
import { call, errorsOf, resourceOf, resourcesOf, member, tenantB, type ApiResult } from '../support/tenancy';
import { forSlice } from '../support/slices';

type Request = Parameters<typeof createUserCollection>[0];
const options = [{ value: 'open', label: 'Open', active: true }, { value: 'closed', label: 'Closed', active: true }];
async function patchField(request: Request, collection: UserCollection, name: string, picklist: unknown) {
  const id = collection.fieldIds[name];
  return call(request, tenantA, 'PATCH', `/api/fields/${id}`, { data: { type: 'fields', id, attributes: { picklist } } });
}
function reject(reply: ApiResult, code: string, field?: string) {
  expect(reply.status, JSON.stringify(reply.body)).toBe(400);
  expect(errorsOf(reply)).toEqual(expect.arrayContaining([expect.objectContaining({ code,
    ...(field ? { source: expect.objectContaining({ pointer: `/data/attributes/${field}` }) } : {}),
  })]));
}

test.describe('P2.15 picklists', forSlice('p2/15'), () => {
  let collection: UserCollection;
  const globals: string[] = [];
  test.beforeEach(async ({ request }) => {
    collection = await createUserCollection(request, tenantA, [
      { name: 'state', type: 'PICKLIST', picklist: { values: options } },
      { name: 'tags', type: 'MULTI_PICKLIST', picklist: { values: options } },
      { name: 'notes', type: 'STRING' },
    ], { name: uniqueName('acc_p215') }, {recordAccess: {canRead: true, canCreate: true, canEdit: true}});
  });
  test.afterEach(async ({ request }) => {
    if (collection) await deleteCollection(request, tenantA, collection);
    for (const id of globals.splice(0)) await call(request, tenantA, 'DELETE', `/api/global-picklists/${id}`);
  });
  async function global(request: Request) {
    const name = uniqueName('acc_p215_global');
    const reply = await call(request, tenantA, 'POST', '/api/global-picklists', {
      data: { type: 'global-picklists', attributes: { name, displayName: 'Shared status', values: options, restricted: true } },
    });
    expect(reply.status, JSON.stringify(reply.body)).toBe(201);
    const id = resourceOf(reply).id;
    globals.push(id);
    return { id, name };
  }
  test('local metadata and stable machine values', async ({ request }) => {
    const record = await createRecord(request, tenantA, collection.name, { state: 'open', tags: ['closed', 'open'] });
    const changed = [{ ...options[1], label: 'Fermé', color: '#808080' }, options[0]];
    expect((await patchField(request, collection, 'state', { values: changed })).status).toBe(200);
    const field = await call(request, tenantA, 'GET', `/api/fields/${collection.fieldIds.state}`);
    expect(resourceOf(field).attributes.picklist).toMatchObject({ values: changed });
    expect(await readAttributes(request, tenantA, collection.name, record.id)).toMatchObject({ state: 'open', tags: ['closed', 'open'] });
  });
  test('restricted scalar and multi validation', async ({ request }) => {
    reject(await postRecord(request, tenantA, collection.name, { state: 'unknown' }), 'picklist', 'state');
    reject(await postRecord(request, tenantA, collection.name, { tags: ['open', 'unknown'] }), 'picklist', 'tags');
    reject(await postRecord(request, tenantA, collection.name, { tags: ['open', 'open'] }), 'picklist', 'tags');
    reject(await postRecord(request, tenantA, collection.name, { tags: [42] }), 'type', 'tags');
    expect((await patchField(request, collection, 'state', { values: options, restricted: false })).status).toBe(200);
    const item = await createRecord(request, tenantA, collection.name, { state: '自由' });
    expect((await readAttributes(request, tenantA, collection.name, item.id)).state).toBe('自由');
    const field = await call(request, tenantA, 'GET', `/api/fields/${collection.fieldIds.state}`);
    expect((resourceOf(field).attributes.picklist as { values: unknown[] }).values).toHaveLength(2);
  });
  test('retirement preserves history and rejects new selection', async ({ request }) => {
    const item = await createRecord(request, tenantA, collection.name, { state: 'open', tags: ['open'] });
    const retired = [{ ...options[0], active: false }, options[1]];
    expect((await patchField(request, collection, 'state', { values: retired })).status).toBe(200);
    expect((await patchField(request, collection, 'tags', { values: retired })).status).toBe(200);
    expect((await patchRecord(request, tenantA, collection.name, item.id, { notes: 'changed', tags: ['open', 'closed'] })).status).toBe(200);
    expect((await readAttributes(request, tenantA, collection.name, item.id)).state).toBe('open');
    reject(await postRecord(request, tenantA, collection.name, { state: 'open' }), 'picklist', 'state');
    reject(await postRecord(request, tenantA, collection.name, { tags: ['open'] }), 'picklist', 'tags');
  });
  test('shared global label update', async ({ request }) => {
    const source = await global(request);
    for (const field of ['state', 'tags']) expect((await patchField(request, collection, field, { global: source.name })).status).toBe(200);
    const item = await createRecord(request, tenantA, collection.name, { state: 'open', tags: ['closed'] });
    const values = [{ ...options[0], label: 'Available' }, options[1]];
    const changed = await call(request, tenantA, 'PATCH', `/api/global-picklists/${source.id}`, {
      data: { type: 'global-picklists', id: source.id, attributes: { values } },
    });
    expect(changed.status).toBe(200);
    for (let n = 0; n < 8; n++) {
      const read = await call(request, tenantA, 'GET', `/api/global-picklists/${source.id}`);
      expect(resourceOf(read).attributes.values).toEqual(values);
    }
    expect(await readAttributes(request, tenantA, collection.name, item.id)).toMatchObject({ state: 'open', tags: ['closed'] });
  });
  test('controller-only PATCH is atomic', async ({ request }) => {
    expect((await patchField(request, collection, 'tags', { values: options, dependency: { field: 'state', mapping: { open: ['open'], closed: ['closed'] } } })).status).toBe(200);
    const item = await createRecord(request, tenantA, collection.name, { state: 'open', tags: ['open'] });
    reject(await patchRecord(request, tenantA, collection.name, item.id, { state: 'closed' }), 'picklist_dependency', 'tags');
    expect(await readAttributes(request, tenantA, collection.name, item.id)).toMatchObject({ state: 'open', tags: ['open'] });
    expect((await patchRecord(request, tenantA, collection.name, item.id, { state: 'closed', tags: [] })).status).toBe(200);
    reject(await postRecord(request, tenantA, collection.name, { tags: ['open'] }), 'picklist_dependency', 'tags');
  });
  test('defaults and malformed configuration', async ({ request }) => {
    const id = collection.fieldIds.state;
    expect((await call(request, tenantA, 'PATCH', `/api/fields/${id}`, { data: { type: 'fields', id, attributes: { defaultValue: 'open' } } })).status).toBe(200);
    const created = await createRecord(request, tenantA, collection.name, {});
    expect((await readAttributes(request, tenantA, collection.name, created.id)).state).toBe('open');
    const cleared = await createRecord(request, tenantA, collection.name, { state: null });
    expect((await readAttributes(request, tenantA, collection.name, cleared.id)).state).toBeNull();
    reject(await patchField(request, collection, 'tags', { values: [options[0], options[0]] }), 'VALIDATION_FAILED');
    reject(await patchField(request, collection, 'tags', { values: options, global: 'mixed' }), 'VALIDATION_FAILED');
  });
  test('native array membership', async ({ request }) => {
    const a = await createRecord(request, tenantA, collection.name, { tags: ['open', 'closed'] });
    await createRecord(request, tenantA, collection.name, { tags: ['closed'] });
    await createRecord(request, tenantA, collection.name, { tags: [] });
    for (const [operator, operand] of [['contains', 'open'], ['containsAll', '["open","closed"]'], ['eq', '["open","closed"]']]) {
      const reply = await call(request, tenantA, 'GET', `/api/${collection.name}?filter[tags][${operator}]=${encodeURIComponent(operand)}`);
      expect(reply.status, JSON.stringify(reply.body)).toBe(200);
      expect(resourcesOf(reply).map((item) => item.id)).toEqual([a.id]);
    }
    reject(await call(request, tenantA, 'GET', `/api/${collection.name}?filter[tags][starts]=op`), 'INVALID_QUERY');
  });
  test('referenced global cannot be deleted', async ({ request }) => {
    const source = await global(request);
    expect((await patchField(request, collection, 'state', { global: source.name })).status).toBe(200);
    const denied = await call(request, tenantA, 'DELETE', `/api/global-picklists/${source.id}`);
    expect(denied.status).toBe(409);
    expect(errorsOf(denied)).toEqual(expect.arrayContaining([expect.objectContaining({ code: 'IN_USE' })]));
    expect((await call(request, tenantA, 'GET', `/api/global-picklists/${source.id}`)).status).toBe(200);
    expect((await patchField(request, collection, 'state', { values: options })).status).toBe(200);
    expect((await call(request, tenantA, 'DELETE', `/api/global-picklists/${source.id}`)).status).toBe(204);
    globals.splice(globals.indexOf(source.id), 1);
  });
  test('tenant isolation and setup write permission', async ({ request }) => {
    expect(member, 'selected milestone requires MEMBER_TOKEN').not.toBeNull();
    expect(tenantB, 'selected milestone requires tenant B credentials').not.toBeNull();
    const source = await global(request);
    const foreign = await call(request, tenantB!, 'GET', `/api/global-picklists/${source.id}`);
    expect(foreign.status).toBe(404);
    const denied = await call(request, member!, 'PATCH', `/api/global-picklists/${source.id}`, {
      data: { type: 'global-picklists', id: source.id, attributes: { values: [] } },
    });
    expect(denied.status).toBe(403);
  });
});

test.describe('P8.36 picklist order', forSlice('p8/36'), () => {
  // R41, C3: the process order, not the stored text.
  test('a picklist sorts by option order, then unknown values, then null', async ({ request }) => {
    const stages = ['new', 'agreed', 'closed'].map((value) => ({ value, label: value, active: true }));
    const collection = await createUserCollection(request, tenantA, [
      { name: 'title', type: 'STRING' }, { name: 'stage', type: 'PICKLIST', picklist: { values: stages, restricted: false } },
    ], { name: uniqueName('acc_p836') }, { recordAccess: { canRead: true, canCreate: true, canEdit: true } });
    try {
      for (const stage of ['closed', 'other', null, 'agreed', 'another', 'new']) {
        await createRecord(request, tenantA, collection.name, { title: 'row', stage });
      }
      const sorted = async (query: string) => {
        const reply = await call(request, tenantA, 'GET', `/api/${collection.name}?${query}`);
        expect(reply.status, JSON.stringify(reply.body)).toBe(200);
        return resourcesOf(reply).map((row) => row.attributes.stage ?? null);
      };
      expect(await sorted('sort=stage')).toEqual(['new', 'agreed', 'closed', 'another', 'other', null]);
      expect((await sorted('sort=-stage')).filter((stage) => stage !== null)).toEqual(['other', 'another', 'closed', 'agreed', 'new']);
      // Pages keep the order.
      expect(await sorted('sort=stage&page[size]=2&page[number]=2')).toEqual(['closed', 'another']);
      const grouped = await call(request, tenantA, 'GET', `/api/${collection.name}/_aggregate?groupBy=stage`);
      expect(grouped.status, JSON.stringify(grouped.body)).toBe(200);
      const groups = resourceOf(grouped).attributes.groups as { key: { stage: string | null } }[];
      expect(groups.map((group) => group.key.stage)).toEqual(['new', 'agreed', 'closed', 'another', 'other', null]);
    } finally { await deleteCollection(request, tenantA, collection); }
  });
});
