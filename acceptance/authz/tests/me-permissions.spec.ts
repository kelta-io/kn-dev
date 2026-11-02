/**
 * P2.04 — what /api/me/permissions reports from Phase 2 (spec:
 * kn-dev/specs/p2/04-profiles-permissions.md → Access model, `/api/me/permissions`; R8–R12, C3,
 * C4, C7, C12). The request path enforcing the same decisions is slices p2/14 and p2/24. Status:
 * run on a local stack, all passed (spec §9). Every case skips until slice p2/04 is built. Environment:
 * see ../support/authz.ts.
 */
import { expect, test, type APIRequestContext, type PlaywrightWorkerArgs } from '@playwright/test';
import {
  ALL,
  NONE,
  READ,
  admin,
  collectionId,
  createCollection,
  createProfile,
  deactivateUser,
  deleteCollection,
  eventually,
  grantField,
  grantObject,
  grantSystem,
  list,
  mePermissions,
  moveUser,
  patch,
  profileId,
  remove,
  userOn,
  type Client,
} from '../support/authz';
import { forSlice } from '../support/slices';


interface Made {
  profiles: string[];
  users: string[];
  collections: string[];
}

const made: Made = { profiles: [], users: [], collections: [] };

/** A custom profile holding `permissions`, and a user signed in on it. */
async function userHolding(
  playwright: PlaywrightWorkerArgs['playwright'],
  request: APIRequestContext,
  permissions: readonly string[],
): Promise<{ profile: string; client: Client }> {
  const profile = await createProfile(request);
  made.profiles.push(profile);
  for (const permission of permissions) {
    await grantSystem(request, profile, permission);
  }
  const { client, userId } = await userOn(playwright, request, profile, `a user holding ${permissions.join(', ')}`);
  made.users.push(userId);
  return { profile, client };
}

async function collection(request: APIRequestContext, fields: readonly string[] = []) {
  const created = await createCollection(request, fields);
  made.collections.push(created.id);
  return created;
}

test.afterAll(async ({ request }) => {
  const minimum = await profileId(request, 'Minimum Access');
  for (const user of made.users) {
    await moveUser(request, user, minimum);
    await deactivateUser(request, user);
  }
  for (const profile of made.profiles) {
    await remove(request, admin, 'profiles', profile);
  }
  for (const id of made.collections) {
    await deleteCollection(request, id);
  }
});

test.describe('/api/me/permissions', forSlice('p2/04'), () => {
  test('systemPermissions lists every grantable permission', async ({ playwright, request }) => {
    // R12, C4: one entry per catalog entry that is not platformOnly, plus MANAGE_TENANTS
    const { client } = await userHolding(playwright, request, ['API_ACCESS', 'MANAGE_LISTVIEWS']);
    const grantable = (await list(request, admin, 'permissions'))
      .filter((entry) => entry.attributes.platformOnly !== true)
      .map((entry) => String(entry.attributes.name));
    const { systemPermissions: system } = await mePermissions(request, client);
    expect(Object.keys(system).sort()).toEqual([...grantable, 'MANAGE_TENANTS'].sort());
    for (const name of grantable) {
      expect(system[name], name).toBe(name === 'API_ACCESS' || name === 'MANAGE_LISTVIEWS');
    }
    expect(system.MANAGE_TENANTS).toBe(false);
  });

  test("objectPermissions lists every collection with the profile's access", async ({ playwright, request }) => {
    // R9, C3: granted, ungranted and system collections all have an entry with four booleans
    const { profile, client } = await userHolding(playwright, request, ['API_ACCESS']);
    const granted = await collection(request);
    const ungranted = await collection(request);
    await grantObject(request, profile, granted.id, { canRead: true, canCreate: true });
    const { objectPermissions: objects } = await eventually('the grant reaches /api/me', async () => {
      const answer = await mePermissions(request, client);
      return answer.objectPermissions[granted.name]?.canRead === true ? answer : null;
    });
    expect(objects[granted.name]).toEqual({ ...NONE, canRead: true, canCreate: true });
    expect(objects[ungranted.name]).toEqual(NONE);
    for (const name of ['users', 'profiles', 'permissions', 'collections', 'fields']) {
      expect(Object.keys(objects[name] ?? {}).sort(), name).toEqual(['canCreate', 'canDelete', 'canEdit', 'canRead']);
    }
    for (const [name, crud] of Object.entries(objects)) {
      for (const value of Object.values(crud)) {
        expect(typeof value, name).toBe('boolean');
      }
    }
  });

  test('VIEW_ALL_DATA reads and MODIFY_ALL_DATA writes every data collection', async ({ playwright, request }) => {
    // R9, C7: the catalog entries' dataActions, on a collection no profile has a grant on
    const data = await collection(request);
    const viewer = await userHolding(playwright, request, ['API_ACCESS', 'VIEW_ALL_DATA']);
    const modifier = await userHolding(playwright, request, ['API_ACCESS', 'MODIFY_ALL_DATA']);
    const both = await userHolding(playwright, request, ['API_ACCESS', 'VIEW_ALL_DATA', 'MODIFY_ALL_DATA']);
    expect((await mePermissions(request, viewer.client)).objectPermissions[data.name]).toEqual(READ);
    expect((await mePermissions(request, modifier.client)).objectPermissions[data.name]).toEqual({ ...ALL, canRead: false });
    expect((await mePermissions(request, both.client)).objectPermissions[data.name]).toEqual(ALL);
  });

  test("a system collection's access follows its permission lists", async ({ playwright, request }) => {
    // C7, Access model step 3: users reads need VIEW_ALL_DATA, MODIFY_ALL_DATA or MANAGE_USERS;
    // profiles has no readPermission; VIEW_ALL_DATA writes neither
    const plain = await userHolding(playwright, request, ['API_ACCESS']);
    const viewer = await userHolding(playwright, request, ['API_ACCESS', 'VIEW_ALL_DATA']);
    const plainObjects = (await mePermissions(request, plain.client)).objectPermissions;
    expect(plainObjects.users).toEqual(NONE);
    expect(plainObjects.profiles).toEqual(READ);
    const viewerObjects = (await mePermissions(request, viewer.client)).objectPermissions;
    expect(viewerObjects.users).toMatchObject({ canRead: true, canCreate: false, canEdit: false });
    expect(viewerObjects.profiles).toEqual(READ);
    expect(viewerObjects['profile-system-permissions']).toEqual(READ);
  });

  test('an object grant on a system collection adds to its permission lists', async ({ playwright, request }) => {
    // R8, Access model step 2: a grant admits what the lists do not
    const { profile, client } = await userHolding(playwright, request, ['API_ACCESS']);
    await grantObject(request, profile, await collectionId(request, 'users'), { canRead: true });
    const users = await eventually('the grant on users reaches /api/me', async () => {
      const crud = (await mePermissions(request, client)).objectPermissions.users;
      return crud?.canRead === true ? crud : null;
    });
    expect(users).toEqual(READ);
  });

  test('a read-only collection is never writable', async ({ playwright, request }) => {
    // C3, Access model step 1: not for the admin, not with a grant of every action
    const sysAdmin = (await mePermissions(request, admin)).objectPermissions;
    expect(sysAdmin.permissions).toEqual(READ);
    const { profile, client } = await userHolding(playwright, request, ['API_ACCESS']);
    await grantObject(request, profile, await collectionId(request, 'permissions'), ALL);
    const permissions = await eventually('the grant reaches /api/me', async () => {
      const crud = (await mePermissions(request, client)).objectPermissions.permissions;
      return crud?.canRead === true ? crud : null;
    });
    expect(permissions).toEqual(READ);
  });

  test('fieldPermissions lists the restricted fields of readable collections', async ({ playwright, request }) => {
    // R10, C3: HIDDEN and READ_ONLY fields of a collection the caller reads; never VISIBLE ones,
    // never a collection it cannot read
    const { profile, client } = await userHolding(playwright, request, ['API_ACCESS']);
    const readable = await collection(request, ['hidden', 'fixed', 'open']);
    const closed = await collection(request, ['hidden']);
    await grantObject(request, profile, readable.id, { canRead: true });
    await grantField(request, profile, readable.fieldIds.hidden, 'HIDDEN');
    await grantField(request, profile, readable.fieldIds.fixed, 'READ_ONLY');
    await grantField(request, profile, readable.fieldIds.open, 'VISIBLE');
    await grantField(request, profile, closed.fieldIds.hidden, 'HIDDEN');
    const fields = await eventually('the grants reach /api/me', async () => {
      const answer = await mePermissions(request, client);
      return answer.fieldPermissions[readable.name] === undefined ? null : answer.fieldPermissions;
    });
    expect(fields[readable.name]).toEqual({ hidden: 'HIDDEN', fixed: 'READ_ONLY' });
    expect(fields[closed.name]).toBeUndefined();
    // The admin reads every collection and has no field grant here: no entry
    expect((await mePermissions(request, admin)).fieldPermissions[readable.name]).toBeUndefined();
  });

  test('a new collection is closed to a custom profile until it is granted', async ({ playwright, request }) => {
    // R9, Access model step 5
    const { profile, client } = await userHolding(playwright, request, ['API_ACCESS']);
    const fresh = await collection(request);
    const before = await eventually('the new collection reaches /api/me', async () => {
      const crud = (await mePermissions(request, client)).objectPermissions[fresh.name];
      return crud ?? null;
    });
    expect(before).toEqual(NONE);
    await grantObject(request, profile, fresh.id, { canRead: true });
    const after = await eventually('the grant reaches /api/me', async () => {
      const crud = (await mePermissions(request, client)).objectPermissions[fresh.name];
      return crud?.canRead === true ? crud : null;
    });
    expect(after).toEqual(READ);
  });

  test('a grant change reaches /api/me', async ({ playwright, request }) => {
    // R11, C12: grant, change and revoke, each within SETTLE_MS, through any replica
    const { profile, client } = await userHolding(playwright, request, ['API_ACCESS']);
    const data = await collection(request);
    const system = await grantSystem(request, profile, 'MANAGE_LISTVIEWS');
    await eventually('MANAGE_LISTVIEWS granted', async () => (await mePermissions(request, client)).systemPermissions.MANAGE_LISTVIEWS === true);
    const object = await grantObject(request, profile, data.id, { canRead: true });
    await eventually('read granted', async () => (await mePermissions(request, client)).objectPermissions[data.name]?.canRead === true);
    expect((await patch(request, admin, 'profile-object-permissions', object, { canEdit: true })).status).toBe(200);
    await eventually('edit granted', async () => (await mePermissions(request, client)).objectPermissions[data.name]?.canEdit === true);
    expect((await remove(request, admin, 'profile-system-permissions', system)).status).toBe(204);
    await eventually('MANAGE_LISTVIEWS revoked', async () => (await mePermissions(request, client)).systemPermissions.MANAGE_LISTVIEWS === false);
    expect((await remove(request, admin, 'profile-object-permissions', object)).status).toBe(204);
    await eventually('the object grant revoked', async () => {
      const crud = (await mePermissions(request, client)).objectPermissions[data.name];
      return crud !== undefined && crud.canRead === false && crud.canEdit === false;
    });
  });
});
