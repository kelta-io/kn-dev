/** P2.14 executable spec, not acceptance evidence. See specs/p2/14-cedar-record-authz.md. */
import { expect, test, type APIRequestContext, type PlaywrightWorkerArgs } from '@playwright/test';
import {
  ALL,
  NONE,
  admin,
  call,
  collectionId,
  createCollection,
  createProfile,
  deactivateUser,
  deleteCollection,
  eventually,
  expectError,
  grantObject,
  grantSystem,
  isRecord,
  mePermissions,
  moveUser,
  patch,
  post,
  profileId,
  remove,
  resourceOf,
  show,
  userOn,
  type ApiResult,
  type Client,
  type Crud,
  type UserCollection,
} from '../support/authz';
import { forSlice } from '../support/slices';

interface Fixture {
  profile: string;
  client: Client;
  userId: string;
  collection: UserCollection;
  recordId: string;
}
const made = { profiles: [] as string[], users: [] as string[], collections: [] as string[] };
async function collection(request: APIRequestContext): Promise<UserCollection> {
  const data = await createCollection(request, ['title']);
  made.collections.push(data.id);
  return data;
}
async function fixture(
  playwright: PlaywrightWorkerArgs['playwright'],
  request: APIRequestContext,
  permissions: readonly string[] = ['API_ACCESS'],
): Promise<Fixture> {
  const data = await collection(request);
  const profile = await createProfile(request);
  made.profiles.push(profile);
  for (const permission of permissions) await grantSystem(request, profile, permission);
  const user = await userOn(playwright, request, profile, 'p2/14 authorization caller');
  made.users.push(user.userId);
  const seeded = await post(request, admin, data.name, { title: 'Authorization control' });
  expect(seeded.status, show(seeded)).toBe(201);
  return { profile, ...user, collection: data, recordId: resourceOf(seeded).id };
}
/** Unexpected statuses fail immediately; retry only an expected pre-propagation answer. */
async function settles(again: () => Promise<ApiResult>, expected: number, old = 403): Promise<ApiResult> {
  return eventually(`authorization becomes ${expected}`, async () => {
    const answer = await again();
    expect([old, expected], show(answer)).toContain(answer.status);
    return answer.status === expected ? answer : null;
  });
}
function path(f: Fixture): string {
  return `/api/${f.collection.name}`;
}
async function unchanged(request: APIRequestContext, f: Fixture): Promise<void> {
  const answer = await call(request, admin, 'GET', `${path(f)}/${f.recordId}`);
  expect(answer.status, show(answer)).toBe(200);
  expect(resourceOf(answer).attributes.title).toBe('Authorization control');
}

test.describe('P2.14 record authorization', forSlice('p2/14'), () => {
  test.afterEach(async ({ request }) => {
    if (made.users.length > 0) {
      const minimum = await profileId(request, 'Minimum Access');
      for (const user of made.users) {
        await moveUser(request, user, minimum);
        await deactivateUser(request, user);
      }
    }
    for (const profile of made.profiles) await remove(request, admin, 'profiles', profile);
    for (const id of made.collections) await deleteCollection(request, id);
    made.profiles.length = 0;
    made.users.length = 0;
    made.collections.length = 0;
  });

  test('no object grant denies every verb and aggregate without changing a record', async ({ playwright, request }) => {
    const f = await fixture(playwright, request);
    expect((await call(request, f.client, 'GET', '/api/profiles?page[size]=1')).status).toBe(200);
    for (const url of [path(f), `${path(f)}/${f.recordId}`, `${path(f)}/_aggregate`]) {
      const answer = await call(request, f.client, 'GET', url);
      expectError(answer, 403, 'FORBIDDEN');
      expect(JSON.stringify(answer.body)).not.toContain('Authorization control');
    }
    expectError(await post(request, f.client, f.collection.name, { title: 'Denied create' }), 403, 'FORBIDDEN');
    expectError(
      await patch(request, f.client, f.collection.name, f.recordId, { title: 'Denied edit' }),
      403,
      'FORBIDDEN',
    );
    expectError(await remove(request, f.client, f.collection.name, f.recordId), 403, 'FORBIDDEN');
    await unchanged(request, f);
  });

  for (const flag of ['canCreate', 'canRead', 'canEdit', 'canDelete'] as const) {
    test(`${flag} grants only its independent record action`, async ({ playwright, request }) => {
      const f = await fixture(playwright, request);
      await grantObject(request, f.profile, f.collection.id, { [flag]: true });
      const action = {
        canCreate: () => post(request, f.client, f.collection.name, { title: 'Independent create' }),
        canRead: () => call(request, f.client, 'GET', `${path(f)}/${f.recordId}`),
        canEdit: () => patch(request, f.client, f.collection.name, f.recordId, { title: 'Independent edit' }),
        canDelete: () => remove(request, f.client, f.collection.name, f.recordId),
      };
      const success = { canCreate: 201, canRead: 200, canEdit: 200, canDelete: 204 };
      const allowed = await settles(action[flag], success[flag]);
      expect((await mePermissions(request, f.client)).objectPermissions[f.collection.name]).toEqual({
        ...NONE,
        [flag]: true,
      });
      for (const other of Object.keys(action) as (keyof Crud)[])
        if (other !== flag) expectError(await action[other](), 403, 'FORBIDDEN');
      if (flag === 'canCreate') {
        const id = resourceOf(allowed).id;
        expectError(await call(request, f.client, 'GET', `${path(f)}/${id}`), 403, 'FORBIDDEN');
        expectError(
          await patch(request, f.client, f.collection.name, id, { title: 'Own record is not an edit grant' }),
          403,
          'FORBIDDEN',
        );
      }
      if (flag === 'canRead') expect(resourceOf(allowed).id).toBe(f.recordId);
      if (flag === 'canEdit')
        expect(resourceOf(await call(request, admin, 'GET', `${path(f)}/${f.recordId}`)).attributes.title).toBe(
          'Independent edit',
        );
      if (flag === 'canDelete')
        expect((await call(request, admin, 'GET', `${path(f)}/${f.recordId}`)).status).toBe(404);
      if (flag !== 'canEdit' && flag !== 'canDelete') await unchanged(request, f);
    });
  }

  test('catalog data actions read globally but do not grant writes or system permissions', async ({
    playwright,
    request,
  }) => {
    const f = await fixture(playwright, request, ['API_ACCESS', 'VIEW_ALL_DATA']);
    await settles(() => call(request, f.client, 'GET', path(f)), 200);
    expectError(await post(request, f.client, f.collection.name, { title: 'Viewer cannot create' }), 403, 'FORBIDDEN');
    expectError(
      await patch(request, f.client, f.collection.name, f.recordId, { title: 'Viewer cannot edit' }),
      403,
      'FORBIDDEN',
    );
    expectError(await remove(request, f.client, f.collection.name, f.recordId), 403, 'FORBIDDEN');
    expectError(
      await post(request, f.client, 'collections', { name: 'p214_must_not_exist', displayName: 'Denied' }),
      403,
      'FORBIDDEN',
    );
    await unchanged(request, f);
  });

  test('global write actions do not imply read', async ({ playwright, request }) => {
    const f = await fixture(playwright, request, ['API_ACCESS', 'MODIFY_ALL_DATA']);
    const created = await settles(() => post(request, f.client, f.collection.name, { title: 'Global create' }), 201);
    expectError(await call(request, f.client, 'GET', path(f)), 403, 'FORBIDDEN');
    const edited = await patch(request, f.client, f.collection.name, f.recordId, { title: 'Global edit' });
    expect(edited.status, show(edited)).toBe(200);
    expect((await remove(request, f.client, f.collection.name, resourceOf(created).id)).status).toBe(204);
    expect((await mePermissions(request, f.client)).objectPermissions[f.collection.name]).toEqual({
      ...ALL,
      canRead: false,
    });
  });

  test('system object grants admit reads while read-only still forbids catalog writes', async ({
    playwright,
    request,
  }) => {
    const f = await fixture(playwright, request);
    expectError(await call(request, f.client, 'GET', '/api/users?page[size]=1'), 403, 'FORBIDDEN');
    await grantObject(request, f.profile, await collectionId(request, 'users'), { canRead: true });
    await settles(() => call(request, f.client, 'GET', '/api/users?page[size]=1'), 200);
    await grantObject(request, f.profile, await collectionId(request, 'permissions'), ALL);
    expectError(
      await post(request, f.client, 'permissions', { name: 'P214_DENIED', displayName: 'Denied' }),
      403,
      'READ_ONLY_COLLECTION',
    );
  });

  test('grant and revoke affect the existing token and do not widen another profile', async ({
    playwright,
    request,
  }) => {
    const f = await fixture(playwright, request);
    const otherProfile = await createProfile(request);
    made.profiles.push(otherProfile);
    await grantSystem(request, otherProfile, 'API_ACCESS');
    const other = await userOn(playwright, request, otherProfile);
    made.users.push(other.userId);
    const grant = await grantObject(request, f.profile, f.collection.id, { canRead: true });
    await settles(() => call(request, f.client, 'GET', path(f)), 200);
    expectError(await call(request, other.client, 'GET', path(f)), 403, 'FORBIDDEN');
    const another = await collection(request);
    expectError(await call(request, f.client, 'GET', `/api/${another.name}`), 403, 'FORBIDDEN');
    expect((await remove(request, admin, 'profile-object-permissions', grant)).status).toBe(204);
    await settles(() => call(request, f.client, 'GET', path(f)), 403, 200);
    expectError(await call(request, f.client, 'GET', `${path(f)}/${f.recordId}`), 403, 'FORBIDDEN');
    expectError(await call(request, f.client, 'GET', `${path(f)}/_aggregate`), 403, 'FORBIDDEN');
  });

  test('revoked API_ACCESS closes an existing token with its principal cache warm', async ({ playwright, request }) => {
    const f = await fixture(playwright, request, []);
    const apiGrant = await grantSystem(request, f.profile, 'API_ACCESS');
    await grantObject(request, f.profile, f.collection.id, { canRead: true });
    await settles(() => call(request, f.client, 'GET', `${path(f)}/${f.recordId}`), 200);
    // Warm the authenticated principal before revoking the system grant, without re-login.
    expect((await call(request, f.client, 'GET', path(f))).status).toBe(200);
    expect((await remove(request, admin, 'profile-system-permissions', apiGrant)).status).toBe(204);
    await settles(() => call(request, f.client, 'GET', path(f)), 403, 200);
    expectError(await settles(() => call(request, f.client, 'GET', `${path(f)}/${f.recordId}`), 403, 200), 403, 'FORBIDDEN');
    await unchanged(request, f);
  });

  test('profile reassignment replaces an existing token binding without retaining the old grants', async ({ playwright, request }) => {
    const f = await fixture(playwright, request);
    await grantObject(request, f.profile, f.collection.id, { canRead: true });
    await settles(() => call(request, f.client, 'GET', path(f)), 200);
    const ungranted = await createProfile(request);
    made.profiles.push(ungranted);
    await grantSystem(request, ungranted, 'API_ACCESS');
    // The token and warmed principal are unchanged; only the authoritative profile moves.
    await moveUser(request, f.userId, ungranted);
    await settles(() => call(request, f.client, 'GET', path(f)), 403, 200);
    expectError(await settles(() => call(request, f.client, 'GET', `${path(f)}/${f.recordId}`), 403, 200), 403, 'FORBIDDEN');
    await eventually('me permissions use the reassigned profile', async () => {
      const answer = await call(request, f.client, 'GET', '/api/me/permissions');
      expect([200, 403], show(answer)).toContain(answer.status);
      if (answer.status === 403) return false;
      const objects = resourceOf(answer).attributes.objectPermissions;
      expect(isRecord(objects), show(answer)).toBe(true);
      const flags = isRecord(objects) ? objects[f.collection.name] : undefined;
      return isRecord(flags) && flags.canRead === false;
    });
    await moveUser(request, f.userId, f.profile);
    await settles(() => call(request, f.client, 'GET', path(f)), 200);
    await unchanged(request, f);
  });

  test('unreadable include targets contribute no target attributes', async ({ playwright, request }) => {
    const f = await fixture(playwright, request);
    const target = await collection(request);
    const field = await post(request, admin, 'fields', {
      collectionId: f.collection.id,
      name: 'target',
      displayName: 'Target',
      fieldType: 'LOOKUP',
      referenceCollectionId: target.id,
    });
    expect(field.status, show(field)).toBe(201);
    await eventually('reference field is served', async () => {
      const result = await call(request, admin, 'GET', `/api/collection-definitions/${f.collection.name}`);
      const fields = resourceOf(result).attributes.fields;
      return Array.isArray(fields) && fields.some((value) => isRecord(value) && value.name === 'target');
    });
    const secret = await post(request, admin, target.name, { title: 'Target attributes must not leak' });
    expect(secret.status, show(secret)).toBe(201);
    const linked = await call(request, admin, 'PATCH', `${path(f)}/${f.recordId}`, {
      data: {
        type: f.collection.name,
        id: f.recordId,
        relationships: { target: { data: { type: target.name, id: resourceOf(secret).id } } },
      },
    });
    expect(linked.status, show(linked)).toBe(200);
    await grantObject(request, f.profile, f.collection.id, { canRead: true });
    const answer = await settles(() => call(request, f.client, 'GET', `${path(f)}?include=target`), 200);
    expect(JSON.stringify(answer.body)).not.toContain('Target attributes must not leak');
    const included = answer.body.included;
    expect(
      Array.isArray(included) ? included.filter((value) => isRecord(value) && value.type === target.name) : [],
    ).toEqual([]);
    expectError(await call(request, f.client, 'GET', `/api/${target.name}/${resourceOf(secret).id}`), 403, 'FORBIDDEN');
  });

  test('metadata history and revert cannot bypass the collection decision', async ({ playwright, request }) => {
    const f = await fixture(playwright, request);
    expectError(await call(request, f.client, 'GET', `/api/users/${f.userId}/_history`), 403, 'FORBIDDEN');
    expectError(
      await call(request, f.client, 'POST', `/api/users/${f.userId}/_revert`, {
        data: { type: 'metadata-reverts', attributes: { version: 1 } },
      }),
      403,
      'FORBIDDEN',
    );
  });

  test('full object grants do not bypass API_ACCESS', async ({ playwright, request }) => {
    const f = await fixture(playwright, request, []);
    await grantObject(request, f.profile, f.collection.id, ALL);
    expectError(await call(request, f.client, 'GET', path(f)), 403, 'FORBIDDEN');
    expectError(await post(request, f.client, f.collection.name, { title: 'No API admission' }), 403, 'FORBIDDEN');
  });
});
