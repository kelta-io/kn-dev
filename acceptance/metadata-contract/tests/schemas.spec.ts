// Each config type's JSON Schema (kn-dev spec p2/08 → Schema generation, The x-kn- vocabulary,
// Publishing and versioning, Canonical serialization). The schema is the `config-types` resource's
// attribute `schema` (spec p2/40 S4: no `/schema` route). Kelta Next only.
import { expect, test } from '@playwright/test';
import { call, isRecord, show } from '../support/api';
import {
  canonicalCompact,
  checks,
  configTypes,
  expectValid,
  compileSchema,
  prettyOf,
  sha256Hex,
  typeSchema,
  type JsonObject,
} from '../support/config';
import { forSlice } from '../support/slices';

const AUDIT = ['createdAt', 'createdBy', 'updatedAt', 'updatedBy'];

test.describe('config type schemas', forSlice('p2/08'), () => {
  test('each type is served with its schema, and schemaHash is the SHA-256 of its canonical compact form', async ({ request }) => {
    for (const t of await configTypes(request)) {
      const { schema, attributes, result } = await typeSchema(request, t.name);
      const { schema: _schema, ...rest } = attributes;
      expect(rest, `${t.name}: the list's attributes`).toEqual(t as unknown as JsonObject);
      expectValid(checks.configTypeAttributes, attributes, `${t.name} attributes`);
      expect(isRecord(result.body.data) && isRecord(result.body.data.links) ? result.body.data.links.self : null).toMatch(
        new RegExp(`/api/admin/config/types/${t.name}$`),
      );
      const compact = canonicalCompact(schema);
      expect(prettyOf(compact), `${t.name}: keys sort by code point`).not.toBeNull();
      expect(sha256Hex(compact), `${t.name}: schemaHash`).toBe(t.schemaHash);
    }
  });

  test('the types list leaves the schema out', async ({ request }) => {
    const result = await call(request, 'GET', '/api/admin/config/types');
    expect(result.status, show(result)).toBe(200);
    const data = Array.isArray(result.body.data) ? result.body.data : [];
    for (const r of data) expect(isRecord(r) && isRecord(r.attributes) && 'schema' in r.attributes, show(result)).toBe(false);
  });

  test('each schema is valid against the meta-schema and compiles alone', async ({ request }) => {
    for (const t of await configTypes(request)) {
      const { schema } = await typeSchema(request, t.name);
      expectValid(checks.configTypeSchema, schema, `${t.name} against config-type-schema.v1`);
      expect(() => compileSchema(schema), `${t.name} compiles (self-contained)`).not.toThrow();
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
        // A personal field is a LOOKUP to `users`, a record collection (spec p2/22 → Personal rows).
        if (name === schema['x-kn-personal']) {
          expect(ref, `${t.name}.${name}: the personal field references users`).toMatchObject({ type: 'users', by: 'id', scope: 'tenant' });
          continue;
        }
        // A node field is a LOOKUP to `org-nodes`, a record collection (kn-dev spec p9/08 C14).
        if (name === schema['x-kn-node']) {
          expect(ref, `${t.name}.${name}: the node field references org-nodes`).toMatchObject({ type: 'org-nodes', by: 'id', scope: 'tenant' });
          continue;
        }
        if (isRecord(ref) && ref.scope === 'tenant') {
          const target = await call(request, 'GET', `/api/admin/config/types/${String(ref.type)}`);
          expect(target.status, `${t.name}.${name} references config type ${String(ref.type)}: ${show(target)}`).toBe(200);
        }
      }
    }
  });

  test('an unknown type is 404', async ({ request }) => {
    for (const path of ['/api/admin/config/types/no-such-type', '/api/admin/config/types/no-such-type/items']) {
      const result = await call(request, 'GET', path);
      expect(result.status, show(result)).toBe(404);
      const errors = Array.isArray(result.body.errors) ? result.body.errors : [];
      expect(
        errors.some((e) => isRecord(e) && e.code === 'NOT_FOUND' && e.detail === "Config type 'no-such-type' not found"),
        show(result),
      ).toBe(true);
    }
  });
});
