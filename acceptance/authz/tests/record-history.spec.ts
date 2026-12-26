/** P2.30 record history through the API. See specs/p2/30-record-history.md. */
import { expect, test, type APIRequestContext, type PlaywrightWorkerArgs } from '@playwright/test';
import {
  ALL, NONE, READ, admin, call, createCollection, eventually, expectError, grantField, patch, post, remove,
  resourceOf, resourcesOf, show, uniqueName, userOn, type ApiResult, type UserCollection,
} from '../support/authz';
import { anonymous, cleanUp, grantGuest, ownedCollection, profileWith, setOwnerScope } from '../support/owner';
import { forSlice } from '../support/slices';
import { wire } from '../../support/wire';

const history = (collection: UserCollection, id: string) => `/api/${collection.name}/${id}/_history`;
const ABSENT = wire('rec', '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0101');

/** A refusal's body, without what differs per request, for comparing two refusals. */
function refusal(result: ApiResult, id: string): string {
  const volatile = new Set(['requestId', 'id', 'path']);
  return JSON.stringify(result.body, (key, value: unknown) => (volatile.has(key) ? undefined : value)).replaceAll(id, 'ID');
}

async function track(request: APIRequestContext, collection: UserCollection, on = true): Promise<void> {
  const written = await patch(request, admin, 'collections', collection.id, { trackHistory: on });
  expect(written.status, show(written)).toBe(200);
}

async function tracked(request: APIRequestContext, fields: readonly string[] = ['title', 'secretNote']): Promise<UserCollection> {
  const collection = await createCollection(request, fields, uniqueName('acc_p230'));
  await track(request, collection);
  return collection;
}

/** Creates a row and updates `title`, waiting until the flag has reached the writer. */
async function rowWithVersions(request: APIRequestContext, collection: UserCollection): Promise<string> {
  const created = await post(request, admin, collection.name, { title: 'one', secretNote: 'sentinel-old' });
  expect(created.status, show(created)).toBe(201);
  const id = resourceOf(created).id;
  await eventually('the first version exists', async () => resourcesOf(await call(request, admin, 'GET', history(collection, id))).length > 0);
  const updated = await patch(request, admin, collection.name, id, { title: 'two' });
  expect(updated.status, show(updated)).toBe(200);
  return id;
}

async function memberWith(
  playwright: PlaywrightWorkerArgs['playwright'],
  request: APIRequestContext,
  collection: UserCollection,
  crud = READ,
) {
  const profile = await profileWith(request, collection, crud);
  const user = await userOn(playwright, request, profile, 'history reader');
  return { ...user, profile };
}

test.describe('record history draft', forSlice('p2/30'), () => {
  test('an untracked collection answers an empty history', async ({ request }) => {
    const collection = await createCollection(request, ['title'], uniqueName('acc_p230'));
    try {
      const row = await post(request, admin, collection.name, { title: 'one' });
      const reply = await call(request, admin, 'GET', history(collection, resourceOf(row).id));
      expect(reply.status, show(reply)).toBe(200);
      expect(resourcesOf(reply)).toHaveLength(0);
    } finally { await cleanUp(request, { collections: [collection] }); }
  });

  test('create, update and delete each write a version, newest first', async ({ request }) => {
    const collection = await tracked(request);
    try {
      const id = await rowWithVersions(request, collection);
      const removed = await call(request, admin, 'DELETE', `/api/${collection.name}/${id}`);
      expect(removed.status, show(removed)).toBe(204);
      const versions = resourcesOf(await call(request, admin, 'GET', history(collection, id)));
      expect(versions.map((v) => v.attributes.versionNumber)).toEqual([3, 2, 1]);
      expect(versions.map((v) => v.attributes.changeType)).toEqual(['DELETED', 'UPDATED', 'CREATED']);
      expect(versions[1]?.attributes.changedFields).toEqual(['title']);
      expect(versions[1]?.attributes.snapshot).toMatchObject({ title: 'two' });
      expect(versions[0]?.attributes.changedFields).toEqual([]);
    } finally { await cleanUp(request, { collections: [collection] }); }
  });

  test('a no-op update writes none', async ({ request }) => {
    const collection = await tracked(request);
    try {
      const id = await rowWithVersions(request, collection);
      await patch(request, admin, collection.name, id, { title: 'two' });
      expect(resourcesOf(await call(request, admin, 'GET', history(collection, id)))).toHaveLength(2);
    } finally { await cleanUp(request, { collections: [collection] }); }
  });

  test('concurrent updates get consecutive numbers', async ({ request }) => {
    const collection = await tracked(request);
    try {
      const id = await rowWithVersions(request, collection);
      await Promise.all(Array.from({ length: 5 }, (_, n) => patch(request, admin, collection.name, id, { title: `t${n}` })));
      const numbers = resourcesOf(await call(request, admin, 'GET', `${history(collection, id)}?page[size]=50`))
        .map((v) => Number(v.attributes.versionNumber));
      expect(numbers).toEqual(Array.from({ length: numbers.length }, (_, n) => numbers.length - n));
    } finally { await cleanUp(request, { collections: [collection] }); }
  });

  test('turning tracking off keeps the versions readable', async ({ request }) => {
    const collection = await tracked(request);
    try {
      const id = await rowWithVersions(request, collection);
      await track(request, collection, false);
      expect(resourcesOf(await call(request, admin, 'GET', history(collection, id)))).toHaveLength(2);
    } finally { await cleanUp(request, { collections: [collection] }); }
  });

  test('history pages', async ({ request }) => {
    const collection = await tracked(request);
    try {
      const id = await rowWithVersions(request, collection);
      const first = await call(request, admin, 'GET', `${history(collection, id)}?page[size]=1`);
      expect(resourcesOf(first).map((v) => v.attributes.versionNumber)).toEqual([2]);
      expect(JSON.stringify(first.body.links)).toContain('page');
    } finally { await cleanUp(request, { collections: [collection] }); }
  });

  test('a caller without read gets 403 on every history route', async ({ playwright, request }) => {
    const collection = await tracked(request);
    const member = await memberWith(playwright, request, collection, NONE);
    try {
      const id = await rowWithVersions(request, collection);
      for (const url of [history(collection, id), `${history(collection, id)}/1`, `/api/${collection.name}/${id}/_diff?fromVersion=1&toVersion=2`]) {
        expectError(await call(request, member.client, 'GET', url), 403, 'FORBIDDEN');
      }
    } finally { await cleanUp(request, { users: [member.userId], collections: [collection], profiles: [member.profile] }); }
  });

  test('a row outside owner scope answers as a missing record', async ({ playwright, request }) => {
    const collection = await ownedCollection(request, 'ALL');
    const member = await memberWith(playwright, request, collection);
    try {
      await track(request, collection);
      const row = await post(request, admin, collection.name, { title: 'of admin' });
      const id = resourceOf(row).id;
      await eventually('the version exists', async () => resourcesOf(await call(request, admin, 'GET', history(collection, id))).length > 0);
      const foreign = await call(request, member.client, 'GET', history(collection, id));
      const missing = await call(request, member.client, 'GET', history(collection, wire('rec', '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0101')));
      expectError(foreign, 404, 'NOT_FOUND');
      expect(foreign.status).toBe(missing.status);
    } finally { await cleanUp(request, { users: [member.userId], collections: [collection], profiles: [member.profile] }); }
  });

  test("a deleted record's history needs an all-row scope", async ({ playwright, request }) => {
    const collection = await ownedCollection(request, 'ALL');
    const member = await memberWith(playwright, request, collection, ALL);
    try {
      await track(request, collection);
      const row = await post(request, member.client, collection.name, { title: 'mine' });
      const id = resourceOf(row).id;
      await eventually('the version exists', async () => resourcesOf(await call(request, member.client, 'GET', history(collection, id))).length > 0);
      await call(request, member.client, 'DELETE', `/api/${collection.name}/${id}`);
      expectError(await call(request, member.client, 'GET', history(collection, id)), 404, 'NOT_FOUND');
      expect((await call(request, admin, 'GET', history(collection, id))).status).toBe(200);
    } finally { await cleanUp(request, { users: [member.userId], collections: [collection], profiles: [member.profile] }); }
  });

  test('a hidden field is absent from snapshot, changedFields and diff', async ({ playwright, request }) => {
    const collection = await tracked(request);
    const member = await memberWith(playwright, request, collection);
    try {
      await grantField(request, member.profile, collection.fieldIds.secretNote!, 'HIDDEN');
      const id = await rowWithVersions(request, collection);
      await patch(request, admin, collection.name, id, { secretNote: 'sentinel-new' });
      await eventually('the restriction reaches the reader', async () => {
        const reply = await call(request, member.client, 'GET', history(collection, id));
        return reply.status === 200 && !JSON.stringify(reply.body).includes('sentinel');
      });
      const urls = [`${history(collection, id)}/3`, `/api/${collection.name}/${id}/_diff?fromVersion=1&toVersion=3`, `/api/${collection.name}/${id}/_diff?fromVersion=1&toVersion=current`];
      for (const url of [history(collection, id), ...urls]) {
        const reply = await call(request, member.client, 'GET', url);
        expect(reply.status, show(reply)).toBe(200);
        expect(JSON.stringify(reply.body)).not.toContain('sentinel');
        expect(JSON.stringify(reply.body)).not.toContain('secretNote');
      }
    } finally { await cleanUp(request, { users: [member.userId], collections: [collection], profiles: [member.profile] }); }
  });

  test('hiding updatedBy hides changedBy', async ({ playwright, request }) => {
    const collection = await tracked(request);
    const member = await memberWith(playwright, request, collection);
    try {
      const fields = await call(request, admin, 'GET', `/api/fields?filter[collectionId][eq]=${collection.id}&filter[name][eq]=updatedBy`);
      await grantField(request, member.profile, resourcesOf(fields)[0]!.id, 'HIDDEN');
      const id = await rowWithVersions(request, collection);
      await eventually('changedBy is projected', async () => {
        const rows = resourcesOf(await call(request, member.client, 'GET', history(collection, id)));
        const later = rows.filter((v) => v.attributes.changeType !== 'CREATED');
        return later.length > 0 && later.every((v) => !('changedBy' in v.attributes));
      });
    } finally { await cleanUp(request, { users: [member.userId], collections: [collection], profiles: [member.profile] }); }
  });

  test('a field hidden after it was written is absent from old versions', async ({ playwright, request }) => {
    const collection = await tracked(request);
    const member = await memberWith(playwright, request, collection);
    try {
      const id = await rowWithVersions(request, collection);
      expect(JSON.stringify((await call(request, member.client, 'GET', history(collection, id))).body)).toContain('sentinel-old');
      await grantField(request, member.profile, collection.fieldIds.secretNote!, 'HIDDEN');
      await eventually('old versions are projected', async () => !JSON.stringify((await call(request, member.client, 'GET', history(collection, id))).body).includes('sentinel-old'));
    } finally { await cleanUp(request, { users: [member.userId], collections: [collection], profiles: [member.profile] }); }
  });

  // A tenant field's name is immutable, so a rename reaches history only through a package (kn-core
  // `kernel_field_api_rename_preserves_identity_history_and_references`); keys are field ids (C3).
  test('a field name is immutable, so its history keeps the name', async ({ request }) => {
    const collection = await tracked(request);
    try {
      const id = await rowWithVersions(request, collection);
      const renamed = await patch(request, admin, 'fields', collection.fieldIds.secretNote!, { name: 'renamedNote' });
      expectError(renamed, 400, 'immutable');
      const [, first] = resourcesOf(await call(request, admin, 'GET', history(collection, id)));
      expect(first?.attributes.snapshot).toMatchObject({ secretNote: 'sentinel-old' });
    } finally { await cleanUp(request, { collections: [collection] }); }
  });

  test("a deleted field's name reused by a new field shows no old value", async ({ request }) => {
    const collection = await tracked(request);
    try {
      const id = await rowWithVersions(request, collection);
      const removed = await call(request, admin, 'DELETE', `/api/fields/${collection.fieldIds.secretNote}?confirmDestructive=true`);
      expect(removed.status, show(removed)).toBe(204);
      const added = await post(request, admin, 'fields', { collectionId: collection.id, name: 'secretNote', displayName: 'secretNote', fieldType: 'STRING' });
      expect(added.status, show(added)).toBe(201);
      await eventually('the old value is unreachable', async () => {
        const reply = await call(request, admin, 'GET', history(collection, id));
        return reply.status === 200 && !JSON.stringify(reply.body).includes('sentinel-old');
      });
      await patch(request, admin, collection.name, id, { secretNote: 'sentinel-new' });
      const [newest] = resourcesOf(await call(request, admin, 'GET', history(collection, id)));
      expect(newest?.attributes.snapshot).toMatchObject({ secretNote: 'sentinel-new' });
    } finally { await cleanUp(request, { collections: [collection] }); }
  });

  test('a guest gets 401 on history', async ({ request }) => {
    const collection = await tracked(request);
    try {
      const id = await rowWithVersions(request, collection);
      const grant = await grantGuest(request, collection, READ);
      try {
        for (const url of [history(collection, id), `${history(collection, id)}/1`, `/api/${collection.name}/${id}/_diff?fromVersion=1&toVersion=2`, `/api/${collection.name}/_history`]) {
          expectError(await call(request, anonymous, 'GET', url), 401, 'UNAUTHORIZED');
        }
        expectError(await call(request, anonymous, 'POST', `/api/${collection.name}/${id}/_revert`, { data: { type: 'metadata-reverts', attributes: { version: 1 } } }), 401, 'UNAUTHORIZED');
      } finally { await remove(request, admin, 'profile-object-permissions', grant); }
    } finally { await cleanUp(request, { collections: [collection] }); }
  });

  test('the deleter is the author of a delete', async ({ playwright, request }) => {
    const collection = await tracked(request);
    const member = await memberWith(playwright, request, collection, ALL);
    try {
      const id = await rowWithVersions(request, collection);
      const removed = await call(request, member.client, 'DELETE', `/api/${collection.name}/${id}`);
      expect(removed.status, show(removed)).toBe(204);
      const [newest] = resourcesOf(await call(request, admin, 'GET', history(collection, id)));
      expect(newest?.attributes.changedBy).toBe(member.userId);
    } finally { await cleanUp(request, { users: [member.userId], collections: [collection], profiles: [member.profile] }); }
  });

  test('a deleted record is found through the collection history', async ({ request }) => {
    const collection = await tracked(request);
    try {
      const id = await rowWithVersions(request, collection);
      await call(request, admin, 'DELETE', `/api/${collection.name}/${id}`);
      const found = await call(request, admin, 'GET', `/api/${collection.name}/_history?filter[changeType][eq]=DELETED`);
      expect(found.status, show(found)).toBe(200);
      expect(resourcesOf(found).map((v) => v.attributes.changeType)).toEqual(['DELETED']);
    } finally { await cleanUp(request, { collections: [collection] }); }
  });

  test('a narrowed reader gets 403 there', async ({ playwright, request }) => {
    const collection = await ownedCollection(request, 'ALL');
    const member = await memberWith(playwright, request, collection);
    try {
      await track(request, collection);
      expectError(await call(request, member.client, 'GET', `/api/${collection.name}/_history`), 403, 'FORBIDDEN');
    } finally { await cleanUp(request, { users: [member.userId], collections: [collection], profiles: [member.profile] }); }
  });

  test('a new owner reads the history and the old owner gets 404', async ({ playwright, request }) => {
    const collection = await createCollection(request, ['title'], uniqueName('acc_p230'));
    const profile = await profileWith(request, collection, ALL);
    const a = await userOn(playwright, request, profile, 'member A');
    const b = await userOn(playwright, request, profile, 'member B');
    try {
      const field = await post(request, admin, 'fields', { collectionId: collection.id, name: 'owner', displayName: 'owner', fieldType: 'LOOKUP', referenceTarget: 'users' });
      expect(field.status, show(field)).toBe(201);
      await setOwnerScope(request, collection, 'ALL', 'owner');
      await track(request, collection);
      const row = await post(request, a.client, collection.name, { title: 'of A' });
      const id = resourceOf(row).id;
      await eventually('the version exists', async () => resourcesOf(await call(request, a.client, 'GET', history(collection, id))).length > 0);
      const moved = await call(request, admin, 'PATCH', `/api/${collection.name}/${id}`, {
        data: { type: collection.name, id, attributes: {}, relationships: { owner: { data: { type: 'users', id: b.userId } } } },
      });
      expect(moved.status, show(moved)).toBe(200);
      expectError(await call(request, a.client, 'GET', history(collection, id)), 404, 'NOT_FOUND');
      expect(JSON.stringify((await call(request, b.client, 'GET', history(collection, id))).body)).toContain('of A');
    } finally { await cleanUp(request, { users: [a.userId, b.userId], collections: [collection], profiles: [profile] }); }
  });

  test('a version with only hidden changes stays listed, empty', async ({ playwright, request }) => {
    const collection = await tracked(request);
    const member = await memberWith(playwright, request, collection);
    try {
      await grantField(request, member.profile, collection.fieldIds.secretNote!, 'HIDDEN');
      const id = await rowWithVersions(request, collection);
      await patch(request, admin, collection.name, id, { secretNote: 'sentinel-new' });
      await eventually('the row is listed with nothing visible', async () => {
        const [newest] = resourcesOf(await call(request, member.client, 'GET', history(collection, id)));
        return newest?.attributes.versionNumber === 3 && JSON.stringify(newest.attributes.changedFields) === '[]';
      });
    } finally { await cleanUp(request, { users: [member.userId], collections: [collection], profiles: [member.profile] }); }
  });

  test('hiding updatedAt hides the time', async ({ playwright, request }) => {
    const collection = await tracked(request);
    const member = await memberWith(playwright, request, collection);
    try {
      const fields = await call(request, admin, 'GET', `/api/fields?filter[collectionId][eq]=${collection.id}&filter[name][eq]=updatedAt`);
      await grantField(request, member.profile, resourcesOf(fields)[0]!.id, 'HIDDEN');
      const id = await rowWithVersions(request, collection);
      await eventually('the time is projected', async () => {
        const rows = resourcesOf(await call(request, member.client, 'GET', history(collection, id)));
        const later = rows.filter((v) => v.attributes.changeType !== 'CREATED');
        return later.length > 0 && later.every((v) => !('createdAt' in v.attributes));
      });
    } finally { await cleanUp(request, { users: [member.userId], collections: [collection], profiles: [member.profile] }); }
  });

  test('an API write is API', async ({ request }) => {
    const collection = await tracked(request);
    try {
      const id = await rowWithVersions(request, collection);
      const rows = resourcesOf(await call(request, admin, 'GET', history(collection, id)));
      expect(rows.map((v) => v.attributes.changeSource)).toEqual(['API', 'API']);
    } finally { await cleanUp(request, { collections: [collection] }); }
  });

  test("a currency field's code keeps its history", async ({ request }) => {
    const collection = await tracked(request, ['title']);
    try {
      const field = await post(request, admin, 'fields', { collectionId: collection.id, name: 'price', displayName: 'price', fieldType: 'MONEY' });
      expect(field.status, show(field)).toBe(201);
      const row = await post(request, admin, collection.name, { title: 'one', price: { amount: '100.00', currency: 'USD' } });
      expect(row.status, show(row)).toBe(201);
      const id = resourceOf(row).id;
      await eventually('the version exists', async () => resourcesOf(await call(request, admin, 'GET', history(collection, id))).length > 0);
      const updated = await patch(request, admin, collection.name, id, { price: { amount: '100.00', currency: 'EUR' } });
      expect(updated.status, show(updated)).toBe(200);
      const [newest, original] = resourcesOf(await call(request, admin, 'GET', history(collection, id)));
      expect(newest?.attributes.changedFields).toEqual(['price']);
      expect(newest?.attributes.snapshot).toMatchObject({ price: { amount: '100.00', currency: 'EUR' } });
      expect(original?.attributes.snapshot).toMatchObject({ price: { amount: '100.00', currency: 'USD' } });
    } finally { await cleanUp(request, { collections: [collection] }); }
  });

  test('a lookup value in a snapshot is the raw id', async ({ request }) => {
    const target = await createCollection(request, ['title'], uniqueName('acc_p230t'));
    const collection = await tracked(request, ['title']);
    try {
      const field = await post(request, admin, 'fields', { collectionId: collection.id, name: 'ref', displayName: 'ref', fieldType: 'LOOKUP', referenceTarget: target.name });
      expect(field.status, show(field)).toBe(201);
      const linked = await post(request, admin, target.name, { title: 'target' });
      const targetId = resourceOf(linked).id;
      const row = await call(request, admin, 'POST', `/api/${collection.name}`, {
        data: { type: collection.name, attributes: { title: 'one' }, relationships: { ref: { data: { type: target.name, id: targetId } } } },
      });
      expect(row.status, show(row)).toBe(201);
      const id = resourceOf(row).id;
      await eventually('the version holds the raw id', async () => {
        const [newest] = resourcesOf(await call(request, admin, 'GET', history(collection, id)));
        return JSON.stringify(newest?.attributes.snapshot ?? {}).includes(targetId);
      });
    } finally { await cleanUp(request, { collections: [collection, target] }); }
  });

  test('a foreign and a missing record answer alike on every route', async ({ playwright, request }) => {
    const collection = await ownedCollection(request, 'ALL', true, ['title', 'secretNote']);
    const member = await memberWith(playwright, request, collection);
    try {
      await track(request, collection);
      const id = await rowWithVersions(request, collection);
      const absent = wire(collection.idPrefix, '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0101');
      for (const route of ['_history', '_history/1', '_diff?fromVersion=1&toVersion=2']) {
        const foreign = await call(request, member.client, 'GET', `/api/${collection.name}/${id}/${route}`);
        const missing = await call(request, member.client, 'GET', `/api/${collection.name}/${absent}/${route}`);
        expectError(foreign, 404, 'NOT_FOUND');
        expect(refusal(foreign, id), route).toBe(refusal(missing, absent));
      }
    } finally { await cleanUp(request, { users: [member.userId], collections: [collection], profiles: [member.profile] }); }
  });

  test('revert is no oracle for a scoped editor', async ({ playwright, request }) => {
    const collection = await ownedCollection(request, 'ALL', true, ['title', 'secretNote']);
    const member = await memberWith(playwright, request, collection, ALL);
    const send = (id: string, version: number) => call(request, member.client, 'POST', `/api/${collection.name}/${id}/_revert`, {
      data: { type: 'metadata-reverts', attributes: { version } },
    });
    try {
      await track(request, collection);
      const id = await rowWithVersions(request, collection);
      const [real, absent] = [await send(id, 1), await send(id, 99)];
      expect(real.status, show(real)).toBe(404);
      expect(refusal(real, id)).toBe(refusal(absent, id));
    } finally { await cleanUp(request, { users: [member.userId], collections: [collection], profiles: [member.profile] }); }
  });

  test('hiding createdBy hides the creator of version 1', async ({ playwright, request }) => {
    const collection = await tracked(request);
    const member = await memberWith(playwright, request, collection);
    try {
      const fields = await call(request, admin, 'GET', `/api/fields?filter[collectionId][eq]=${collection.id}&filter[name][eq]=createdBy`);
      await grantField(request, member.profile, resourcesOf(fields)[0]!.id, 'HIDDEN');
      const id = await rowWithVersions(request, collection);
      await eventually('version 1 hides its author', async () => {
        const rows = resourcesOf(await call(request, member.client, 'GET', history(collection, id)));
        const first = rows.find((v) => v.attributes.versionNumber === 1);
        return first !== undefined && !('changedBy' in first.attributes) && !('updatedBy' in (first.attributes.snapshot as object));
      });
    } finally { await cleanUp(request, { users: [member.userId], collections: [collection], profiles: [member.profile] }); }
  });

  test('the collection history obeys field grants', async ({ playwright, request }) => {
    const collection = await tracked(request);
    const member = await memberWith(playwright, request, collection);
    try {
      await grantField(request, member.profile, collection.fieldIds.secretNote!, 'HIDDEN');
      await rowWithVersions(request, collection);
      await eventually('the wide list hides the field', async () => {
        const reply = await call(request, member.client, 'GET', `/api/${collection.name}/_history`);
        return reply.status === 200 && resourcesOf(reply).length > 0 && !JSON.stringify(reply.body).includes('sentinel-old');
      });
    } finally { await cleanUp(request, { users: [member.userId], collections: [collection], profiles: [member.profile] }); }
  });

  test('the collection history refuses other filters, sort and config collections', async ({ request }) => {
    const collection = await tracked(request);
    try {
      const url = `/api/${collection.name}/_history`;
      expect((await call(request, admin, 'GET', `${url}?filter[changedBy][eq]=${ABSENT}`)).status).toBe(400);
      expect((await call(request, admin, 'GET', `${url}?sort=createdAt`)).status).toBe(400);
      expectError(await call(request, admin, 'GET', '/api/profiles/_history'), 404, 'NOT_FOUND');
    } finally { await cleanUp(request, { collections: [collection] }); }
  });

  test('a system collection has no history', async ({ request }) => {
    const me = await call(request, admin, 'GET', '/api/me');
    expectError(await call(request, admin, 'GET', `/api/users/${resourceOf(me).id}/_history`), 404, 'NOT_FOUND');
  });

  test('a record older than tracking starts at UPDATED', async ({ request }) => {
    const collection = await createCollection(request, ['title'], uniqueName('acc_p230'));
    try {
      const id = resourceOf(await post(request, admin, collection.name, { title: 'one' })).id;
      await track(request, collection);
      await eventually('the update writes a version', async () => {
        await patch(request, admin, collection.name, id, { title: uniqueName('t') });
        return resourcesOf(await call(request, admin, 'GET', history(collection, id))).length > 0;
      });
      const rows = resourcesOf(await call(request, admin, 'GET', history(collection, id)));
      expect(rows.at(-1)?.attributes).toMatchObject({ versionNumber: 1, changeType: 'UPDATED' });
    } finally { await cleanUp(request, { collections: [collection] }); }
  });

  test('a diff to current on a deleted record is 404', async ({ request }) => {
    const collection = await tracked(request);
    try {
      const id = await rowWithVersions(request, collection);
      await call(request, admin, 'DELETE', `/api/${collection.name}/${id}`);
      expectError(await call(request, admin, 'GET', `/api/${collection.name}/${id}/_diff?fromVersion=1&toVersion=current`), 404, 'NOT_FOUND');
    } finally { await cleanUp(request, { collections: [collection] }); }
  });

  test('revert on a data record is 404', async ({ request }) => {
    const collection = await tracked(request);
    try {
      const id = await rowWithVersions(request, collection);
      const reply = await call(request, admin, 'POST', `/api/${collection.name}/${id}/_revert`, { data: { type: 'metadata-reverts', attributes: { version: 1 } } });
      expect(reply.status, show(reply)).toBe(404);
    } finally { await cleanUp(request, { collections: [collection] }); }
  });

  test('/api/record-versions is not served', async ({ request }) => {
    expect((await call(request, admin, 'GET', '/api/record-versions')).status).toBe(404);
  });
});

