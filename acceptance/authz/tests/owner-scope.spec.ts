/** P2.25 draft executable contract. Not implemented or runtime evidence. See specs/p2/25-owner-scope-caller-guest.md. */
import { expect, test, type APIRequestContext, type PlaywrightWorkerArgs } from '@playwright/test';
import {
  ALL, READ, admin, call, createCollection, eventually, expectError, grantField, grantObject, grantSystem, patch, post, remove,
  resourceOf, resourcesOf, show, uniqueName, userOn, type ApiResult, type Client, type UserCollection,
} from '../support/authz';
import { cleanUp, ownedCollection, profileWith, setOwnerScope } from '../support/owner';
import { forSlice } from '../support/slices';
import { wire, withCollectionPrefix } from '../../support/wire';

const path = (collection: UserCollection) => `/api/${collection.name}`;

/** The refusal of a row the caller cannot tell from a missing one. */
function expectMissing(result: ApiResult, id: string): void {
  expectError(result, 404, 'NOT_FOUND');
  const detail = JSON.stringify(result.body).replace(id, '<id>');
  expect(detail).not.toContain('owner');
}

async function twoMembers(
  playwright: PlaywrightWorkerArgs['playwright'],
  request: APIRequestContext,
  ownerScopeReads = true,
) {
  const collection = await ownedCollection(request, 'ALL', ownerScopeReads);
  const profile = await profileWith(request, collection, ALL);
  const a = await userOn(playwright, request, profile, 'member A');
  const b = await userOn(playwright, request, profile, 'member B');
  const created = await post(request, a.client, collection.name, { title: 'of A' });
  expect(created.status, show(created)).toBe(201);
  return {
    collection, profile, a, b, rowOfA: resourceOf(created).id,
    cleanup: () => cleanUp(request, { users: [a.userId, b.userId], collections: [collection], profiles: [profile] }),
  };
}

/** Adds a LOOKUP to users named `owner` and makes it the collection's owner field. */
async function lookupOwner(request: APIRequestContext, collection: UserCollection): Promise<void> {
  const field = await post(request, admin, 'fields', {
    collectionId: collection.id, name: 'owner', displayName: 'owner', fieldType: 'LOOKUP', referenceTarget: 'users',
  });
  expect(field.status, show(field)).toBe(201);
  await setOwnerScope(request, collection, 'ALL', 'owner');
}

const ownerRelationship = (id: string | null) => ({
  owner: { data: id === null ? null : { type: 'users', id } },
});

function writeOwner(request: APIRequestContext, client: Client, collection: UserCollection, id: string | undefined, owner: string | null) {
  const data = {
    type: collection.name, ...(id === undefined ? {} : { id }),
    attributes: { title: 'row' }, relationships: ownerRelationship(owner),
  };
  return id === undefined
    ? call(request, client, 'POST', path(collection), { data })
    : call(request, client, 'PATCH', `${path(collection)}/${id}`, { data });
}

test.describe('owner scope draft', forSlice('p2/25'), () => {
  test('a member lists only their own rows and the total counts only those', async ({ playwright, request }) => {
    const f = await twoMembers(playwright, request);
    try {
      const other = await post(request, f.b.client, f.collection.name, { title: 'of B' });
      expect(other.status, show(other)).toBe(201);
      const list = await call(request, f.a.client, 'GET', path(f.collection));
      expect(list.status, show(list)).toBe(200);
      expect(resourcesOf(list).map((row) => row.id)).toEqual([f.rowOfA]);
      expect(JSON.stringify(list.body.meta)).toContain('"total":1');
    } finally { await f.cleanup(); }
  });

  test("another member's row answers as a missing row on get, update and delete", async ({ playwright, request }) => {
    const f = await twoMembers(playwright, request);
    try {
      const missing = wire('rec', '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0101');
      for (const id of [f.rowOfA, missing]) {
        const url = `${path(f.collection)}/${id}`;
        expectMissing(await call(request, f.b.client, 'GET', url), id);
        expectMissing(await patch(request, f.b.client, f.collection.name, id, { title: 'taken' }), id);
        expectMissing(await call(request, f.b.client, 'DELETE', url), id);
      }
      const stored = await call(request, f.a.client, 'GET', `${path(f.collection)}/${f.rowOfA}`);
      expect(resourceOf(stored).attributes.title).toBe('of A');
    } finally { await f.cleanup(); }
  });

  test("a stale If-Match on another member's row is 404, not a conflict", async ({ playwright, request }) => {
    const f = await twoMembers(playwright, request);
    try {
      const url = `${f.b.client.base}${path(f.collection)}/${f.rowOfA}`;
      const reply = await request.fetch(url, {
        method: 'DELETE',
        headers: { Authorization: `Bearer ${f.b.client.token}`, Accept: 'application/vnd.api+json', 'If-Match': '"stale"' },
        failOnStatusCode: false,
      });
      expect(reply.status()).toBe(404);
    } finally { await f.cleanup(); }
  });

  test('VIEW_ALL_DATA reads every row but writes only its own', async ({ playwright, request }) => {
    const f = await twoMembers(playwright, request);
    const reader = await profileWith(request, f.collection, ALL);
    await grantSystem(request, reader, 'VIEW_ALL_DATA');
    const user = await userOn(playwright, request, reader, 'all-data reader');
    try {
      const read = await call(request, user.client, 'GET', `${path(f.collection)}/${f.rowOfA}`);
      expect(read.status, show(read)).toBe(200);
      expectMissing(await patch(request, user.client, f.collection.name, f.rowOfA, { title: 'no' }), f.rowOfA);
    } finally {
      await cleanUp(request, { users: [user.userId], profiles: [reader] });
      await f.cleanup();
    }
  });

  test('MODIFY_ALL_DATA writes every row', async ({ playwright, request }) => {
    const f = await twoMembers(playwright, request);
    try {
      const written = await patch(request, admin, f.collection.name, f.rowOfA, { title: 'by admin' });
      expect(written.status, show(written)).toBe(200);
      const removed = await call(request, admin, 'DELETE', `${path(f.collection)}/${f.rowOfA}`);
      expect(removed.status, show(removed)).toBe(204);
    } finally { await f.cleanup(); }
  });

  test('a write outside the read scope answers type and id', async ({ playwright, request }) => {
    const f = await twoMembers(playwright, request);
    const profile = await profileWith(request, f.collection, ALL);
    await grantSystem(request, profile, 'MODIFY_ALL_DATA');
    const writer = await userOn(playwright, request, profile, 'writer');
    try {
      const written = await patch(request, writer.client, f.collection.name, f.rowOfA, {});
      expect(written.status, show(written)).toBe(200);
      const resource = resourceOf(written);
      expect(resource.id).toBe(f.rowOfA);
      expect(resource.attributes ?? {}).toEqual({});
    } finally {
      await cleanUp(request, { users: [writer.userId], profiles: [profile] });
      await f.cleanup();
    }
  });

  test('a read-only owner field refuses reassignment', async ({ playwright, request }) => {
    const collection = await createCollection(request, ['title'], uniqueName('acc_p225'));
    const profile = await profileWith(request, collection, ALL);
    await grantSystem(request, profile, 'MODIFY_ALL_DATA');
    await grantSystem(request, profile, 'VIEW_ALL_DATA');
    const editor = await userOn(playwright, request, profile, 'editor');
    try {
      const field = await post(request, admin, 'fields', { collectionId: collection.id, name: 'owner', displayName: 'owner', fieldType: 'LOOKUP', referenceTarget: 'users' });
      expect(field.status, show(field)).toBe(201);
      await grantField(request, profile, resourceOf(field).id, 'READ_ONLY');
      await setOwnerScope(request, collection, 'ALL', 'owner');
      const row = await post(request, admin, collection.name, { title: 'one' });
      const id = resourceOf(row).id;
      const moved = await call(request, editor.client, 'PATCH', `/api/${collection.name}/${id}`, {
        data: { type: collection.name, id, attributes: {}, relationships: { owner: { data: { type: 'users', id: editor.userId } } } },
      });
      expect(moved.status, show(moved)).toBe(403);
    } finally { await cleanUp(request, { users: [editor.userId], collections: [collection], profiles: [profile] }); }
  });

  test('with reads open, members list every row and change only their own', async ({ playwright, request }) => {
    const f = await twoMembers(playwright, request, false);
    try {
      const list = await call(request, f.b.client, 'GET', path(f.collection));
      expect(resourcesOf(list).map((row) => row.id)).toContain(f.rowOfA);
      expectMissing(await patch(request, f.b.client, f.collection.name, f.rowOfA, { title: 'no' }), f.rowOfA);
    } finally { await f.cleanup(); }
  });

  test('a row with no owner is outside every scoped caller\'s scope', async ({ playwright, request }) => {
    const collection = await createCollection(request, ['title'], uniqueName('acc_p225'));
    const profile = await profileWith(request, collection, ALL);
    const user = await userOn(playwright, request, profile, 'member');
    try {
      await lookupOwner(request, collection);
      const unowned = await writeOwner(request, admin, collection, undefined, null);
      expect(unowned.status, show(unowned)).toBe(201);
      const id = resourceOf(unowned).id;
      expectMissing(await call(request, user.client, 'GET', `${path(collection)}/${id}`), id);
      expectMissing(await patch(request, user.client, collection.name, id, { title: 'no' }), id);
    } finally { await cleanUp(request, { users: [user.userId], collections: [collection], profiles: [profile] }); }
  });

  test('a LOOKUP owner: the creator is stamped, a different owner is refused, a change or clear is refused, an admin reassigns', async ({ playwright, request }) => {
    const collection = await createCollection(request, ['title'], uniqueName('acc_p225'));
    const profile = await profileWith(request, collection, ALL);
    const a = await userOn(playwright, request, profile, 'member A');
    const b = await userOn(playwright, request, profile, 'member B');
    try {
      await lookupOwner(request, collection);
      const stamped = await post(request, a.client, collection.name, { title: 'mine' });
      expect(stamped.status, show(stamped)).toBe(201);
      const id = resourceOf(stamped).id;
      const row = await call(request, a.client, 'GET', `${path(collection)}/${id}`);
      expect(JSON.stringify(row.body)).toContain(a.userId);

      expectError(await writeOwner(request, a.client, collection, undefined, b.userId), 400, 'OWNER_MISMATCH');
      expectError(await writeOwner(request, a.client, collection, id, b.userId), 400, 'OWNER_IMMUTABLE');
      expectError(await writeOwner(request, a.client, collection, id, null), 400, 'OWNER_IMMUTABLE');
      const same = await writeOwner(request, a.client, collection, id, a.userId);
      expect(same.status, show(same)).toBe(200);

      const moved = await writeOwner(request, admin, collection, id, b.userId);
      expect(moved.status, show(moved)).toBe(200);
      expectMissing(await call(request, a.client, 'GET', `${path(collection)}/${id}`), id);
      expect((await call(request, b.client, 'GET', `${path(collection)}/${id}`)).status).toBe(200);
    } finally { await cleanUp(request, { users: [a.userId, b.userId], collections: [collection], profiles: [profile] }); }
  });

  test('an owner field must be createdBy or a LOOKUP to users', async ({ request }) => {
    const collection = await createCollection(request, ['title'], uniqueName('acc_p225'));
    try {
      expect((await patch(request, admin, 'collections', collection.id, { ownerField: 'updatedBy', ownerScope: 'ALL' })).status).toBe(400);
      expectError(await patch(request, admin, 'collections', collection.id, { ownerField: 'title', ownerScope: 'ALL' }), 400, 'INVALID_OWNER_FIELD');
      expectError(await patch(request, admin, 'collections', collection.id, { ownerField: 'createdBy', ownerScope: 'SOME' }), 400, 'INVALID_OWNER_SCOPE');
      expectError(await patch(request, admin, 'collections', collection.id, { ownerField: 'createdBy', ownerScope: 'all' }), 400, 'INVALID_OWNER_SCOPE');
    } finally { await cleanUp(request, { collections: [collection] }); }
  });

  test('a collection can be created owner-scoped in one request', async ({ request }) => {
    const name = uniqueName('acc_p225');
    const created = await withCollectionPrefix(name, (idPrefix) => post(request, admin, 'collections', { name, displayName: name, idPrefix, ownerField: 'createdBy', ownerScope: 'ALL' }));
    expect(created.status, show(created)).toBe(201);
    await remove(request, admin, 'collections', resourceOf(created).id);
  });

  test('an owner field cannot be retyped or deactivated', async ({ request }) => {
    const collection = await createCollection(request, ['title'], uniqueName('acc_p225'));
    try {
      const field = await post(request, admin, 'fields', { collectionId: collection.id, name: 'owner', displayName: 'owner', fieldType: 'LOOKUP', referenceTarget: 'users' });
      expect(field.status, show(field)).toBe(201);
      await setOwnerScope(request, collection, 'ALL', 'owner');
      const id = resourceOf(field).id;
      expect((await patch(request, admin, 'fields', id, { active: false })).status).toBe(400);
      expect((await patch(request, admin, 'fields', id, { fieldType: 'STRING' })).status).toBe(400);
    } finally { await cleanUp(request, { collections: [collection] }); }
  });

  test('a child cannot be hung on a foreign parent', async ({ playwright, request }) => {
    const f = await twoMembers(playwright, request);
    const child = await createCollection(request, ['title'], uniqueName('acc_p225c'));
    const profile = await profileWith(request, child, ALL);
    const hanger = await userOn(playwright, request, profile, 'hanger');
    try {
      await grantObject(request, profile, f.collection.id, READ);
      const field = await post(request, admin, 'fields', { collectionId: child.id, name: 'parent', displayName: 'parent', fieldType: 'MASTER_DETAIL', referenceTarget: f.collection.name });
      expect(field.status, show(field)).toBe(201);
      const send = (id: string) => call(request, hanger.client, 'POST', path(child), {
        data: { type: child.name, attributes: { title: 'x' }, relationships: { parent: { data: { type: f.collection.name, id } } } },
      });
      const absent = wire(f.collection.idPrefix, '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0101');
      const [foreign, missing] = [await send(f.rowOfA), await send(absent)];
      expect(foreign.status, show(foreign)).toBe(400);
      expect(JSON.stringify(foreign.body).replaceAll(f.rowOfA, 'ID').replace(/"requestId":"[^"]*"/, ''))
        .toBe(JSON.stringify(missing.body).replaceAll(absent, 'ID').replace(/"requestId":"[^"]*"/, ''));
    } finally {
      await cleanUp(request, { users: [hanger.userId], collections: [child], profiles: [profile] });
      await f.cleanup();
    }
  });

  test('an owner field cannot be deleted', async ({ request }) => {
    const collection = await createCollection(request, ['title'], uniqueName('acc_p225'));
    try {
      await lookupOwner(request, collection);
      const fields = await call(request, admin, 'GET', `/api/fields?filter[collectionId][eq]=${collection.id}&filter[name][eq]=owner`);
      const refused = await call(request, admin, 'DELETE', `/api/fields/${resourcesOf(fields)[0]!.id}?confirmDestructive=true`);
      // C19 refuses the change under R11, with R11's answer.
      expect(refused.status, show(refused)).toBe(400);
      expect(JSON.stringify(refused.body)).toContain('INVALID_OWNER_FIELD');
    } finally { await cleanUp(request, { collections: [collection] }); }
  });

  test('turning a scope on narrows an existing token', async ({ playwright, request }) => {
    const collection = await createCollection(request, ['title'], uniqueName('acc_p225'));
    const profile = await profileWith(request, collection, ALL);
    const user = await userOn(playwright, request, profile, 'member');
    try {
      const row = await post(request, admin, collection.name, { title: 'of admin' });
      expect(row.status, show(row)).toBe(201);
      const url = `${path(collection)}/${resourceOf(row).id}`;
      expect((await call(request, user.client, 'GET', url)).status).toBe(200);
      await setOwnerScope(request, collection, 'ALL');
      await eventually('the scope reaches the caller', async () => (await call(request, user.client, 'GET', url)).status === 404);
      await setOwnerScope(request, collection, 'NONE');
      await eventually('the scope leaves the caller', async () => (await call(request, user.client, 'GET', url)).status === 200);
    } finally { await cleanUp(request, { users: [user.userId], collections: [collection], profiles: [profile] }); }
  });

  test("include and aggregate see only the caller's rows", async ({ playwright, request }) => {
    const parent = await createCollection(request, ['title'], uniqueName('acc_p225p'));
    const child = await ownedCollection(request, 'ALL');
    const profile = await profileWith(request, child, ALL);
    await grantObject(request, profile, parent.id, READ);
    const a = await userOn(playwright, request, profile, 'member A');
    const b = await userOn(playwright, request, profile, 'member B');
    try {
      const link = await post(request, admin, 'fields', {
        collectionId: child.id, name: 'parent', displayName: 'parent', fieldType: 'LOOKUP', referenceTarget: parent.name, inverseName: 'children',
      });
      expect(link.status, show(link)).toBe(201);
      const top = await post(request, admin, parent.name, { title: 'top' });
      const topId = resourceOf(top).id;
      const data = (title: string) => ({ data: { type: child.name, attributes: { title }, relationships: { parent: { data: { type: parent.name, id: topId } } } } });
      const own = await call(request, a.client, 'POST', path(child), data('of A'));
      const foreign = await call(request, b.client, 'POST', path(child), data('of B'));
      expect([own.status, foreign.status]).toEqual([201, 201]);

      const included = await call(request, a.client, 'GET', `${path(parent)}/${topId}?include=children`);
      const ids = (included.body.included as { id: string }[] | undefined ?? []).map((row) => row.id);
      expect(ids).toEqual([resourceOf(own).id]);
      const aggregate = await call(request, a.client, 'GET', `${path(child)}/_aggregate?groupBy=title`);
      expect(aggregate.status, show(aggregate)).toBe(200);
      expect(JSON.stringify(aggregate.body)).toContain('of A');
      expect(JSON.stringify(aggregate.body)).not.toContain('of B');
    } finally {
      await cleanUp(request, { users: [a.userId, b.userId], collections: [child, parent], profiles: [profile] });
    }
  });
});
