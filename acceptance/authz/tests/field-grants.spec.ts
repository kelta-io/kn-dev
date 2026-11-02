/**
 * P2.04 — field grants, `profile-field-permissions` (spec: kn-dev/specs/p2/04-profiles-permissions.md
 * → Grants; R5, C9, C10, C11). What they decide on the request path is slice p2/24's. Status:
 * run on a local stack, all passed (spec §9). Every case skips until slice p2/04 is built. Environment:
 * see ../support/authz.ts.
 */
import { expect, test } from '@playwright/test';
import {
  admin,
  call,
  createCollection,
  createProfile,
  deleteCollection,
  expectError,
  grantField,
  patch,
  post,
  remove,
  resourceOf,
  show,
} from '../support/authz';
import { forSlice } from '../support/slices';


const GRANTS = 'profile-field-permissions';

test.describe('field grants', forSlice('p2/04'), () => {
  test('a profile hides one field and makes another read-only', async ({ request }) => {
    // R5, C9: one field, one visibility; the field names its collection, so no collectionId
    const collection = await createCollection(request, ['secret', 'fixed']);
    const profile = await createProfile(request);
    const hidden = await post(request, admin, GRANTS, { profileId: profile, fieldId: collection.fieldIds.secret, visibility: 'HIDDEN' });
    expect(hidden.status, show(hidden)).toBe(201);
    expect(resourceOf(hidden).attributes).toMatchObject({ profileId: profile, fieldId: collection.fieldIds.secret, visibility: 'HIDDEN' });
    expect(Object.keys(resourceOf(hidden).attributes)).not.toContain('collectionId');
    const readOnly = await grantField(request, profile, collection.fieldIds.fixed, 'READ_ONLY');
    expect(resourceOf(await call(request, admin, 'GET', `/api/${GRANTS}/${readOnly}`)).attributes.visibility).toBe('READ_ONLY');

    expect((await patch(request, admin, GRANTS, readOnly, { visibility: 'VISIBLE' })).status).toBe(200);
    expect(resourceOf(await call(request, admin, 'GET', `/api/${GRANTS}/${readOnly}`)).attributes.visibility).toBe('VISIBLE');
    await remove(request, admin, 'profiles', profile);
    await deleteCollection(request, collection.id);
  });

  test('visibility is VISIBLE, READ_ONLY or HIDDEN', async ({ request }) => {
    // R5, C11: VISIBLE by default; MASKED waits for data masking (later)
    const collection = await createCollection(request, ['a', 'b', 'c']);
    const profile = await createProfile(request);
    for (const visibility of ['MASKED', 'SECRET']) {
      expectError(
        await post(request, admin, GRANTS, { profileId: profile, fieldId: collection.fieldIds.a, visibility }),
        400,
        'enum',
        'visibility',
      );
    }
    const defaulted = await post(request, admin, GRANTS, { profileId: profile, fieldId: collection.fieldIds.b });
    expect(defaulted.status, show(defaulted)).toBe(201);
    expect(resourceOf(defaulted).attributes.visibility).toBe('VISIBLE');
    const grant = await grantField(request, profile, collection.fieldIds.c, 'HIDDEN');
    expectError(await patch(request, admin, GRANTS, grant, { visibility: 'MASKED' }), 400, 'enum', 'visibility');
    await remove(request, admin, 'profiles', profile);
    await deleteCollection(request, collection.id);
  });

  test('one field grant per profile and field', async ({ request }) => {
    // R5: (profile, field) is the natural key, and both are immutable
    const collection = await createCollection(request, ['a', 'b']);
    const profile = await createProfile(request);
    const grant = await grantField(request, profile, collection.fieldIds.a, 'HIDDEN');
    expectError(
      await post(request, admin, GRANTS, { profileId: profile, fieldId: collection.fieldIds.a, visibility: 'READ_ONLY' }),
      400,
      'unique',
    );
    expectError(await patch(request, admin, GRANTS, grant, { fieldId: collection.fieldIds.b }), 400, 'immutable', 'fieldId');
    await remove(request, admin, 'profiles', profile);
    await deleteCollection(request, collection.id);
  });

  test('field grants go with their field', async ({ request }) => {
    // C10: deleting a field deletes its field grants; the other fields' grants stay
    const collection = await createCollection(request, ['gone', 'kept']);
    const profile = await createProfile(request);
    const goneGrant = await grantField(request, profile, collection.fieldIds.gone, 'HIDDEN');
    const keptGrant = await grantField(request, profile, collection.fieldIds.kept, 'READ_ONLY');
    const deleted = await call(request, admin, 'DELETE', `/api/fields/${collection.fieldIds.gone}?confirmDestructive=true`);
    expect(deleted.status, show(deleted)).toBe(204);
    expect((await call(request, admin, 'GET', `/api/${GRANTS}/${goneGrant}`)).status).toBe(404);
    expect((await call(request, admin, 'GET', `/api/${GRANTS}/${keptGrant}`)).status).toBe(200);
    await remove(request, admin, 'profiles', profile);
    await deleteCollection(request, collection.id);
  });
});
