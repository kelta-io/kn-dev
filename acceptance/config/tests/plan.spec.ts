/** Draft P2/31 plan contracts. Real Next HTTP against a stack; nothing here runs until the slice lands. */
import { expect, test, type APIRequestContext } from '@playwright/test';
import { admin, anonymous, attributesOf, call, errorWithCode, isRecord, member, show, uniqueName, type Client } from '../support/api';
import { collectionItem, createCollection, createField, createRecord, dropCollection, fieldItem, fieldKey, withEnvironmentValue, type Built } from '../support/fixtures';
import { added, authored, encodeKey, exportTree, MANIFEST, plan, planOf, planRaw, step, withItem, without, type TreeFile } from '../support/tree';
import { forSlice } from '../support/slices';

/** The tree file of the grant of `permission` to `profile`. */
function grantFile(files: readonly TreeFile[], profile: string, permission: string): TreeFile {
  const found = files.find((file) => {
    if (!file.path.startsWith('profile-system-permissions/')) return false;
    const item = JSON.parse(file.content) as Record<string, unknown>;
    return item.profileId === profile && item.permissionName === permission;
  });
  if (found === undefined) throw new Error(`no grant of ${permission} to ${profile} in the tree`);
  return found;
}

/** A new tenant profile holding `permissions` as tenant grant rows (spec p2/04 → Grants: the row is the grant). */
async function createProfile(request: APIRequestContext, permissions: readonly string[]): Promise<{ name: string; id: string }> {
  const name = uniqueName('Acc cfg profile');
  const made = await call(request, 'POST', '/api/profiles', { data: { type: 'profiles', attributes: { name } } });
  expect(made.status, show(made)).toBe(201);
  const id = String((made.body.data as { id?: unknown }).id);
  for (const permissionName of permissions) {
    const grant = await call(request, 'POST', '/api/profile-system-permissions', {
      data: {
        type: 'profile-system-permissions',
        attributes: { permissionName },
        relationships: { profileId: { data: { type: 'profiles', id } } },
      },
    });
    expect(grant.status, show(grant)).toBe(201);
  }
  return { name, id };
}

/** A profile with every system permission System Administrator holds, and a user on it with a PAT. */
async function adminTwin(request: APIRequestContext): Promise<{ profile: string; client: Client }> {
  const admins = await call(request, 'GET', `/api/profiles?filter[name]=${encodeURIComponent('System Administrator')}`);
  const adminId = Array.isArray(admins.body.data) && isRecord(admins.body.data[0]) ? String(admins.body.data[0].id) : '';
  expect(adminId, show(admins)).not.toBe('');
  const held = await call(request, 'GET', `/api/profile-system-permissions?filter[profileId]=${adminId}&page[size]=200`);
  expect(held.status, show(held)).toBe(200);
  const permissions = (Array.isArray(held.body.data) ? held.body.data.filter(isRecord) : []).map((row) =>
    String((row.attributes as Record<string, unknown>).permissionName),
  );
  expect(permissions).toContain('VIEW_SETUP');
  const profile = await createProfile(request, permissions);
  const email = `${uniqueName('acc-cfg-twin').replaceAll('_', '-')}@example.com`;
  const user = await call(request, 'POST', '/api/users', {
    data: {
      type: 'users',
      attributes: { email, firstName: 'Config', lastName: 'Twin', status: 'ACTIVE' },
      relationships: { profileId: { data: { type: 'profiles', id: profile.id } } },
    },
  });
  expect(user.status, show(user)).toBe(201);
  const userId = String((user.body.data as { id?: unknown }).id);
  const expiresAt = new Date(Date.now() + 60 * 60 * 1000).toISOString().replace(/\.\d{3}Z$/, 'Z');
  const minted = await call(request, 'POST', `/api/admin/users/${userId}/tokens`, {
    data: { type: 'personal-access-tokens', attributes: { name: uniqueName('acc-cfg-twin'), expiresAt } },
  });
  // Never print the answer: it holds the token.
  expect(minted.status).toBe(201);
  const token = (attributesOf(minted).token ?? '') as string;
  expect(token).not.toBe('');
  return { profile: profile.name, client: { label: 'admin twin PAT', base: admin.base, token } };
}

test.describe('plan', forSlice('p2/31'), () => {
  let built: Built;
  let name = '';
  const title = () => fieldKey(name, 'title');
  const notes = () => fieldKey(name, 'notes');

  test.beforeAll(async ({ request }) => {
    built = await createCollection(request, ['title', 'notes']);
    name = built.name;
  });
  test.afterAll(async ({ request }) => {
    await dropCollection(request, built);
  });

  test('an exported tree plans empty', async ({ request }) => {
    const files = await exportTree(request);
    expect((await plan(request, files, {})).empty).toBe(true);
    expect((await plan(request, authored(files))).empty).toBe(true);
  });

  test('a plan writes nothing', async ({ request }) => {
    const files = await exportTree(request);
    const changed = withItem(authored(files), 'collections', name, (item) => {
      item.description = 'changed by a plan';
    });
    await plan(request, changed);
    expect(await exportTree(request)).toEqual(files);
  });

  test('create, update and delete are listed by key', async ({ request }) => {
    const created = fieldKey(name, 'created');
    let files = authored(await exportTree(request));
    files = added(files, 'fields', created, fieldItem(name, 'created'));
    files = withItem(files, 'fields', title(), (item) => {
      item.description = 'updated';
    });
    files = without(files, 'fields', notes());
    const found = await plan(request, files);
    expect(step(found, 'create', 'fields', created)).toBeDefined();
    expect(step(found, 'update', 'fields', title())).toBeDefined();
    expect(step(found, 'delete', 'fields', notes())).toBeDefined();
  });

  test('steps follow dependency order', async ({ request }) => {
    const other = uniqueName();
    let files = authored(await exportTree(request));
    files = added(files, 'collections', other, await collectionItem(request, other));
    files = added(files, 'fields', fieldKey(other, 'title'), fieldItem(other, 'title'));
    const found = await plan(request, files);
    const position = (type: string, key: string) => found.steps.findIndex((entry) => entry.type === type && entry.key === key);
    expect(position('collections', other)).toBeGreaterThanOrEqual(0);
    expect(position('collections', other)).toBeLessThan(position('fields', fieldKey(other, 'title')));
  });

  test('a dropped column is destructive even with no records', async ({ request }) => {
    const found = await plan(request, without(authored(await exportTree(request)), 'fields', notes()));
    expect(step(found, 'delete', 'fields', notes())?.destructive).toBe(true);
  });

  test('a delete with no DDL is destructive', async ({ request }) => {
    const profile = uniqueName('Acc cfg profile');
    const made = await call(request, 'POST', '/api/profiles', { data: { type: 'profiles', attributes: { name: profile } } });
    expect(made.status, show(made)).toBe(201);
    const id = String((made.body.data as { id?: unknown }).id);
    try {
      const found = await plan(request, without(authored(await exportTree(request)), 'profiles', profile));
      expect(step(found, 'delete', 'profiles', profile)?.destructive).toBe(true);
    } finally {
      await call(request, 'DELETE', `/api/profiles/${id}`);
    }
  });

  test('the count of affected records is shown and changes no flag', async ({ request }) => {
    await createRecord(request, built, { notes: 'kept for the count' });
    const found = step(await plan(request, without(authored(await exportTree(request)), 'fields', notes())), 'delete', 'fields', notes());
    expect(found?.destructive).toBe(true);
    expect(found?.ddl?.some((op) => op.count === 1)).toBe(true);
  });

  test('a changed field type is a destructive replace', async ({ request }) => {
    const files = withItem(authored(await exportTree(request)), 'fields', title(), (item) => {
      item.fieldType = 'TEXT';
    });
    expect(step(await plan(request, files), 'replace', 'fields', title())?.destructive).toBe(true);
  });

  test('a delete in use is refused at plan time', async ({ request }) => {
    const parent = await createCollection(request, ['title']);
    const child = await createCollection(request);
    await createField(request, child, 'parent', 'LOOKUP', { referenceCollectionId: { data: { type: 'collections', id: parent.id } } });
    try {
      const files = without(authored(await exportTree(request)), 'collections', parent.name);
      errorWithCode(await planRaw(request, files, { mode: 'full' }), 409, 'IN_USE');
    } finally {
      await dropCollection(request, child);
      await dropCollection(request, parent);
    }
  });

  test('a grant change is in the access section', async ({ request }) => {
    const profile = await createProfile(request, ['API_ACCESS']);
    const files = authored(await exportTree(request));
    const grant = grantFile(files, profile.name, 'API_ACCESS');
    const found = await plan(request, files.filter((file) => file !== grant));
    expect(Array.isArray(found.attributes.access) && found.attributes.access.length).toBeGreaterThan(0);
  });

  test('a grant addition needs consent', async ({ request }) => {
    const profile = await createProfile(request, ['API_ACCESS']);
    const files = authored(await exportTree(request));
    grantFile(files, profile.name, 'API_ACCESS');
    const grant = { permissionName: 'VIEW_SETUP', profileId: profile.name };
    const found = await plan(request, added(files, 'profile-system-permissions', `${profile.name}:VIEW_SETUP`, grant));
    const created = found.steps.filter((entry) => entry.action === 'create' && entry.type === 'profile-system-permissions');
    expect(created).toHaveLength(1);
    expect(created[0]?.destructive).toBe(true);
  });

  test('a protected setting is not writable by a tree', async ({ request }) => {
    const item = { scope: 'tenant', key: 'quota.max-users', value: 1000000 };
    const files = added(authored(await exportTree(request)), 'setting-values', `${item.scope}:${item.key}`, item);
    errorWithCode(await planRaw(request, files, { mode: 'full' }), 422, 'ITEM_NOT_WRITABLE');
  });

  test('a protected value never reads as a delete', async ({ request }) => {
    const files = await exportTree(request);
    expect(files.some((file) => file.path.startsWith(`setting-values/k~${encodeKey('tenant:quota.')}`))).toBe(false);
    expect((await plan(request, authored(files))).empty).toBe(true);
  });

  test("removing the caller's own setup access is flagged", async ({ request }) => {
    // The caller holds its access through tenant rows a tree can remove: a profile with every
    // permission of System Administrator, and a user on it whose PAT the admin mints.
    const twin = await adminTwin(request);
    const files = authored(await exportTree(request));
    const access = grantFile(files, twin.profile, 'VIEW_SETUP');
    const found = await plan(request, files.filter((file) => file !== access), { mode: 'full' }, twin.client);
    expect(found.attributes.selfLockout).toBe(true);
    expect(found.steps.find((entry) => entry.action === 'delete' && entry.type === 'profile-system-permissions')?.destructive).toBe(true);
  });

  test('the digest is stable across calls', async ({ request }) => {
    const files = withItem(authored(await exportTree(request)), 'collections', name, (item) => {
      item.description = 'digest';
    });
    expect((await plan(request, files)).digest).toEqual((await plan(request, files)).digest);
    expect((await plan(request, files)).digest).toMatch(/^[0-9a-f]{64}$/);
  });

  test('a plan is not stored', async ({ request }) => {
    const result = await planRaw(request, await exportTree(request));
    expect((result.body.data as { id?: unknown }).id).toBe(planOf(result).digest);
    // Core answers `private, no-store`; the edge's `api` header profile serves `no-store`.
    expect(result.headers['cache-control']).toContain('no-store');
    expect(result.headers.location).toBeUndefined();
    const read = await call(request, 'GET', `/api/admin/config/plans/${String((result.body.data as { id?: unknown }).id)}`);
    expect([404, 405]).toContain(read.status);
  });

  test('a tampered sealed tree is refused', async ({ request }) => {
    const files = await exportTree(request);
    const tampered = withItem(files, 'collections', name, (item) => {
      item.description = 'not what the manifest hashed';
    });
    errorWithCode(await planRaw(request, tampered), 422, 'TREE_INVALID');
  });

  test('an unknown type is an error', async ({ request }) => {
    const files = added(authored(await exportTree(request)), 'no-such-type', 'x', { name: 'x' });
    errorWithCode(await planRaw(request, files, { mode: 'full' }), 422, 'TREE_INVALID');
  });

  test('a path that disagrees with its key is refused', async ({ request }) => {
    const files = added(authored(await exportTree(request)), 'collections', uniqueName(), await collectionItem(request, uniqueName(), { displayName: 'x' }));
    errorWithCode(await planRaw(request, files, { mode: 'full' }), 422, 'TREE_INVALID');
  });

  test('a mode that disagrees with the selection is refused', async ({ request }) => {
    const sealed = await exportTree(request);
    errorWithCode(await planRaw(request, sealed, { mode: 'merge' }), 400, 'INVALID_PAYLOAD');
  });

  test('an empty full tree is refused', async ({ request }) => {
    errorWithCode(await planRaw(request, [], { mode: 'full' }), 422, 'TREE_EMPTY');
  });

  test('a read-only type is not writable', async ({ request }) => {
    const files = added(authored(await exportTree(request)), 'permissions', 'NEW_PERMISSION', {
      name: 'NEW_PERMISSION',
      displayName: 'New permission',
      category: 'Application Setup',
    });
    errorWithCode(await planRaw(request, files, { mode: 'full' }), 422, 'ITEM_NOT_WRITABLE');
  });

  test('an unresolved reference refuses the plan', async ({ request }) => {
    const missing = uniqueName();
    const files = added(authored(await exportTree(request)), 'fields', `${missing}.title`, fieldItem(missing, 'title'));
    errorWithCode(await planRaw(request, files, { mode: 'full' }), 422, 'REFERENCE_UNRESOLVED');
  });

  test('a missing overlay entry names the item', async ({ request }) => {
    await withEnvironmentValue(request, async () => {
      const files = (await exportTree(request)).filter((file) => file.path !== MANIFEST && !file.path.startsWith('environments/'));
      expect(files.some((file) => file.content.includes('"$knEnv"'))).toBe(true);
      const result = await planRaw(request, files, { mode: 'full' });
      const error = errorWithCode(result, 422, 'OVERLAY_MISMATCH');
      expect(isRecord(error.meta) && typeof error.meta.key).toBe('string');
    });
  });

  test('a plan needs setup permissions', async ({ request }) => {
    test.skip(member === null, 'MEMBER_TOKEN is not set');
    if (member === null) return;
    const result = await planRaw(request, authored(await exportTree(request)), { mode: 'full' }, member);
    expect(result.status, show(result)).toBe(403);
  });

  test('anonymous is refused', async ({ request }) => {
    const result = await planRaw(request, [], { mode: 'full' }, anonymous);
    expect(result.status, show(result)).toBe(401);
  });

  test('the plan binds its tree, its base and its mode', async ({ request }) => {
    const attributes = attributesOf(await planRaw(request, await exportTree(request)));
    for (const key of ['digest', 'treeDigest', 'baseDigest', 'environment', 'mode', 'empty', 'steps']) {
      expect(attributes[key], key).toBeDefined();
    }
  });
});
