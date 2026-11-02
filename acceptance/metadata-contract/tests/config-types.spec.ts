// The config types a stack serves (kn-dev spec p2/08 → Terms, Config types in Phase 1, API,
// C12, Adding a config type). Kelta Next only.
import { expect, test } from '@playwright/test';
import { call, codePointCompare, isRecord, member, resourceOf, resourcesOf, show } from '../support/api';
import { builders } from '../support/builders';
import { checks, configTypes, expectValid } from '../support/config';
import { forSlice } from '../support/slices';

/** The Phase 1 floor (spec p2/08 → Config types in Phase 1). Later slices add types; none removes one. */
const PHASE_1_TYPES = [
  'collections',
  'field-types',
  'fields',
  'profile-system-permissions',
  'profiles',
  'setting-values',
  'ui-routes',
  'ui-setup-categories',
];

test.describe('config types', forSlice('p2/08'), () => {
  test('the types list has its shape and is sorted by name', async ({ request }) => {
    const result = await call(request, 'GET', '/api/admin/config/types');
    expect(result.status, show(result)).toBe(200);
    const resources = resourcesOf(result);
    expect(resources.length).toBeGreaterThan(0);
    for (const r of resources) {
      expect(r.type).toBe('config-types');
      expect(r.id).toBe(r.attributes.name);
      expectValid(checks.configTypeAttributes, r.attributes, `config type ${r.id}`);
    }
    const names = resources.map((r) => r.id);
    expect(names).toEqual([...names].sort(codePointCompare));
  });

  test('the Phase 1 types are served', async ({ request }) => {
    const names = (await configTypes(request)).map((t) => t.name);
    for (const name of PHASE_1_TYPES) expect(names, name).toContain(name);
    expect(names).not.toContain('tenants');
    expect(names).not.toContain('users');
  });

  test('the collection schema endpoint reports kind and tenancy', async ({ request }) => {
    for (const name of ['collections', 'users']) {
      const result = await call(request, 'GET', `/api/collection-definitions/${name}`);
      expect(result.status, show(result)).toBe(200);
      expect(['config', 'data', 'log']).toContain(resourceOf(result).attributes.kind);
      expect(['tenant', 'self']).toContain(resourceOf(result).attributes.tenancy);
    }
    const users = await call(request, 'GET', '/api/collection-definitions/users');
    expect(resourceOf(users).attributes.kind).toBe('data');
  });

  test('the types are the config-kind tenant system collections', async ({ request }) => {
    const types = new Set((await configTypes(request)).map((t) => t.name));
    const list = await call(request, 'GET', '/api/collections?filter[systemCollection][eq]=true&page[size]=200');
    expect(list.status, show(list)).toBe(200);
    const system = resourcesOf(list).map((r) => String(r.attributes.name));
    expect(system.length).toBeGreaterThan(0);
    const expected = new Set<string>();
    for (const name of system) {
      const schema = await call(request, 'GET', `/api/collection-definitions/${name}`);
      expect(schema.status, show(schema)).toBe(200);
      const { kind, tenancy } = resourceOf(schema).attributes;
      if (kind === 'config' && tenancy === 'tenant') expected.add(name);
    }
    expect([...types].sort(codePointCompare)).toEqual([...expected].sort(codePointCompare));
  });

  test('every writable config type has a builder', async ({ request }) => {
    const writable = (await configTypes(request)).filter((t) => !t.readOnly).map((t) => t.name);
    expect(writable.length).toBeGreaterThan(0);
    const missing = writable.filter((name) => builders[name] === undefined);
    expect(missing, 'add a builder to support/builders.ts (spec p2/08 → Adding a config type)').toEqual([]);
  });

  test('every type names its package and a natural key of its own properties', async ({ request }) => {
    for (const t of await configTypes(request)) {
      expect(t.package, t.name).toMatch(/^(core|module:[a-z][a-z0-9-]*)$/);
      expect(t.naturalKey.length, t.name).toBeGreaterThan(0);
      expect(t.naturalKeySeparator.length, t.name).toBeGreaterThan(0);
    }
  });

  test('the config read API needs VIEW_SETUP', async ({ request }) => {
    test.skip(member === null, 'needs MEMBER_TOKEN (a Standard User, without VIEW_SETUP)');
    const types = await call(request, 'GET', '/api/admin/config/types', undefined, member ?? undefined);
    expect(types.status, show(types)).toBe(403);
    for (const path of [
      '/api/admin/config/types/collections',
      '/api/admin/config/types/collections/items',
      '/api/admin/config/graph',
      '/api/admin/config/types/collections/items/collections/dependants',
      '/api/admin/config/types/collections/items/collections/dependencies',
    ]) {
      const result = await call(request, 'GET', path, undefined, member ?? undefined);
      expect(result.status, `${path}: ${show(result)}`).toBe(403);
      const errors = Array.isArray(result.body.errors) ? result.body.errors : [];
      expect(errors.some((e) => isRecord(e) && e.code === 'FORBIDDEN'), show(result)).toBe(true);
    }
  });
});
