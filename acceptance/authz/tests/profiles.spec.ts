/**
 * P2.04 — profiles (spec: kn-dev/specs/p2/04-profiles-permissions.md → Profiles; R1, R2, R6, R7,
 * R8, R13, R18, C5, C15). Status: run on a local stack, all passed (spec §9). Every case is tagged
 * `@p2-04` and skips until slice p2/04 is built (`forSlice`). Environment: see ../support/authz.ts.
 */
import { expect, test } from '@playwright/test';
import {
  BUILT_IN,
  admin,
  builtInDetail,
  call,
  createCollection,
  createProfile,
  deactivateUser,
  deleteCollection,
  eventuallyStatus,
  expectError,
  grantField,
  grantObject,
  grantSystem,
  list,
  moveUser,
  patch,
  post,
  profileId,
  remove,
  resourceOf,
  show,
  uniqueName,
  userOn,
} from '../support/authz';
import { forSlice } from '../support/slices';


/**
 * Grants a module's package adds to the built-in profiles: kn-notify's (spec p2/07, p5/12; `SEND_PUSH`, kn-dev spec p8/02),
 * kn-mcp's `KN_MCP__USE` (spec p5/14 C7) and `KN_MCP__ADMIN` (spec p8/41 R25), kn-observability's `KN_OBSERVABILITY__READ`
 * (spec p5/17 C24) and kn-files' `KN_FILES__USE` (spec p6/04; only where kn-files runs, as in `kn`).
 */
const MODULE_GRANTS = ['SEND_EMAIL', 'SEND_PUSH', 'VIEW_EMAIL_LOG', 'MANAGE_EMAIL_RELAY', 'SEND_NOTIFICATIONS', 'KN_MCP__USE', 'KN_MCP__ADMIN', 'KN_OBSERVABILITY__READ', 'KN_FILES__USE'];

test.describe('profiles', forSlice('p2/04'), () => {
  test('a profile admin creates, renames and deletes a custom profile', async ({ request }) => {
    // R1: name and description; a new profile is not built in
    const name = uniqueName('Acc profile');
    const created = await post(request, admin, 'profiles', { name, description: 'first' });
    expect(created.status, show(created)).toBe(201);
    const profile = resourceOf(created);
    expect(profile.attributes).toMatchObject({ name, description: 'first', isSystem: false });

    const renamed = await patch(request, admin, 'profiles', profile.id, { name: `${name} renamed`, description: 'second' });
    expect(renamed.status, show(renamed)).toBe(200);
    const read = await call(request, admin, 'GET', `/api/profiles/${profile.id}`);
    expect(resourceOf(read).attributes).toMatchObject({ name: `${name} renamed`, description: 'second' });

    const deleted = await remove(request, admin, 'profiles', profile.id);
    expect(deleted.status, show(deleted)).toBe(204);
    expect((await call(request, admin, 'GET', `/api/profiles/${profile.id}`)).status).toBe(404);
  });

  test('profile names are unique in a tenant', async ({ request }) => {
    // R1: a second profile with a taken name is refused; so is a rename to it
    const name = uniqueName('Acc profile');
    const first = await createProfile(request, name);
    expectError(await post(request, admin, 'profiles', { name }), 400, 'unique', 'name');
    const second = await createProfile(request);
    expectError(await patch(request, admin, 'profiles', second, { name }), 400, 'unique', 'name');
    expectError(await post(request, admin, 'profiles', { name: 'Standard User' }), 400, 'unique', 'name');
    await remove(request, admin, 'profiles', first);
    await remove(request, admin, 'profiles', second);
  });

  test('the seven built-in profiles hold their core grants', async ({ request }) => {
    // R2: core's package installs them, built in, with exactly their system grants
    const builtIn = (await list(request, admin, 'profiles', { isSystem: 'true' })).map((p) => String(p.attributes.name));
    expect(builtIn.sort()).toEqual(Object.keys(BUILT_IN).sort());
    for (const [name, granted] of Object.entries(BUILT_IN)) {
      const id = await profileId(request, name);
      const rows = await list(request, admin, 'profile-system-permissions', { profileId: id });
      // Core's own grants; a module package adds its grants (MODULE_GRANTS) to built-in
      // profiles, which these tests do not list.
      const core = rows.map((r) => String(r.attributes.permissionName)).filter((p) => !MODULE_GRANTS.includes(p));
      expect(core.sort(), name).toEqual([...granted].sort());
      for (const row of rows) {
        expect(Object.keys(row.attributes), 'a grant has no `granted` (spec C2)').not.toContain('granted');
      }
    }
  });

  test('isSystem is set only by packages', async ({ request }) => {
    // C15: system-maintained, on create and on update, in both directions
    expectError(
      await post(request, admin, 'profiles', { name: uniqueName('Acc profile'), isSystem: true }),
      400,
      'systemMaintained',
      'isSystem',
    );
    const custom = await createProfile(request);
    expectError(await patch(request, admin, 'profiles', custom, { isSystem: true }), 400, 'systemMaintained', 'isSystem');
    const builtIn = await profileId(request, 'Read Only');
    const unmade = await patch(request, admin, 'profiles', builtIn, { isSystem: false });
    expect([400, 403], show(unmade)).toContain(unmade.status);
    expect(resourceOf(await call(request, admin, 'GET', `/api/profiles/${builtIn}`)).attributes.isSystem).toBe(true);
    await remove(request, admin, 'profiles', custom);
  });

  test('a built-in profile cannot be renamed, edited or deleted', async ({ request }) => {
    // R13, C5: 403 FORBIDDEN with the built-in guard's details; the row is unchanged
    const name = 'Marketing User';
    const id = await profileId(request, name);
    const before = resourceOf(await call(request, admin, 'GET', `/api/profiles/${id}`)).attributes;
    const renamed = await patch(request, admin, 'profiles', id, { name: uniqueName('Acc renamed') });
    expect(expectError(renamed, 403, 'FORBIDDEN')?.detail).toBe(builtInDetail(name));
    const edited = await patch(request, admin, 'profiles', id, { description: 'changed' });
    expect(expectError(edited, 403, 'FORBIDDEN')?.detail).toBe(builtInDetail(name));
    const deleted = await remove(request, admin, 'profiles', id);
    expect(expectError(deleted, 403, 'FORBIDDEN')?.detail).toBe(`Profile '${name}' is built in and cannot be deleted`);
    const after = resourceOf(await call(request, admin, 'GET', `/api/profiles/${id}`)).attributes;
    expect(after).toMatchObject({ name: before.name, description: before.description, isSystem: true });
  });

  test('a profile its users hold cannot be deleted', async ({ playwright, request }) => {
    // R7: 409 REFERENCED_RECORD, nothing deleted (its grants stay); free once the user moves
    const profile = await createProfile(request);
    const grant = await grantSystem(request, profile, 'API_ACCESS');
    const { userId } = await userOn(playwright, request, profile);
    const refused = await remove(request, admin, 'profiles', profile);
    expect(expectError(refused, 409, 'REFERENCED_RECORD')?.detail).toBe(
      `Record '${profile}' in collection 'profiles' is still referenced by other records and cannot be deleted`,
    );
    expect((await call(request, admin, 'GET', `/api/profiles/${profile}`)).status).toBe(200);
    expect((await call(request, admin, 'GET', `/api/profile-system-permissions/${grant}`)).status).toBe(200);
    const user = resourceOf(await call(request, admin, 'GET', `/api/users/${userId}`));
    expect(user.attributes.profileId, 'the user keeps its profile').toBe(profile);

    expect((await moveUser(request, userId, await profileId(request, 'Minimum Access'))).status).toBe(200);
    expect((await remove(request, admin, 'profiles', profile)).status).toBe(204);
    await deactivateUser(request, userId);
  });

  test('deleting a profile deletes its grants', async ({ request }) => {
    // R6: its system, object and field grants go with it
    const collection = await createCollection(request, ['note']);
    const profile = await createProfile(request);
    const grants = {
      'profile-system-permissions': await grantSystem(request, profile, 'API_ACCESS'),
      'profile-object-permissions': await grantObject(request, profile, collection.id, { canRead: true }),
      'profile-field-permissions': await grantField(request, profile, collection.fieldIds.note, 'HIDDEN'),
    };
    expect((await remove(request, admin, 'profiles', profile)).status).toBe(204);
    for (const [grantCollection, id] of Object.entries(grants)) {
      const read = await call(request, admin, 'GET', `/api/${grantCollection}/${id}`);
      expect(read.status, `${grantCollection}: ${show(read)}`).toBe(404);
    }
    await deleteCollection(request, collection.id);
  });

  test('a caller without MANAGE_USERS or MODIFY_ALL_DATA cannot write profiles', async ({ playwright, request }) => {
    // R8: profiles' writePermission; the detail names the action and the collection
    const writer = await createProfile(request);
    await grantSystem(request, writer, 'API_ACCESS');
    await grantSystem(request, writer, 'VIEW_ALL_DATA');
    const { client, userId } = await userOn(playwright, request, writer, 'a VIEW_ALL_DATA user');
    const target = await createProfile(request);

    const created = await post(request, client, 'profiles', { name: uniqueName('Acc profile') });
    expect(expectError(created, 403, 'FORBIDDEN')?.detail).toBe('Insufficient permissions for create on profiles');
    const edited = await patch(request, client, 'profiles', target, { description: 'changed' });
    expect(expectError(edited, 403, 'FORBIDDEN')?.detail).toBe('Insufficient permissions for edit on profiles');
    const deleted = await remove(request, client, 'profiles', target);
    expect(expectError(deleted, 403, 'FORBIDDEN')?.detail).toBe('Insufficient permissions for delete on profiles');

    // MANAGE_USERS alone admits the writes
    await grantSystem(request, writer, 'MANAGE_USERS');
    const allowed = await eventuallyStatus(() => patch(request, client, 'profiles', target, { description: 'changed' }));
    expect(allowed).toBe(200);

    await moveUser(request, userId, await profileId(request, 'Minimum Access'));
    await deactivateUser(request, userId);
    await remove(request, admin, 'profiles', target);
    await remove(request, admin, 'profiles', writer);
  });

  test('every caller reads profiles', async ({ playwright, request }) => {
    // R18: profiles has no readPermission; a caller with API_ACCESS alone lists them
    const profile = await createProfile(request);
    await grantSystem(request, profile, 'API_ACCESS');
    const { client, userId } = await userOn(playwright, request, profile, 'an API_ACCESS-only user');
    const listed = await call(request, client, 'GET', '/api/profiles?page[size]=200');
    expect(listed.status, show(listed)).toBe(200);
    const names = (listed.body.data as { attributes: { name: string } }[]).map((p) => p.attributes.name);
    expect(names).toEqual(expect.arrayContaining(Object.keys(BUILT_IN)));
    await moveUser(request, userId, await profileId(request, 'Minimum Access'));
    await deactivateUser(request, userId);
    await remove(request, admin, 'profiles', profile);
  });
});
