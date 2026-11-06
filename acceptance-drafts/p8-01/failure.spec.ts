// Draft: spec p8/01 R15, R27-R29, R31, R45. Not run (README.md).
import { expect, test } from '@playwright/test';
import { compose, env, errorCode, send } from './support';

const records = '/api/widgets';

test.describe('Down', () => {
  // The stack's first tenant was created with `tenant-pg` as its database (ADMIN_TOKEN).
  test.beforeAll(() => {
    compose('stop', 'tenant-pg');
  });
  test.afterAll(() => {
    compose('start', 'tenant-pg');
  });

  test('record routes answer 503 with Retry-After', async ({ request }) => {
    const r = await send(request, 'get', records, env('ADMIN_TOKEN'));
    expect(r.status()).toBe(503);
    expect(await errorCode(r)).toBe('TENANT_DATABASE_UNAVAILABLE');
    expect(r.headers()['retry-after']).toBeTruthy();
  });

  test('sign-in, /api/me and setup still work', async ({ request }) => {
    expect((await send(request, 'get', '/api/me', env('ADMIN_TOKEN'))).status()).toBe(200);
    expect((await send(request, 'get', '/api/collections', env('ADMIN_TOKEN'))).status()).toBe(200);
    expect((await send(request, 'get', '/api/tenant-databases', env('ADMIN_TOKEN'))).status()).toBe(200);
  });

  test('a new field is refused; a display name is not', async ({ request }) => {
    const field = await send(request, 'post', '/api/fields', env('ADMIN_TOKEN'), 'fields',
      { collection: 'widgets', name: 'added', type: 'STRING' });
    expect(field.status()).toBe(503);
    const rename = await send(request, 'patch', '/api/collections/widgets', env('ADMIN_TOKEN'),
      'collections', { displayName: 'Widgets!' }, 'widgets');
    expect(rename.status()).toBe(200);
  });

  test('pod stays ready', async ({ request }) => {
    const r = await request.get(`${env('API_BASE')}/actuator/health/readiness`);
    expect(r.status()).toBe(200);
  });

  test('a forbidden caller gets 403 with the database down', async ({ request }) => {
    const r = await send(request, 'get', records, env('NO_GRANT_TOKEN'));
    expect(r.status()).toBe(403);
  });

  test('another tenant is untouched', async ({ request }) => {
    const r = await send(request, 'get', records, env('SECOND_TENANT_ADMIN_TOKEN'));
    expect(r.status()).toBe(200);
  });
});

test('a hung database leaves other tenants alone', async ({ request }) => {
  compose('pause', 'tenant-pg');
  try {
    const hung = Array.from({ length: 200 }, () =>
      send(request, 'get', records, env('ADMIN_TOKEN')).then((r) => r.status()));
    const started = Date.now();
    // One tenant on the platform schema, one on its own healthy external database.
    for (const token of [env('SECOND_TENANT_ADMIN_TOKEN'), env('THIRD_TENANT_ADMIN_TOKEN')]) {
      const other = await send(request, 'get', records, token);
      expect(other.status()).toBe(200);
    }
    expect(Date.now() - started).toBeLessThan(2_000);
    for (const status of await Promise.all(hung)) expect(status).toBe(503);
  } finally {
    compose('unpause', 'tenant-pg');
  }
});

test('old server version', async ({ request }) => {
  // The overlay restores tenant-pg's data on a 14 server behind the same name.
  compose('run', '--rm', 'swap-tenant-pg-to-14');
  const r = await send(request, 'get', records, env('ADMIN_TOKEN'));
  expect(r.status()).toBe(503);
  expect(await errorCode(r)).toBe('TENANT_DATABASE_UNAVAILABLE');
});
