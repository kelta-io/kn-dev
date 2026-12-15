// Every collection's JSON Schema on its collection-definitions resource, and the record API's
// agreement with it: what @kn/sdk generates record types from (kn-dev spec p2/10 → The
// collection schema, K1–K8; §6 black-box rows R19–R24). Kelta Next only.
import { expect, test } from '@playwright/test';
import { call, codePointCompare, isRecord, resourceOf, resourcesOf, show } from '../support/api';
import {
  allPages,
  canonicalCompact,
  collectionTypeSchemaCheck,
  createField,
  createFixture,
  definition,
  definitions,
  disagreements,
  dropFixture,
  recordFormOf,
  sampleValue,
  schemaHashOf,
  type Fixture,
} from '../support/collection-schemas';
import { configTypes, compileSchema, type JsonObject } from '../support/config';
import { forSlice } from '../support/slices';

test.describe('collection schemas', forSlice('p2/10'), () => {
  let fixture: Fixture;

  test.beforeAll(async ({ request }) => {
    fixture = await createFixture(request);
  });

  test.afterAll(async ({ request }) => {
    if (fixture !== undefined) await dropFixture(request, fixture);
  });

  test('the definitions list holds every collection, sorted, with schema and schemaHash', async ({ request }) => {
    const defs = await definitions(request);
    const names = defs.map((d) => d.name);
    expect([...names].sort(codePointCompare), 'sorted by name').toEqual(names);
    expect(new Set(names).size, 'each collection once').toBe(names.length);
    expect(names).toContain(fixture.subject.name);
    expect(names).toContain(fixture.target.name);
    for (const d of defs) expect(d.schema['x-kn-type'], `${d.name}: x-kn-type`).toBe(d.name);
    const { data } = await allPages(request, '/api/collections?page[size]=50');
    const collections = new Set(data.filter(isRecord).map((r) => String((r.attributes as Record<string, unknown>)?.name)));
    for (const name of names) expect(collections.has(name), `${name} is a collection`).toBe(true);
  });

  test('filter[name] and paging read the definitions list', async ({ request }) => {
    const one = await call(request, 'GET', `/api/collection-definitions?filter[name][eq]=${encodeURIComponent(fixture.subject.name)}`);
    expect(one.status, show(one)).toBe(200);
    expect(resourcesOf(one).map((r) => r.id)).toEqual([fixture.subject.name]);
    const first = await call(request, 'GET', '/api/collection-definitions?page[size]=1');
    expect(first.status, show(first)).toBe(200);
    expect(resourcesOf(first)).toHaveLength(1);
    const meta = isRecord(first.body.meta) && isRecord(first.body.meta.page) ? first.body.meta.page : {};
    expect(meta.size, show(first)).toBe(1);
    expect(typeof meta.total === 'number' && meta.total >= 2, show(first)).toBe(true);
    const links = isRecord(first.body.links) ? first.body.links : {};
    expect(typeof links.next, `a next link: ${show(first)}`).toBe('string');
  });

  test("a config type's collection schema is its config type schema", async ({ request }) => {
    for (const t of await configTypes(request)) {
      const typeRead = await call(request, 'GET', `/api/admin/config/types/${encodeURIComponent(t.name)}`);
      expect(typeRead.status, show(typeRead)).toBe(200);
      const configSchema = resourceOf(typeRead).attributes.schema as JsonObject;
      const def = await definition(request, t.name);
      expect(JSON.stringify(sortedCopy(def.schema)), `${t.name}: one generator, one document`).toBe(JSON.stringify(sortedCopy(configSchema)));
    }
  });

  test('every collection schema is a collection type schema and compiles alone', async ({ request }) => {
    const check = collectionTypeSchemaCheck();
    for (const d of await definitions(request)) {
      expect(check(d.schema), `${d.name}: ${JSON.stringify(check.errors)}`).toBe(true);
      expect(() => compileSchema(d.schema), `${d.name} compiles alone`).not.toThrow();
      const props = isRecord(d.schema.properties) ? Object.keys(d.schema.properties) : [];
      for (const audit of ['id', 'createdAt', 'createdBy', 'updatedAt', 'updatedBy']) {
        expect(props, `${d.name} has no ${audit} property`).not.toContain(audit);
      }
    }
  });

  test("a tenant's own collection schema has no $id, package or natural key, and its lookup is a by-id reference", async ({ request }) => {
    const d = await definition(request, fixture.subject.name);
    expect(d.schema.$id).toBeUndefined();
    expect(d.schema['x-kn-package']).toBeUndefined();
    expect(d.schema['x-kn-natural-key']).toBeUndefined();
    const props = d.schema.properties as JsonObject;
    const account = props.account as JsonObject;
    expect(account['x-kn-ref'], JSON.stringify(account)).toMatchObject({ by: 'id', type: fixture.target.name });
    expect(d.schema.required).toEqual(expect.arrayContaining(['title', 'account']));
  });

  test('schemaHash is the SHA-256 of the canonical compact schema', async ({ request }) => {
    const d = await definition(request, fixture.subject.name);
    expect(d.schemaHash).toBe(schemaHashOf(d.schema));
    // Compact: no whitespace between tokens (a space inside a title or description is content).
    expect(canonicalCompact(d.schema).replace(/"(?:[^"\\]|\\.)*"/g, '""')).not.toMatch(/\s/);
  });

  test('schemaHash changes when a field is added, and only then', async ({ request }) => {
    const before = await definition(request, fixture.target.name);
    const again = await definition(request, fixture.target.name);
    expect(again.schemaHash, 'no change, same hash').toBe(before.schemaHash);
    await createField(request, fixture.target.id, { name: 'code', type: 'STRING' });
    const after = await definition(request, fixture.target.name);
    expect(after.schemaHash, 'a field added').not.toBe(before.schemaHash);
    expect(Object.keys(after.schema.properties as JsonObject)).toContain('code');
    expect((await definition(request, fixture.target.name)).schemaHash).toBe(after.schemaHash);
  });

  test('a create built from the schema alone succeeds', async ({ request }) => {
    const target = await call(request, 'POST', `/api/${fixture.target.name}`, {
      data: { type: fixture.target.name, attributes: { name: 'linked' } },
    });
    expect(target.status, show(target)).toBe(201);
    const targetId = resourceOf(target).id;
    const { schema } = await definition(request, fixture.subject.name);
    const form = recordFormOf(schema);
    const props = schema.properties as JsonObject;
    const attributes: Record<string, unknown> = {};
    const relationships: Record<string, unknown> = {};
    for (const name of (schema.required as string[] | undefined) ?? []) {
      const relTarget = form.relationships.get(name);
      if (relTarget !== undefined) {
        expect(relTarget).toBe(fixture.target.name);
        relationships[name] = { data: { type: relTarget, id: targetId } };
      } else {
        const value = sampleValue(props[name] as JsonObject);
        expect(value, `${name} can be filled from its schema`).not.toBeUndefined();
        attributes[name] = value;
      }
    }
    const created = await call(request, 'POST', `/api/${fixture.subject.name}`, {
      data: { type: fixture.subject.name, attributes, relationships },
    });
    expect(created.status, show(created)).toBe(201);
    expect(disagreements(fixture.subject.name, form, created.body.data)).toEqual([]);
  });

  test("a user collection's records agree with its schema, references as relationships", async ({ request }) => {
    const target = await call(request, 'POST', `/api/${fixture.target.name}`, {
      data: { type: fixture.target.name, attributes: { name: 'full' } },
    });
    expect(target.status, show(target)).toBe(201);
    const created = await call(request, 'POST', `/api/${fixture.subject.name}`, {
      data: {
        type: fixture.subject.name,
        attributes: { title: 'every type', count: 3, amount: 2.5, done: false, dueOn: '2026-03-04', seenAt: '2026-03-04T05:06:07Z', details: { a: [1, 'b'] } },
        relationships: { account: { data: { type: fixture.target.name, id: resourceOf(target).id } } },
      },
    });
    expect(created.status, show(created)).toBe(201);
    const form = recordFormOf((await definition(request, fixture.subject.name)).schema);
    // `orgNode` is every record's node (kn-dev spec p9/03).
    expect([...form.relationships.keys()].sort()).toEqual(['account', 'orgNode']);
    const list = await call(request, 'GET', `/api/${fixture.subject.name}?page[size]=50`);
    expect(list.status, show(list)).toBe(200);
    const problems = (list.body.data as unknown[]).flatMap((r) => disagreements(fixture.subject.name, form, r));
    expect(problems).toEqual([]);
    const one = await call(request, 'GET', `/api/${fixture.subject.name}/${resourceOf(created).id}`);
    expect(disagreements(fixture.subject.name, form, one.body.data)).toEqual([]);
  });

  test('every served record agrees with its collection schema', async ({ request }) => {
    const problems: string[] = [];
    for (const d of await definitions(request)) {
      const page = await call(request, 'GET', `/api/${encodeURIComponent(d.name)}?page[size]=20`);
      if (page.status === 403 || page.status === 404) continue; // not readable as records by this caller
      // `/api/tenants` is the platform tenant API (spec p2/40): its resource is the caller's own
      // tenant (name, slug), not a record of the `tenants` collection.
      if (d.name === 'tenants') continue;
      expect(page.status, `${d.name}: ${show(page)}`).toBe(200);
      const form = recordFormOf(d.schema);
      for (const record of page.body.data as unknown[]) problems.push(...disagreements(d.name, form, record));
    }
    expect(problems).toEqual([]);
  });
});

/** A copy with every object's keys in code-point order, so two equal values stringify alike. */
function sortedCopy(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(sortedCopy);
  if (!isRecord(value)) return value;
  const out: Record<string, unknown> = {};
  for (const key of Object.keys(value).sort(codePointCompare)) out[key] = sortedCopy(value[key]);
  return out;
}
