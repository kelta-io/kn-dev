/** Draft P2/31 plan contracts. Real Next HTTP against a stack; nothing here runs until the slice lands. */
import { expect, test } from '@playwright/test';
import { anonymous, attributesOf, call, errorWithCode, isRecord, member, show, uniqueName } from '../support/api';
import { createCollection, createField, createRecord, dropCollection, fieldItem, fieldKey, type Built } from '../support/fixtures';
import { added, authored, encodeKey, exportTree, MANIFEST, plan, planOf, planRaw, step, withItem, without } from '../support/tree';
import { forSlice } from '../support/slices';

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
    files = added(files, 'collections', other, { name: other, displayName: other });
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
    const files = await exportTree(request);
    const grant = authored(files).find((file) => file.path.startsWith('profile-system-permissions/'));
    test.skip(grant === undefined, 'the tenant has no edited grant to remove');
    const found = await plan(request, authored(files).filter((file) => file !== grant));
    expect(Array.isArray(found.attributes.access) && found.attributes.access.length).toBeGreaterThan(0);
  });

  test('a grant addition needs consent', async ({ request }) => {
    const files = await exportTree(request);
    const grant = authored(files).find((file) => file.path.startsWith('profile-system-permissions/'));
    test.skip(grant === undefined, 'the tenant has no edited grant to change');
    if (grant === undefined) return;
    const item = JSON.parse(grant.content) as Record<string, unknown>;
    item.granted = item.granted !== true;
    const edited = authored(files).map((file) => (file === grant ? { path: file.path, content: `${JSON.stringify(item, null, 2)}\n` } : file));
    expect((await plan(request, edited)).steps.every((entry) => entry.destructive === true)).toBe(true);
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
    const grants = authored(await exportTree(request)).filter((file) => file.path.startsWith('profile-system-permissions/'));
    test.skip(grants.length === 0, 'the caller holds its access through unedited package rows');
    const files = authored(await exportTree(request)).filter((file) => !grants.includes(file));
    expect((await plan(request, files)).attributes.selfLockout).toBe(true);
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
    const files = added(authored(await exportTree(request)), 'collections', uniqueName(), { name: uniqueName(), displayName: 'x' });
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
    const files = (await exportTree(request)).filter((file) => file.path !== MANIFEST && !file.path.startsWith('environments/'));
    const hasPlaceholder = files.some((file) => file.content.includes('"$knEnv"'));
    test.skip(!hasPlaceholder, 'the tenant has no environment value');
    const result = await planRaw(request, files, { mode: 'full' });
    const error = errorWithCode(result, 422, 'OVERLAY_MISMATCH');
    expect(isRecord(error.meta) && typeof error.meta.key).toBe('string');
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
