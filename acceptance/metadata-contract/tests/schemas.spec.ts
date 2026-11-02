// Each config type's JSON Schema (kn-dev spec p2/08 → Schema generation, The x-kn- vocabulary,
// Publishing and versioning, Canonical serialization). Kelta Next only.
import { expect, test } from '@playwright/test';
import { call, isRecord, show } from '../support/api';
import {
  checks,
  compactOf,
  configTypes,
  expectValid,
  newAjv,
  prettyOf,
  sha256Hex,
  typeSchema,
  type JsonObject,
} from '../support/config';
import { forSlice } from '../support/slices';

const AUDIT = ['createdAt', 'createdBy', 'updatedAt', 'updatedBy'];

test.describe('config type schemas', forSlice('p2/08'), () => {
  test('each schema is served as application/schema+json in canonical pretty form', async ({ request }) => {
    for (const t of await configTypes(request)) {
      const { result } = await typeSchema(request, t.name);
      expect(result.headers['content-type'] ?? '', t.name).toMatch(/^application\/schema\+json/);
      const compact = compactOf(result.text);
      expect(prettyOf(compact), `${t.name}: keys in code-point order, two-space layout, final newline`).toBe(result.text);
      expect(sha256Hex(compact), `${t.name}: schemaHash`).toBe(t.schemaHash);
    }
  });

  test('each schema is valid against the meta-schema and compiles alone', async ({ request }) => {
    for (const t of await configTypes(request)) {
      const { schema } = await typeSchema(request, t.name);
      expectValid(checks.configTypeSchema, schema, `${t.name} against config-type-schema.v1`);
      expect(() => newAjv().compile(schema), `${t.name} compiles (self-contained)`).not.toThrow();
    }
  });

  test('root annotations agree with the types list', async ({ request }) => {
    for (const t of await configTypes(request)) {
      const { schema } = await typeSchema(request, t.name);
      expect(schema.$id, t.name).toBe(t.schemaId);
      expect(schema.$id, t.name).toMatch(new RegExp(`/${t.name}\\.v[1-9][0-9]*\\.schema\\.json$`));
      expect(schema['x-kn-type']).toBe(t.name);
      expect(schema['x-kn-package']).toBe(t.package);
      expect(schema['x-kn-natural-key']).toEqual(t.naturalKey);
      expect(schema['x-kn-natural-key-separator']).toBe(t.naturalKeySeparator);
      expect(schema['x-kn-display-field'] ?? null).toBe(t.displayField);
      expect(schema['x-kn-personal'] ?? null).toBe(t.personalField);
      expect(schema.readOnly === true, t.name).toBe(t.readOnly);
      expect(schema.title).toBe(t.displayName);
    }
  });

  test('properties follow the generation rules', async ({ request }) => {
    for (const t of await configTypes(request)) {
      const { schema } = await typeSchema(request, t.name);
      const props = schema.properties as JsonObject;
      const names = Object.keys(props);
      for (const audit of AUDIT) expect(names, `${t.name} has no audit property`).not.toContain(audit);
      expect(names).not.toContain('id');
      expect(names).not.toContain('tenantId');
      for (const part of t.naturalKey) expect(names, `${t.name} natural key part ${part}`).toContain(part);
      const orders = names.map((n) => (props[n] as JsonObject)['x-kn-order'] as number).sort((a, b) => a - b);
      expect(new Set(orders).size, `${t.name}: x-kn-order unique`).toBe(orders.length);
      const required = Array.isArray(schema.required) ? (schema.required as string[]) : [];
      for (const name of required) {
        const p = props[name] as JsonObject;
        expect(p, `${t.name}.${name} is a property`).toBeDefined();
        expect(p.default, `${t.name}.${name}: required has no default`).toBeUndefined();
        expect(p.readOnly, `${t.name}.${name}: required is not read-only`).toBeUndefined();
        expect(p['x-kn-derived'], `${t.name}.${name}: required is not derived`).toBeUndefined();
      }
      for (const [name, raw] of Object.entries(props)) {
        const p = raw as JsonObject;
        const ref = p['x-kn-ref'];
        if (isRecord(ref) && ref.scope === 'tenant') {
          const target = await call(request, 'GET', `/api/admin/config/types/${String(ref.type)}/schema`);
          expect(target.status, `${t.name}.${name} references config type ${String(ref.type)}: ${show(target)}`).toBe(200);
        }
      }
    }
  });

  test('an unknown type is 404', async ({ request }) => {
    const result = await call(request, 'GET', '/api/admin/config/types/no-such-type/schema');
    expect(result.status, show(result)).toBe(404);
    const errors = Array.isArray(result.body.errors) ? result.body.errors : [];
    expect(errors.some((e) => isRecord(e) && e.code === 'NOT_FOUND'), show(result)).toBe(true);
  });
});
