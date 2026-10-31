/**
 * P1.03 — the generic record validator and write-pipeline stages over HTTP
 * (spec: kn-dev/specs/p1/03-kernel-metadata.md).
 *
 * Draft for kn-acceptance `api/`. Black-box: HTTP only. Status: not yet run. See README.md.
 *
 * Covers R6–R10, R12–R17, R24 (should pass on both stacks) and C8 (new-stack only).
 *
 * The fixture is one user collection with these fields (created through the field API, so the
 * shapes follow today's `fields` collection: `constraints`, `uniqueConstraint`,
 * `defaultValue`, `referenceTarget`, `systemMaintained`):
 *
 *   title     "string", required, constraints {maxLength: 10, pattern: "^[A-Z]"}
 *   count     "INTEGER", constraints {minValue: 0, maxValue: 100}
 *   ratio     "number"   (alias, stored as DOUBLE)
 *   flag      "boolean"
 *   day       "date"
 *   status    "string", constraints {enumValues: ["draft", "done"]}, defaultValue "draft"
 *   code      "string", uniqueConstraint
 *   parentId  "lookup" to the fixture collection itself
 *   managed   "string", systemMaintained
 *
 * Environment (beyond support.ts):
 *   FIELD_IMMUTABLE_PROBE   optional, "collection:field:value": a collection with a field-level
 *                           immutable field, and a value that creates a valid record with only
 *                           that field set (C8). The C8 case skips without it, because no
 *                           Phase 1 collection has such a field.
 */
import { test, expect } from '@playwright/test';
import {
  RUN_KN_ONLY,
  addField,
  call,
  createCollection,
  deleteCollection,
  errorAt,
  errorsOf,
  postRecord,
  resourceOf,
  tenantA,
  type ApiResult,
  type Resource,
} from './support';

const RANDOM_ID = '01900000-0000-7000-8000-000000000000';

let fixture: Resource;
let name: string;
let titleFieldId: string;
let spare: Resource;

test.describe.configure({ mode: 'serial' });

test.describe('P1.03 validation', () => {
  test.beforeAll(async ({ request }) => {
    fixture = await createCollection(request, tenantA);
    name = String(fixture.attributes.name);
    const title = await addField(request, tenantA, fixture.id, {
      name: 'title', displayName: 'Title', type: 'string', required: true,
      constraints: { maxLength: 10, pattern: '^[A-Z]' },
    });
    titleFieldId = title.id;
    await addField(request, tenantA, fixture.id, {
      name: 'count', displayName: 'Count', type: 'INTEGER', constraints: { minValue: 0, maxValue: 100 },
    });
    await addField(request, tenantA, fixture.id, { name: 'ratio', displayName: 'Ratio', type: 'number' });
    await addField(request, tenantA, fixture.id, { name: 'flag', displayName: 'Flag', type: 'boolean' });
    await addField(request, tenantA, fixture.id, { name: 'day', displayName: 'Day', type: 'date' });
    await addField(request, tenantA, fixture.id, {
      name: 'status', displayName: 'Status', type: 'string',
      constraints: { enumValues: ['draft', 'done'] }, defaultValue: 'draft',
    });
    await addField(request, tenantA, fixture.id, {
      name: 'code', displayName: 'Code', type: 'string', uniqueConstraint: true,
    });
    await addField(request, tenantA, fixture.id, {
      name: 'parentId', displayName: 'Parent', type: 'lookup', referenceTarget: name,
    });
    await addField(request, tenantA, fixture.id, {
      name: 'managed', displayName: 'Managed', type: 'string', systemMaintained: true,
    });
    spare = await createCollection(request, tenantA);
  });

  test.afterAll(async ({ request }) => {
    if (fixture !== undefined) await deleteCollection(request, tenantA, fixture.id);
    if (spare !== undefined) await deleteCollection(request, tenantA, spare.id);
  });

  function create(request: Parameters<typeof postRecord>[0], attributes: Record<string, unknown>): Promise<ApiResult> {
    return postRecord(request, tenantA, name, attributes);
  }

  test('system-maintained field refuses an API value', async ({ request }) => {
    const result = await create(request, { title: 'Abc', managed: 'x' });
    expect(result.status, JSON.stringify(result.body)).toBe(400);
    const error = errorAt(result, 'managed', 'systemMaintained');
    expect(error.detail).toBe(
      `Field 'managed' on collection '${name}' is system-maintained and cannot be written through the API`,
    );
  });

  test('fields.collectionId is immutable', async ({ request }) => {
    const moved = await call(request, tenantA, 'PATCH', `/api/fields/${titleFieldId}`, {
      data: { type: 'fields', id: titleFieldId, attributes: { collectionId: spare.id } },
    });
    expect(moved.status, JSON.stringify(moved.body)).toBe(400);
    const error = errorAt(moved, 'collectionId', 'immutable');
    expect(error.detail).toBe('Field is immutable and cannot be updated');

    const same = await call(request, tenantA, 'PATCH', `/api/fields/${titleFieldId}`, {
      data: { type: 'fields', id: titleFieldId, attributes: { collectionId: fixture.id } },
    });
    expect(same.status, JSON.stringify(same.body)).toBe(200);
  });

  test('several invalid fields give several errors', async ({ request }) => {
    const result = await create(request, { count: 500 });
    expect(result.status, JSON.stringify(result.body)).toBe(400);
    expect(errorAt(result, 'title', 'nullable').detail).toBe('Field is required');
    expect(errorAt(result, 'count', 'maxValue').detail).toMatch(/^Value must be <= 100(\.0)?$/);
  });

  test('each error carries code, pointer and requestId', async ({ request }) => {
    const result = await create(request, { title: 'abc', count: -1 });
    expect(result.status).toBe(400);
    const errors = errorsOf(result);
    expect(errors.length).toBeGreaterThanOrEqual(2);
    for (const error of errors) {
      expect(error.status).toBe('400');
      expect(error.title).toBe('Validation Error');
      expect(error.code).toBeTruthy();
      expect(error.source?.pointer).toMatch(/^\/data\/attributes\/[A-Za-z_]+$/);
      expect(error.meta?.requestId).toBeTruthy();
    }
    expect(errorAt(result, 'title', 'pattern').detail).toBe('Value does not match required pattern');
    expect(errorAt(result, 'count', 'minValue').detail).toMatch(/^Value must be >= 0(\.0)?$/);
  });

  test('an enum value outside the list is refused', async ({ request }) => {
    const result = await create(request, { title: 'Abc', status: 'nope' });
    expect(result.status).toBe(400);
    expect(errorAt(result, 'status', 'enum').detail).toBe('Value must be one of: draft, done');
  });

  test('a too-long value is refused', async ({ request }) => {
    const result = await create(request, { title: 'Abcdefghijkl' });
    expect(result.status).toBe(400);
    expect(errorAt(result, 'title', 'maxLength').detail).toBe('Length must be <= 10');
  });

  test('wrong value types are refused per type', async ({ request }) => {
    const result = await create(request, { title: 'Abc', count: 'abc', ratio: 'x', flag: 'yes', day: 'not-a-date' });
    expect(result.status, JSON.stringify(result.body)).toBe(400);
    expect(errorAt(result, 'count', 'type').detail).toBe('Invalid type, expected INTEGER');
    expect(errorAt(result, 'ratio', 'type').detail).toBe('Invalid type, expected DOUBLE');
    expect(errorAt(result, 'flag', 'type').detail).toBe('Invalid type, expected BOOLEAN');
    expect(errorAt(result, 'day', 'type').detail).toBe('Invalid type, expected DATE');
  });

  test('numeric and boolean strings are coerced', async ({ request }) => {
    const result = await create(request, { title: 'Abc', count: '42', ratio: '1.5', flag: ' TRUE ' });
    expect(result.status, JSON.stringify(result.body)).toBe(201);
    const record = resourceOf(result);
    expect(record.attributes.count).toBe(42);
    expect(record.attributes.ratio).toBe(1.5);
    expect(record.attributes.flag).toBe(true);
  });

  test('defaults fill absent fields', async ({ request }) => {
    const result = await create(request, { title: 'Abc' });
    expect(result.status, JSON.stringify(result.body)).toBe(201);
    expect(resourceOf(result).attributes.status).toBe('draft');
  });

  test('a duplicate unique value is refused', async ({ request }) => {
    const first = await create(request, { title: 'Abc', code: 'U1' });
    expect(first.status, JSON.stringify(first.body)).toBe(201);
    const second = await create(request, { title: 'Abc', code: 'U1' });
    expect(second.status, JSON.stringify(second.body)).toBe(400);
    expect(errorAt(second, 'code', 'unique').detail).toBe('Value must be unique');
    const id = resourceOf(first).id;
    const own = await call(request, tenantA, 'PATCH', `/api/${name}/${id}`, {
      data: { type: name, id, attributes: { code: 'U1' } },
    });
    expect(own.status, JSON.stringify(own.body)).toBe(200);
  });

  test('an unresolved reference is refused with meta', async ({ request }) => {
    const result = await create(request, { title: 'Abc', parentId: RANDOM_ID });
    expect(result.status, JSON.stringify(result.body)).toBe(400);
    const error = errorAt(result, 'parentId', 'reference');
    expect(error.detail).toBe(`Referenced record '${RANDOM_ID}' does not exist in collection '${name}' (field parentId)`);
    expect(error.meta?.field).toBe('parentId');
    expect(error.meta?.value).toBe(RANDOM_ID);
    expect(error.meta?.targetCollection).toBe(name);
  });

  test('an unknown attribute is ignored', async ({ request }) => {
    const result = await create(request, { title: 'Abc', noSuchField: 1 });
    expect(result.status, JSON.stringify(result.body)).toBe(201);
    expect(Object.keys(resourceOf(result).attributes)).not.toContain('noSuchField');
  });

  test('the number alias is stored as DOUBLE', async ({ request }) => {
    const schema = await call(request, tenantA, 'GET', `/api/collections/${name}/schema`);
    expect(schema.status, JSON.stringify(schema.body)).toBe(200);
    const fields = (schema.body.fields ?? (schema.body.data as Record<string, unknown> | undefined)?.fields) as
      | Array<{ name: string; type: string }>
      | undefined;
    expect(Array.isArray(fields)).toBe(true);
    const types = new Map((fields ?? []).map((field) => [field.name, field.type]));
    expect(types.get('ratio')).toBe('DOUBLE');
    expect(types.get('count')).toBe('INTEGER');
    expect(types.get('title')).toBe('STRING');
    expect(types.get('flag')).toBe('BOOLEAN');
    expect(types.get('parentId')).toBe('LOOKUP');
  });

  test('a field-level immutable field accepts its stored value', async ({ request }) => {
    test.skip(!RUN_KN_ONLY, 'new-stack only (spec C8)');
    const probe = process.env.FIELD_IMMUTABLE_PROBE;
    test.skip(probe === undefined || probe === '', 'needs FIELD_IMMUTABLE_PROBE');
    const [collection, field, value] = (probe as string).split(':');
    const created = await postRecord(request, tenantA, collection, { [field]: value });
    expect(created.status, JSON.stringify(created.body)).toBe(201);
    const id = resourceOf(created).id;
    const same = await call(request, tenantA, 'PATCH', `/api/${collection}/${id}`, {
      data: { type: collection, id, attributes: { [field]: value } },
    });
    expect(same.status, JSON.stringify(same.body)).toBe(200);
    const changed = await call(request, tenantA, 'PATCH', `/api/${collection}/${id}`, {
      data: { type: collection, id, attributes: { [field]: `${value}-changed` } },
    });
    expect(changed.status).toBe(400);
    errorAt(changed, field, 'immutable');
    await call(request, tenantA, 'DELETE', `/api/${collection}/${id}`);
  });
});
