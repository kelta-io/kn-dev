/**
 * P2.04 — system grants, `profile-system-permissions` (spec: kn-dev/specs/p2/04-profiles-permissions.md
 * → Grants; R3, R13, C2, C5, C8, C14). Status: run on a local stack, all passed (spec §9). Every case
 * skips until slice p2/04 is built. Environment: see ../support/authz.ts.
 */
import { expect, test } from '@playwright/test';
import {
  admin,
  builtInDetail,
  call,
  createProfile,
  deactivateUser,
  expectError,
  grantSystem,
  list,
  mePermissions,
  moveUser,
  patch,
  post,
  profileId,
  remove,
  resourceOf,
  show,
  userOn,
} from '../support/authz';
import { forSlice, sliceBuilt } from '../support/slices';


const GRANTS = 'profile-system-permissions';

test.describe('system grants', forSlice('p2/04'), () => {
  test('a custom profile is granted and revoked a permission', async ({ request }) => {
    // R3, C2: the row is the grant (no `granted`); a revoke deletes it
    const profile = await createProfile(request);
    const created = await post(request, admin, GRANTS, { profileId: profile, permissionName: 'MANAGE_LISTVIEWS' });
    expect(created.status, show(created)).toBe(201);
    const grant = resourceOf(created);
    expect(grant.attributes).toMatchObject({ profileId: profile, permissionName: 'MANAGE_LISTVIEWS' });
    expect(Object.keys(grant.attributes)).not.toContain('granted');
    expect((await list(request, admin, GRANTS, { profileId: profile })).map((r) => r.id)).toEqual([grant.id]);

    expect((await remove(request, admin, GRANTS, grant.id)).status).toBe(204);
    expect(await list(request, admin, GRANTS, { profileId: profile })).toEqual([]);
    if (sliceBuilt('p2/08')) {
      // Spec p2/08 C16: an attribute the type does not define is refused, `granted` included.
      expectError(
        await post(request, admin, GRANTS, { profileId: profile, permissionName: 'API_ACCESS', granted: false }),
        400,
      );
    }
    await remove(request, admin, 'profiles', profile);
  });

  test('a grant names a catalog permission', async ({ request }) => {
    // C14: an unknown name is refused by the grant validator
    const profile = await createProfile(request);
    const refused = await post(request, admin, GRANTS, { profileId: profile, permissionName: 'ACC_P204_NO_SUCH' });
    expect(expectError(refused, 400, 'VALIDATION_FAILED', 'permissionName')?.detail).toBe(
      "Unknown permission 'ACC_P204_NO_SUCH'",
    );
    expect(await list(request, admin, GRANTS, { profileId: profile })).toEqual([]);
    await remove(request, admin, 'profiles', profile);
  });

  test('MANAGE_TENANTS is never granted to a profile', async ({ request }) => {
    // C14; spec p1/06 C10: a platformOnly permission is held only through the platform-admin grant
    const profile = await createProfile(request);
    const refused = await post(request, admin, GRANTS, { profileId: profile, permissionName: 'MANAGE_TENANTS' });
    expect(expectError(refused, 400, 'VALIDATION_FAILED', 'permissionName')?.detail).toBe(
      "Permission 'MANAGE_TENANTS' is held only through the platform-admin grant",
    );
    const sysAdmin = await profileId(request, 'System Administrator');
    expect(await list(request, admin, GRANTS, { permissionName: 'MANAGE_TENANTS' })).toEqual([]);
    expect((await list(request, admin, GRANTS, { profileId: sysAdmin })).map((r) => r.attributes.permissionName)).not.toContain(
      'MANAGE_TENANTS',
    );
    await remove(request, admin, 'profiles', profile);
  });

  test('a permission is granted once per profile', async ({ request }) => {
    // R3: (profile, permission) is the natural key
    const profile = await createProfile(request);
    await grantSystem(request, profile, 'VIEW_SETUP');
    expectError(await post(request, admin, GRANTS, { profileId: profile, permissionName: 'VIEW_SETUP' }), 400, 'unique');
    expect(await list(request, admin, GRANTS, { profileId: profile })).toHaveLength(1);
    await remove(request, admin, 'profiles', profile);
  });

  test("a grant's profile and permission are immutable", async ({ request }) => {
    // R3: revoke and grant again instead
    const profile = await createProfile(request);
    const other = await createProfile(request);
    const grant = await grantSystem(request, profile, 'VIEW_SETUP');
    expectError(await patch(request, admin, GRANTS, grant, { permissionName: 'MANAGE_USERS' }), 400, 'immutable', 'permissionName');
    expectError(await patch(request, admin, GRANTS, grant, { profileId: other }), 400, 'immutable', 'profileId');
    expect(resourceOf(await call(request, admin, 'GET', `/api/${GRANTS}/${grant}`)).attributes).toMatchObject({
      profileId: profile,
      permissionName: 'VIEW_SETUP',
    });
    await remove(request, admin, 'profiles', profile);
    await remove(request, admin, 'profiles', other);
  });

  test("a built-in profile's system grants are fixed", async ({ request }) => {
    // R13, C5: no grant, revoke or change through the API; a tenant copies the profile instead
    const name = 'Standard User';
    const id = await profileId(request, name);
    const before = (await list(request, admin, GRANTS, { profileId: id })).map((r) => r.attributes.permissionName).sort();
    const granted = await post(request, admin, GRANTS, { profileId: id, permissionName: 'VIEW_SETUP' });
    expect(expectError(granted, 403, 'FORBIDDEN')?.detail).toBe(builtInDetail(name));
    const [held] = await list(request, admin, GRANTS, { profileId: id, permissionName: 'API_ACCESS' });
    expect(expectError(await remove(request, admin, GRANTS, held.id), 403, 'FORBIDDEN')?.detail).toBe(builtInDetail(name));
    const after = (await list(request, admin, GRANTS, { profileId: id })).map((r) => r.attributes.permissionName).sort();
    expect(after).toEqual(before);
  });

  test('grants are written by profile admins and read by data admins', async ({ playwright, request }) => {
    // C8: write [MANAGE_USERS, MODIFY_ALL_DATA]; read [VIEW_ALL_DATA, MODIFY_ALL_DATA, MANAGE_USERS]
    const minimum = await profileId(request, 'Minimum Access');
    const target = await createProfile(request);

    const reader = await createProfile(request);
    await grantSystem(request, reader, 'API_ACCESS');
    await grantSystem(request, reader, 'VIEW_ALL_DATA');
    const readerUser = await userOn(playwright, request, reader, 'a VIEW_ALL_DATA user');
    expect((await call(request, readerUser.client, 'GET', `/api/${GRANTS}?page[size]=1`)).status).toBe(200);
    const readerWrite = await post(request, readerUser.client, GRANTS, { profileId: target, permissionName: 'VIEW_SETUP' });
    expect(expectError(readerWrite, 403, 'FORBIDDEN')?.detail).toBe(`Insufficient permissions for create on ${GRANTS}`);

    const userAdmin = await createProfile(request);
    await grantSystem(request, userAdmin, 'API_ACCESS');
    await grantSystem(request, userAdmin, 'MANAGE_USERS');
    const adminUser = await userOn(playwright, request, userAdmin, 'a MANAGE_USERS user');
    const written = await post(request, adminUser.client, GRANTS, { profileId: target, permissionName: 'VIEW_SETUP' });
    expect(written.status, show(written)).toBe(201);
    expect((await mePermissions(request, adminUser.client)).systemPermissions.MODIFY_ALL_DATA).toBe(false);

    const plain = await createProfile(request);
    await grantSystem(request, plain, 'API_ACCESS');
    const plainUser = await userOn(playwright, request, plain, 'an API_ACCESS-only user');
    const plainRead = await call(request, plainUser.client, 'GET', `/api/${GRANTS}?page[size]=1`);
    expect(expectError(plainRead, 403, 'FORBIDDEN')?.detail).toBe(`Insufficient permissions for read on ${GRANTS}`);

    for (const user of [readerUser, adminUser, plainUser]) {
      await moveUser(request, user.userId, minimum);
      await deactivateUser(request, user.userId);
    }
    for (const profile of [target, reader, userAdmin, plain]) {
      await remove(request, admin, 'profiles', profile);
    }
  });
});
