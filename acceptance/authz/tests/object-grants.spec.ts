/**
 * P2.04 — object grants, `profile-object-permissions` (spec: kn-dev/specs/p2/04-profiles-permissions.md
 * → Grants; R4, R14, C5, C10). What they decide on the request path is slice p2/14's. Status:
 * run on a local stack, all passed (spec §9). Every case skips until slice p2/04 is built. Environment:
 * see ../support/authz.ts.
 */
import { expect, test } from '@playwright/test';
import {
  NONE,
  admin,
  call,
  createCollection,
  createProfile,
  deleteCollection,
  expectError,
  grantField,
  grantObject,
  patch,
  post,
  profileId,
  remove,
  resourceOf,
  show,
} from '../support/authz';
import { forSlice } from '../support/slices';


const GRANTS = 'profile-object-permissions';

test.describe('object grants', forSlice('p2/04'), () => {
  test('a profile is granted access to a collection', async ({ request }) => {
    // R4: four independent flags, each false unless set
    const collection = await createCollection(request, []);
    const profile = await createProfile(request);
    const created = await post(request, admin, GRANTS, { profileId: profile, collectionId: collection.id, canRead: true });
    expect(created.status, show(created)).toBe(201);
    const grant = resourceOf(created);
    expect(grant.attributes).toMatchObject({ profileId: profile, collectionId: collection.id, ...NONE, canRead: true });

    const changed = await patch(request, admin, GRANTS, grant.id, { canRead: false, canCreate: true });
    expect(changed.status, show(changed)).toBe(200);
    expect(resourceOf(await call(request, admin, 'GET', `/api/${GRANTS}/${grant.id}`)).attributes).toMatchObject({
      ...NONE,
      canCreate: true,
    });
    expect((await remove(request, admin, GRANTS, grant.id)).status).toBe(204);
    await remove(request, admin, 'profiles', profile);
    await deleteCollection(request, collection.id);
  });

  test('one object grant per profile and collection', async ({ request }) => {
    // R4: (profile, collection) is the natural key, and both are immutable
    const collection = await createCollection(request, []);
    const other = await createCollection(request, []);
    const profile = await createProfile(request);
    const grant = await grantObject(request, profile, collection.id, { canRead: true });
    expectError(await post(request, admin, GRANTS, { profileId: profile, collectionId: collection.id, canEdit: true }), 400, 'unique');
    expectError(await patch(request, admin, GRANTS, grant, { collectionId: other.id }), 400, 'immutable', 'collectionId');
    await remove(request, admin, 'profiles', profile);
    await deleteCollection(request, collection.id);
    await deleteCollection(request, other.id);
  });

  test('a built-in profile takes object grants', async ({ request }) => {
    // R14, C5: a built-in profile's object grants are tenant rows like any other
    const collection = await createCollection(request, []);
    const standard = await profileId(request, 'Standard User');
    const grant = await grantObject(request, standard, collection.id, { canRead: true, canCreate: true });
    expect((await patch(request, admin, GRANTS, grant, { canEdit: true })).status).toBe(200);
    expect((await remove(request, admin, GRANTS, grant)).status).toBe(204);
    await deleteCollection(request, collection.id);
  });

  test('object grants go with their collection', async ({ request }) => {
    // C10: deleting a collection deletes its object grants and its fields' field grants
    const collection = await createCollection(request, ['note']);
    const profile = await createProfile(request);
    const objectGrant = await grantObject(request, profile, collection.id, { canRead: true });
    const fieldGrant = await grantField(request, profile, collection.fieldIds.note, 'READ_ONLY');
    const deleted = await deleteCollection(request, collection.id);
    expect(deleted.status, show(deleted)).toBe(204);
    expect((await call(request, admin, 'GET', `/api/${GRANTS}/${objectGrant}`)).status).toBe(404);
    expect((await call(request, admin, 'GET', `/api/profile-field-permissions/${fieldGrant}`)).status).toBe(404);
    expect((await call(request, admin, 'GET', `/api/profiles/${profile}`)).status, 'the profile stays').toBe(200);
    await remove(request, admin, 'profiles', profile);
  });
});
