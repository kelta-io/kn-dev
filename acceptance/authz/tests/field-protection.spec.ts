/** P2.21 draft executable contract: a write response is no read. Not a runtime result. */
import { expect, test } from '@playwright/test';
import {
  admin, call, createCollection, createProfile, deactivateUser, deleteCollection, eventually,
  grantObject, grantSystem, patch, post, remove, resourceOf, show, userOn,
} from '../support/authz';
import { forSlice } from '../support/slices';

const SENTINEL = 'kn-p221-write-only-9c1e';

test.describe('P2.21 write responses', forSlice('p2/21'), () => {
  test('a caller without READ gets no encrypted value from a write response', async ({ playwright, request }) => {
    const collection = await createCollection(request, ['title']);
    const profile = await createProfile(request);
    let userId: string | undefined;
    try {
      const added = await call(request, admin, 'POST', '/api/fields', {
        data: {
          type: 'fields',
          attributes: { name: 'sealed', displayName: 'sealed', fieldType: 'STRING', encrypted: true },
          relationships: { collectionId: { data: { type: 'collections', id: collection.id } } },
        },
      });
      expect(added.status, show(added)).toBe(201);
      await grantSystem(request, profile, 'API_ACCESS');
      await grantObject(request, profile, collection.id, { canRead: false, canCreate: true, canEdit: true });
      const user = await userOn(playwright, request, profile, 'p2/21 write-only caller');
      userId = user.userId;
      const seeded = await post(request, admin, collection.name, { title: 'one', sealed: SENTINEL });
      expect(seeded.status, show(seeded)).toBe(201);
      const id = resourceOf(seeded).id;
      expect(resourceOf(seeded).attributes.sealed).toBe(SENTINEL);

      const edited = await eventually('the write-only grant applies', async () => {
        const reply = await patch(request, user.client, collection.name, id, { title: 'two' });
        return reply.status === 200 ? reply : null;
      });
      expect(JSON.stringify(edited.body)).not.toContain(SENTINEL);
      expect(resourceOf(edited).attributes).not.toHaveProperty('sealed');

      const created = await post(request, user.client, collection.name, { title: 'three', sealed: SENTINEL });
      expect(created.status, show(created)).toBe(201);
      expect(JSON.stringify(created.body)).not.toContain(SENTINEL);
    } finally {
      if (userId !== undefined) await deactivateUser(request, userId);
      await deleteCollection(request, collection.id);
      await remove(request, admin, 'profiles', profile);
    }
  });
});
