/** P2.24 draft executable contract. Not implemented or runtime acceptance evidence. */
import { expect, test, type APIRequestContext, type PlaywrightWorkerArgs } from '@playwright/test';
import {
  admin, call, createCollection, createProfile, deactivateUser, deleteCollection, eventually,
  grantField, grantObject, grantSystem, mePermissions, patch, post, remove, resourceOf, show, userOn,
} from '../support/authz';
import { forSlice } from '../support/slices';

async function fixture(playwright: PlaywrightWorkerArgs['playwright'], request: APIRequestContext) {
  const collection = await createCollection(request, ['title', 'hidden', 'fixed']);
  const profile = await createProfile(request);
  let userId: string | undefined;
  try {
    await grantSystem(request, profile, 'API_ACCESS');
    await grantObject(request, profile, collection.id, { canRead: true, canCreate: true, canEdit: true });
    await grantField(request, profile, collection.fieldIds.hidden!, 'HIDDEN');
    const readOnly = await grantField(request, profile, collection.fieldIds.fixed!, 'READ_ONLY');
    const user = await userOn(playwright, request, profile, 'p2/24 field-security caller');
    userId = user.userId;
    await eventually('field restrictions reach the caller', async () => {
      const fields = (await mePermissions(request, user.client)).fieldPermissions[collection.name];
      return fields?.hidden === 'HIDDEN' && fields.fixed === 'READ_ONLY';
    });
    const seeded = await post(request, admin, collection.name, { title: 'control', hidden: 'private-control', fixed: 'fixed-control' });
    expect(seeded.status, show(seeded)).toBe(201);
    return {
      collection, profile, ...user, readOnly, id: resourceOf(seeded).id,
      async cleanup() {
        await deactivateUser(request, user.userId);
        await deleteCollection(request, collection.id);
        await remove(request, admin, 'profiles', profile);
      },
    };
  } catch (error) {
    if (userId !== undefined) await deactivateUser(request, userId);
    await deleteCollection(request, collection.id);
    await remove(request, admin, 'profiles', profile);
    throw error;
  }
}

test.describe('field security draft', forSlice('p2/24'), () => {
  test('hidden attributes are omitted on get, list and sparse reads while read-only remains readable', async ({ playwright, request }) => {
    const f = await fixture(playwright, request);
    try {
      const base = `/api/${f.collection.name}`;
      for (const path of [`${base}/${f.id}`, base, `${base}?fields[${f.collection.name}]=title,hidden,fixed`]) {
        const reply = await call(request, f.client, 'GET', path);
        expect(reply.status, show(reply)).toBe(200);
        const data = Array.isArray(reply.body.data) ? reply.body.data : [reply.body.data];
        expect(data.length).toBeGreaterThan(0);
        for (const row of data) {
          expect(row.attributes).not.toHaveProperty('hidden');
          expect(row.attributes).toMatchObject({ title: 'control', fixed: 'fixed-control' });
        }
      }
      const control = await call(request, admin, 'GET', `${base}/${f.id}`);
      expect(control.status, show(control)).toBe(200);
      expect(resourceOf(control).attributes.hidden).toBe('private-control');
    } finally { await f.cleanup(); }
  });

  test('a patch containing a hidden or read-only field fails as a whole', async ({ playwright, request }) => {
    const f = await fixture(playwright, request);
    try {
      const allowed = await patch(request, f.client, f.collection.name, f.id, { title: 'allowed-control' });
      expect(allowed.status, show(allowed)).toBe(200);
      expect(resourceOf(allowed).attributes).toMatchObject({ title: 'allowed-control', fixed: 'fixed-control' });
      expect(resourceOf(allowed).attributes).not.toHaveProperty('hidden');
      for (const key of ['hidden', 'fixed']) {
        const reply = await patch(request, f.client, f.collection.name, f.id, { title: 'must-not-commit', [key]: 'forbidden' });
        expect(reply.status, show(reply)).toBe(403);
        expect(reply.body).not.toHaveProperty('data');
        const stored = await call(request, admin, 'GET', `/api/${f.collection.name}/${f.id}`);
        expect(stored.status, show(stored)).toBe(200);
        expect(resourceOf(stored).attributes).toMatchObject({ title: 'allowed-control', hidden: 'private-control', fixed: 'fixed-control' });
      }
    } finally { await f.cleanup(); }
  });

  test('a create containing a restricted field never commits its allowed sibling', async ({ playwright, request }) => {
    const f = await fixture(playwright, request);
    try {
      const allowed = await post(request, f.client, f.collection.name, { title: 'allowed-create' });
      expect(allowed.status, show(allowed)).toBe(201);
      expect(resourceOf(allowed).attributes.title).toBe('allowed-create');
      expect(resourceOf(allowed).attributes).not.toHaveProperty('hidden');
      const created = await post(request, f.client, f.collection.name, { title: 'must-not-exist', fixed: 'forbidden' });
      expect(created.status, show(created)).toBe(403);
      const listed = await call(request, admin, 'GET', `/api/${f.collection.name}?filter[title][eq]=must-not-exist`);
      expect(listed.status, show(listed)).toBe(200);
      expect(listed.body.data).toEqual([]);
    } finally { await f.cleanup(); }
  });

  test('hidden predicates and sort directions are uniformly refused before values are evaluated', async ({ playwright, request }) => {
    const f = await fixture(playwright, request);
    try {
      for (const query of ['filter[hidden][eq]=private-control', 'filter[hidden][eq]=does-not-match', 'sort=hidden', 'sort=-hidden']) {
        const reply = await call(request, f.client, 'GET', `/api/${f.collection.name}?${query}`);
        expect(reply.status, show(reply)).toBe(403);
        expect(reply.body).not.toHaveProperty('data');
        expect(JSON.stringify(reply.body)).not.toContain('private-control');
      }
      const readable = await call(request, f.client, 'GET', `/api/${f.collection.name}?filter[fixed][eq]=fixed-control`);
      expect(readable.status, show(readable)).toBe(200);
      expect(Array.isArray(readable.body.data) ? readable.body.data.length : -1).toBe(1);
    } finally { await f.cleanup(); }
  });

  test('a field grant change affects the current caller without a new login', async ({ playwright, request }) => {
    const f = await fixture(playwright, request);
    try {
      const before = await call(request, f.client, 'GET', `/api/${f.collection.name}/${f.id}`);
      expect(before.status, show(before)).toBe(200);
      expect(resourceOf(before).attributes.fixed).toBe('fixed-control');
      const changed = await patch(request, admin, 'profile-field-permissions', f.readOnly, { visibility: 'HIDDEN' });
      expect(changed.status, show(changed)).toBe(200);
      await eventually('changed field projection is current', async () => {
        const reply = await call(request, f.client, 'GET', `/api/${f.collection.name}/${f.id}`);
        expect([200, 503], show(reply)).toContain(reply.status);
        return reply.status === 200 && !Object.hasOwn(resourceOf(reply).attributes, 'fixed');
      });
      const reply = await call(request, f.client, 'GET', `/api/${f.collection.name}/${f.id}`);
      expect(reply.status, show(reply)).toBe(200);
      expect(resourceOf(reply).attributes).not.toHaveProperty('fixed');
    } finally { await f.cleanup(); }
  });
});
