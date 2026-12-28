// Every config item as the items API serves it (kn-dev spec p2/08 → The item form, Natural keys,
// Tree membership, API). Kelta Next only.
import { expect, test } from '@playwright/test';
import { call, codePointCompare, isRecord, show, uniqueName } from '../support/api';
import { createCollection, createField, dropCollection } from '../support/builders';
import { configTypes, item, itemCount, items, naturalKeyOf, compileSchema, typeSchema, type JsonObject } from '../support/config';
import { forSlice, sliceBuilt } from '../support/slices';

const AUDIT = ['createdAt', 'createdBy', 'updatedAt', 'updatedBy'];
const PACKAGE = /^(core|module:[a-z][a-z0-9-]*|bundle:[a-z][a-z0-9-]*)$/;

test.describe('config items', forSlice('p2/08'), () => {
  test('every item is its item form and validates against its type schema', async ({ request }) => {
    // It reads every item of every type, which a gate stack holds many of by now. The checks
    // collect problems and assert once: an `expect` per value, each a reported step, took
    // Phase 3's catalog past ten minutes (gate 42976224571), while reading it takes 26 s.
    test.setTimeout(600_000);
    const problems: string[] = [];
    for (const t of await configTypes(request)) {
      const { schema } = await typeSchema(request, t.name);
      const validate = compileSchema(schema);
      const props = schema.properties as JsonObject;
      for (const it of await items(request, t.name)) {
        const where = `${t.name}/${it.key}`;
        if (it.type !== t.name) problems.push(`${where}: type ${it.type}`);
        if (!validate(it.content)) problems.push(`${where}: ${JSON.stringify(validate.errors ?? [])}`);
        for (const name of ['id', 'tenantId', ...AUDIT]) {
          if (Object.hasOwn(it.content, name)) problems.push(`${where} has ${name}`);
        }
        for (const [name, value] of Object.entries(it.content)) {
          if (value === null) problems.push(`${where}.${name} is null`);
          const p = props[name];
          if (!isRecord(p)) {
            problems.push(`${where}.${name} is not a property of the schema`);
            continue;
          }
          if (p.readOnly !== undefined) problems.push(`${where}.${name} is read-only`);
          if (p['x-kn-derived'] !== undefined) problems.push(`${where}.${name} is derived`);
        }
      }
    }
    expect(problems).toEqual([]);
  });

  test('every key is R30 over the content, keys are unique and sorted', async ({ request }) => {
    for (const t of await configTypes(request)) {
      const { schema } = await typeSchema(request, t.name);
      const keys: string[] = [];
      for (const it of await items(request, t.name)) {
        expect(it.key, `${t.name}: ${JSON.stringify(it.content)}`).toBe(naturalKeyOf(schema, it.content));
        keys.push(it.key);
      }
      expect(new Set(keys).size, `${t.name}: keys unique`).toBe(keys.length);
      expect(keys, `${t.name}: sorted by key`).toEqual([...keys].sort(codePointCompare));
    }
  });

  test('a type has one item per record', async ({ request }) => {
    for (const t of await configTypes(request)) {
      const records = await call(request, 'GET', `/api/${t.name}?page[size]=1`);
      expect(records.status, show(records)).toBe(200);
      const meta = isRecord(records.body.meta) ? records.body.meta : {};
      const page = isRecord(meta.page) ? meta.page : {};
      expect((await items(request, t.name)).length, t.name).toBe(Number(page.total));
    }
  });

  test('provenance, modified, personal and inTree follow the rules', async ({ request }) => {
    for (const t of await configTypes(request)) {
      for (const it of await items(request, t.name)) {
        const where = `${t.name}/${it.key}`;
        const fromPackage = PACKAGE.test(it.provenance);
        expect(fromPackage || it.provenance === 'tenant' || it.provenance === 'platform', where).toBe(true);
        if (!fromPackage) expect(it.modified, `${where}: modified is for package items`).toBe(false);
        if (t.personalField === null) expect(it.personal, where).toBe(false);
        expect(it.inTree, where).toBe(
          !it.personal && !t.readOnly && (it.provenance === 'tenant' || (fromPackage && it.modified)),
        );
        if (t.readOnly) expect(it.provenance, `${where}: a read-only type has no tenant item`).not.toBe('tenant');
      }
    }
  });

  test.describe('a tenant collection', () => {
    let collectionId = '';
    let name = '';

    test.beforeAll(async ({ request }) => {
      if (!sliceBuilt('p2/08')) return;
      name = uniqueName();
      collectionId = await createCollection(request, name);
      await createField(request, collectionId, { name: 'title', type: 'STRING' });
    });

    test.afterAll(async ({ request }) => {
      if (collectionId !== '') await dropCollection(request, collectionId);
    });

    test('is tenant provenance and in the tree; its audit field rows are platform', async ({ request }) => {
      const collection = await item(request, 'collections', name);
      expect(collection).toMatchObject({ provenance: 'tenant', modified: false, personal: false, inTree: true });
      expect(collection?.content.name).toBe(name);
      const title = await item(request, 'fields', `${name}.title`);
      expect(title).toMatchObject({ provenance: 'tenant', inTree: true });
      expect(title?.content).toMatchObject({ collectionId: name, name: 'title', fieldType: 'STRING' });
      for (const audit of AUDIT) {
        expect(await item(request, 'fields', `${name}.${audit}`), audit).toMatchObject({ provenance: 'platform', inTree: false });
      }
    });

    test('system definition rows are platform and seeded catalog rows are core', async ({ request }) => {
      expect(await item(request, 'collections', 'collections')).toMatchObject({ provenance: 'platform', inTree: false });
      expect(await item(request, 'fields', 'collections.name')).toMatchObject({ provenance: 'platform', inTree: false });
      expect(await item(request, 'field-types', 'STRING')).toMatchObject({ provenance: 'core', modified: false, inTree: false });
    });

    test('filters by key, provenance and inTree', async ({ request }) => {
      const byKey = await items(request, 'collections', { key: name });
      expect(byKey.map((i) => i.key)).toEqual([name]);
      expect(await items(request, 'collections', { key: `${name}-absent` })).toEqual([]);
      expect(await itemCount(request, 'collections', { key: `${name}-absent` })).toBe(0);
      const tenant = await items(request, 'collections', { provenance: 'tenant' });
      expect(await itemCount(request, 'collections', { provenance: 'tenant' })).toBe(tenant.length);
      expect(tenant.every((i) => i.provenance === 'tenant')).toBe(true);
      expect(tenant.map((i) => i.key)).toContain(name);
      const outside = await items(request, 'collections', { inTree: 'false' });
      expect(outside.every((i) => !i.inTree)).toBe(true);
      expect(outside.map((i) => i.key)).not.toContain(name);
    });

    test('items are paged with the record list meta', async ({ request }) => {
      const result = await call(request, 'GET', '/api/admin/config/types/fields/items?page[number]=1&page[size]=2');
      expect(result.status, show(result)).toBe(200);
      const data = Array.isArray(result.body.data) ? result.body.data : [];
      expect(data.length).toBe(2);
      // `meta.page` (spec p2/40 D5)
      const meta = isRecord(result.body.meta) ? result.body.meta : {};
      const page = isRecord(meta.page) ? meta.page : {};
      expect(page).toMatchObject({ number: 1, size: 2 });
      expect(Number(page.total)).toBeGreaterThanOrEqual(5);
      expect(Number(page.totalPages)).toBe(Math.ceil(Number(page.total) / 2));
      expect(await itemCount(request, 'fields')).toBe(Number(page.total));
    });
  });
});
