// Draft: spec p8/01 R1-R6, R8-R11, R39. Not run (README.md).
import { expect, test } from '@playwright/test';
import { check, createTenant, database, env, send, verdict, waitForTenant } from './support';

test.describe('Creation', () => {
  test('no database member is today\'s creation', async ({ request }) => {
    const r = await createTenant(request, 'plain-tenant');
    expect(r.status()).toBe(201);
    expect((await r.json()).data.attributes.status).toBe('ACTIVE');
  });

  test('a database member provisions, then activates', async ({ request }) => {
    const r = await createTenant(request, 'external-tenant', database());
    expect(r.status()).toBe(201);
    const { id, attributes } = (await r.json()).data;
    expect(attributes.status).toBe('PROVISIONING');
    await waitForTenant(request, id, 'ACTIVE');
  });

  test('a failed check creates no tenant', async ({ request }) => {
    const r = await createTenant(request, 'failed-tenant', database({ host: 'closed-port.tenant.test' }));
    expect(r.status()).toBe(400);
    const list = await send(request, 'get', `/${env('PLATFORM_SLUG')}/api/admin/tenants`, env('PLATFORM_TOKEN'));
    expect(await list.text()).not.toContain('failed-tenant');
  });

  for (const [name, overrides, pointer] of [
    ['an IP literal', { host: '203.0.113.7' }, 'database/host'],
    ['a port outside the list', { port: 22 }, 'database/port'],
    ['a transaction pooler with no direct endpoint', { pooler: 'transaction' }, 'database/directHost'],
  ] as const) {
    test(`refuses ${name}`, async ({ request }) => {
      const r = await createTenant(request, 'refused-tenant', database(overrides));
      expect(r.status()).toBe(400);
      expect((await r.json()).errors[0].source.pointer).toBe(`/data/attributes/${pointer}`);
    });
  }

  test('only a platform admin checks a database', async ({ request }) => {
    expect((await check(request, {}, env('ADMIN_TOKEN'))).status()).toBe(403);
  });

  test('two tenants cannot share a database, and the answer names no tenant', async ({ request }) => {
    const r = await createTenant(request, 'second-on-same-db', database());
    expect(r.status()).toBe(409);
    expect(await r.text()).not.toContain('external-tenant');
  });

  test('a provisioning failure can be deleted, freeing the slug', async ({ request }) => {
    // `flaky-pg` passes the API's check, then the overlay stops it before `sync` runs.
    const r = await createTenant(request, 'retry-tenant', database({ host: 'flaky-pg.tenant.test' }));
    const { id } = (await r.json()).data;
    const del = await send(request, 'delete', `/${env('PLATFORM_SLUG')}/api/admin/tenants/${id}`, env('PLATFORM_TOKEN'));
    expect(del.status()).toBe(204);
    expect((await createTenant(request, 'retry-tenant')).status()).toBe(201);
  });

  test('an active tenant cannot be deleted that way', async ({ request }) => {
    const list = await send(request, 'get', `/${env('PLATFORM_SLUG')}/api/admin/tenants?filter[slug]=external-tenant`, env('PLATFORM_TOKEN'));
    const id = (await list.json()).data[0].id;
    const del = await send(request, 'delete', `/${env('PLATFORM_SLUG')}/api/admin/tenants/${id}`, env('PLATFORM_TOKEN'));
    expect(del.status()).toBe(409);
  });

  test('the password is never served', async ({ request }) => {
    const bodies = [
      await (await send(request, 'get', '/api/tenant-databases', env('ADMIN_TOKEN'))).text(),
      await (await send(request, 'get', '/api/credentials', env('ADMIN_TOKEN'))).text(),
      await (await check(request)).text(),
    ];
    for (const body of bodies) expect(body).not.toContain(env('CREDENTIAL_PASSWORD'));
  });
});

test.describe('Checks', () => {
  for (const [name, overrides, code] of [
    ['a non-empty database', { database: 'kelta_not_empty' }, 'NOT_EMPTY'],
    ['a database with the wrong collation', { database: 'kelta_en_us' }, 'COLLATION'],
    ['a superuser login', { credential: { username: 'postgres', password: 'test-only' } }, 'ROLE_CONTRACT'],
    ['a wrong password', { credential: { username: 'kelta_app', password: 'wrong' } }, 'AUTH_REJECTED'],
    ['PostgreSQL 14', { host: 'tenant-pg-old.test' }, 'VERSION_TOO_OLD'],
    ['a database attached elsewhere', { database: 'kelta_attached_elsewhere' }, 'ALREADY_ATTACHED'],
  ] as const) {
    test(`${name} answers ${code}`, async ({ request }) => {
      expect(await verdict(await check(request, overrides))).toBe(code);
    });
  }
});

test.describe('Fixed for life', () => {
  const path = '/api/tenant-databases';

  for (const method of ['post', 'patch', 'delete'] as const) {
    test(`${method} on the collection answers 405, for any caller`, async ({ request }) => {
      for (const token of [env('ADMIN_TOKEN'), env('PLATFORM_TOKEN')]) {
        const r = await send(request, method, path, token, 'tenant-databases', { host: 'other.tenant.test' });
        expect(r.status()).toBe(405);
      }
    });
  }

  test('an existing tenant cannot gain a database', async ({ request }) => {
    const list = await send(request, 'get', `/${env('PLATFORM_SLUG')}/api/admin/tenants?filter[slug]=plain-tenant`, env('PLATFORM_TOKEN'));
    const id = (await list.json()).data[0].id;
    const r = await send(request, 'patch', `/${env('PLATFORM_SLUG')}/api/admin/tenants/${id}`, env('PLATFORM_TOKEN'),
      'tenants', { database: database() }, id);
    expect(r.status()).toBe(400);
  });

  test('a tenant with no database shows none', async ({ request }) => {
    const r = await send(request, 'get', path, env('SECOND_TENANT_ADMIN_TOKEN'));
    expect((await r.json()).data).toEqual([]);
  });
});
