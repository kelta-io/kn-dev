/** Draft P2/31 apply contracts. Real Next HTTP against a stack; nothing here runs until the slice lands. */
import { expect, test } from '@playwright/test';
import { attributesOf, call, errorWithCode, isRecord, patClient, show, uniqueName } from '../support/api';
import { collectionItem, createCollection, createField, createRecord, describeCollection, dropCollection, fieldItem, fieldKey, type Built } from '../support/fixtures';
import { added, applying, applyRaw, applyTree, authored, exportTree, fileOf, plan, withItem, without } from '../support/tree';
import { forSlice } from '../support/slices';

/** A field name stage 8's validator refuses and a plan, which runs no validator, does not. */
const RESERVED = 'attributes';

test.describe('apply', forSlice('p2/31'), () => {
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

  test('apply needs a plan digest', async ({ request }) => {
    const files = authored(await exportTree(request));
    errorWithCode(await applyRaw(request, files, {}), 400, 'INVALID_PAYLOAD');
  });

  test('a stale plan is refused', async ({ request }) => {
    const files = withItem(authored(await exportTree(request)), 'collections', name, (item) => {
      item.description = 'stale';
    });
    const planned = await plan(request, files);
    await describeCollection(request, built, 'written in between');
    const error = errorWithCode(await applyRaw(request, files, applying(planned)), 409, 'PLAN_STALE');
    expect(isRecord(error.meta) && error.meta.currentPlanDigest).toBeTruthy();
  });

  test('applying twice changes nothing', async ({ request }) => {
    const files = withItem(authored(await exportTree(request)), 'collections', name, (item) => {
      item.description = 'twice';
    });
    const first = await applyTree(request, files);
    expect(first.status, show(first)).toBe(201);
    const second = await applyTree(request, files);
    expect(second.status, show(second)).toBe(200);
    expect(second.body.meta).toMatchObject({ outcome: 'no-changes' });
  });

  test('an omitted attribute is cleared', async ({ request }) => {
    const set = withItem(authored(await exportTree(request)), 'fields', title(), (item) => {
      item.description = 'to be cleared';
    });
    expect((await applyTree(request, set)).status).toBe(201);
    const cleared = withItem(set, 'fields', title(), (item) => {
      delete item.description;
    });
    expect((await applyTree(request, cleared)).status).toBe(201);
    const stored = JSON.parse(fileOf(await exportTree(request), 'fields', title()).content) as Record<string, unknown>;
    expect(stored.description).toBeUndefined();
  });

  test('a display field applies through the deferred pass', async ({ request }) => {
    const created = uniqueName();
    const key = fieldKey(created, 'title');
    let files = authored(await exportTree(request));
    files = added(files, 'collections', created, await collectionItem(request, created, { displayFieldId: key }));
    files = added(files, 'fields', key, fieldItem(created, 'title'));
    const result = await applyTree(request, files);
    expect(result.status, show(result)).toBe(201);
    const stored = JSON.parse(fileOf(await exportTree(request), 'collections', created).content) as Record<string, unknown>;
    expect(stored.displayFieldId).toBe(key);
    await applyTree(request, without(without(files, 'fields', key), 'collections', created), { allowDestructive: true });
  });

  test('a collection with a display field can be deleted', async ({ request }) => {
    const created = uniqueName();
    const key = fieldKey(created, 'title');
    const before = authored(await exportTree(request));
    let files = added(before, 'collections', created, await collectionItem(request, created, { displayFieldId: key }));
    files = added(files, 'fields', key, fieldItem(created, 'title'));
    expect((await applyTree(request, files)).status).toBe(201);
    const removed = await applyTree(request, before, { allowDestructive: true });
    expect(removed.status, show(removed)).toBe(201);
    expect((await call(request, 'GET', `/api/${created}`)).status).toBe(404);
  });

  test('a display field can be repointed and the old field deleted', async ({ request }) => {
    const set = withItem(authored(await exportTree(request)), 'collections', name, (item) => {
      item.displayFieldId = notes();
    });
    expect((await applyTree(request, set)).status).toBe(201);
    const extra = fieldKey(name, 'extra');
    const withExtra = added(set, 'fields', extra, fieldItem(name, 'extra'));
    expect((await applyTree(request, withExtra)).status).toBe(201);
    const pointed = withItem(withExtra, 'collections', name, (item) => {
      item.displayFieldId = extra;
    });
    const result = await applyTree(request, without(pointed, 'fields', notes()), { allowDestructive: true });
    expect(result.status, show(result)).toBe(201);
    await createField(request, built, 'notes');
  });

  test('a PAT needs the setting for a destructive apply', async ({ request }) => {
    test.skip(patClient === null, 'PAT_TOKEN is not set');
    if (patClient === null) return;
    const files = without(authored(await exportTree(request)), 'fields', title());
    const planned = await plan(request, files, { mode: 'full' }, patClient);
    const refused = await applyRaw(request, files, applying(planned, true), patClient);
    errorWithCode(refused, 403, 'DESTRUCTIVE_NEEDS_SESSION');
  });

  test('a PAT cannot write a guard setting', async ({ request }) => {
    test.skip(patClient === null, 'PAT_TOKEN is not set');
    if (patClient === null) return;
    const body = { data: { type: 'setting-values', attributes: { key: 'config.apply.destructive-by-pat', value: true } } };
    errorWithCode(await call(request, 'POST', '/api/setting-values', body, patClient), 403, 'DESTRUCTIVE_NEEDS_SESSION');
  });

  test('a PAT cannot delete by the resource route', async ({ request }) => {
    test.skip(patClient === null, 'PAT_TOKEN is not set');
    if (patClient === null) return;
    const scratch = await createCollection(request);
    try {
      const path = `/api/collections/${scratch.id}?confirmDestructive=true`;
      errorWithCode(await call(request, 'DELETE', path, undefined, patClient), 403, 'DESTRUCTIVE_NEEDS_SESSION');
    } finally {
      await dropCollection(request, scratch);
    }
  });

  test('an approval lets a PAT apply that digest once', async ({ request }) => {
    test.skip(patClient === null, 'PAT_TOKEN is not set');
    if (patClient === null) return;
    const extra = fieldKey(name, 'approved');
    const set = added(authored(await exportTree(request)), 'fields', extra, fieldItem(name, 'approved'));
    expect((await applyTree(request, set)).status).toBe(201);
    const files = without(set, 'fields', extra);
    const planned = await plan(request, files, { mode: 'full' }, patClient);
    const approved = await call(request, 'POST', '/api/admin/config/approvals', {
      data: { type: 'config-approvals', attributes: { environment: 'default', mode: 'full', files, planDigest: planned.digest } },
    });
    expect(approved.status, show(approved)).toBe(201);
    const applied = await applyRaw(request, files, applying(planned, true), patClient);
    expect(applied.status, show(applied)).toBe(201);
    expect((await applyRaw(request, set, applying(planned, true), patClient)).status).toBeGreaterThanOrEqual(400);
  });

  test('a destructive plan needs allowDestructive', async ({ request }) => {
    const id = await createRecord(request, built, { notes: 'still here' });
    const files = without(authored(await exportTree(request)), 'fields', notes());
    const planned = await plan(request, files);
    errorWithCode(await applyRaw(request, files, applying(planned)), 409, 'DESTRUCTIVE_NOT_ALLOWED');
    const read = await call(request, 'GET', `/api/${name}/${id}`);
    expect(attributesOf(read).notes).toBe('still here');
  });

  test('apply runs the write pipeline', async ({ request }) => {
    // The same reserved name, by the resource route and by apply: one validator answers both.
    const direct = await call(request, 'POST', '/api/fields', {
      data: {
        type: 'fields',
        attributes: { name: RESERVED, displayName: RESERVED, fieldType: 'STRING' },
        relationships: { collectionId: { data: { type: 'collections', id: built.id } } },
      },
    });
    const files = added(authored(await exportTree(request)), 'fields', fieldKey(name, RESERVED), fieldItem(name, RESERVED));
    const applied = await applyTree(request, files);
    expect(applied.status, show(applied)).toBe(direct.status);
  });

  test('a validator refusal at apply leaves nothing', async ({ request }) => {
    const before = await exportTree(request);
    const collection = uniqueName();
    let files = authored(before);
    files = added(files, 'collections', collection, await collectionItem(request, collection));
    files = added(files, 'fields', fieldKey(collection, RESERVED), fieldItem(collection, RESERVED));
    const planned = await plan(request, files);
    const result = await applyRaw(request, files, applying(planned));
    expect(result.status, show(result)).toBeGreaterThanOrEqual(400);
    expect(await exportTree(request)).toEqual(before);
  });

  test('a failure rolls back the DDL too', async ({ request }) => {
    const collection = uniqueName();
    let files = authored(await exportTree(request));
    files = added(files, 'collections', collection, await collectionItem(request, collection));
    files = added(files, 'fields', fieldKey(collection, RESERVED), fieldItem(collection, RESERVED));
    const planned = await plan(request, files);
    await applyRaw(request, files, applying(planned));
    const read = await call(request, 'GET', `/api/${collection}`);
    expect(read.status, show(read)).toBe(404);
  });

  test('drift is a non-empty full plan', async ({ request }) => {
    const files = authored(await exportTree(request));
    await describeCollection(request, built, uniqueName('drift'));
    const found = await plan(request, files);
    expect(found.empty).toBe(false);
  });

  test('an apply is recorded', async ({ request }) => {
    const files = withItem(authored(await exportTree(request)), 'collections', name, (item) => {
      item.description = uniqueName('recorded');
    });
    const result = await applyTree(request, files);
    expect(result.status, show(result)).toBe(201);
    const id = String((result.body.data as { id?: unknown }).id);
    const read = await call(request, 'GET', `/api/admin/config/applies/${id}`);
    expect(attributesOf(read)).toMatchObject({ outcome: 'applied', environment: 'default', mode: 'full' });
    expect(JSON.stringify(read.body)).not.toContain('"files"');
  });

  test('history names the apply', async ({ request }) => {
    const files = withItem(authored(await exportTree(request)), 'collections', name, (item) => {
      item.description = uniqueName('history');
    });
    const result = await applyTree(request, files);
    expect(result.status, show(result)).toBe(201);
    const id = String((result.body.data as { id?: unknown }).id);
    const versions = await call(request, 'GET', `/api/collections/${built.id}/_history`);
    expect(JSON.stringify(versions.body)).toContain('APPLY');
    expect(JSON.stringify(versions.body)).toContain(id);
  });

  test('a refused apply is recorded', async ({ request }) => {
    const files = without(authored(await exportTree(request)), 'fields', notes());
    const planned = await plan(request, files);
    await applyRaw(request, files, applying(planned));
    const list = await call(request, 'GET', '/api/admin/config/applies');
    const rows = Array.isArray(list.body.data) ? list.body.data.filter(isRecord) : [];
    expect(JSON.stringify(rows[0])).toContain('DESTRUCTIVE_NOT_ALLOWED');
  });

  test('an oversized tree is refused whole', async ({ request }) => {
    const before = await exportTree(request);
    const files = [...authored(before), { path: 'sidecars/padding.txt', content: 'x'.repeat(40 * 1024 * 1024) }];
    // The server answers 413 from the length before reading the body, and may close the socket
    // while the client is still sending: a reset is the same refusal, seen from the client.
    const result = await applyRaw(request, files, { planDigest: '0'.repeat(64) }).catch((error: unknown) => {
      if (/ECONNRESET|EPIPE|socket hang up/.test(String(error))) return null;
      throw error;
    });
    if (result !== null) expect(result.status, show(result)).toBe(413);
    expect(await exportTree(request)).toEqual(before);
  });
});
