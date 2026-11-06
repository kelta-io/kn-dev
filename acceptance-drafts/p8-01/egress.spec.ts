// Draft: spec p8/01 R20-R22, R36. Not run (README.md).
import { expect, test } from '@playwright/test';
import { check, env, verdict } from './support';

test.describe('refused addresses', () => {
  // Each name resolves to the address in the overlay's DNS.
  for (const [name, host] of [
    ['loopback', 'loopback.tenant.test'],
    ['the metadata address', 'metadata.tenant.test'],
    ['an IPv4-mapped loopback', 'mapped-loopback.tenant.test'],
    ['a private range not in allowed-cidrs', 'private.tenant.test'],
    ['the platform database', 'platform-db.tenant.test'],
    ['NATS', 'nats.tenant.test'],
    ['one good and one bad answer', 'mixed.tenant.test'],
  ] as const) {
    test(`${name} answers UNREACHABLE`, async ({ request }) => {
      expect(await verdict(await check(request, { host }))).toBe('UNREACHABLE');
    });
  }
});

test.describe('closed codes', () => {
  test('a closed port and a non-Postgres port answer alike', async ({ request }) => {
    const closed = await check(request, { host: 'closed-port.tenant.test' });
    const http = await check(request, { host: 'http-server.tenant.test' });
    expect(await verdict(closed)).toBe('UNREACHABLE');
    expect(await verdict(http)).toBe('UNREACHABLE');
    expect(await closed.text()).not.toContain('HTTP');
    expect(await http.text()).not.toContain('HTTP');
  });
});

test('certificate name mismatch', async ({ request }) => {
  expect(await verdict(await check(request, { host: 'wrong-name.tenant.test' }))).toBe('TLS_REJECTED');
});

test('an untrusted root', async ({ request }) => {
  expect(await verdict(await check(request, { host: 'self-signed.tenant.test' }))).toBe('TLS_REJECTED');
});

test('a server that refuses TLS', async ({ request }) => {
  expect(await verdict(await check(request, { host: 'no-tls.tenant.test' }))).toBe('UNREACHABLE');
});

test('cleartext request never gets the password', async ({ request }) => {
  const r = await check(request, { host: env('HOSTILE_PG_HOST') });
  expect(await verdict(r)).toBe('AUTH_REJECTED');
  // The stub records every byte after its AuthenticationCleartextPassword message.
  const heard = await fetch(`${env('HOSTILE_PG_ADMIN')}/heard`).then((x) => x.text());
  expect(heard).not.toContain(env('CREDENTIAL_PASSWORD'));
});
