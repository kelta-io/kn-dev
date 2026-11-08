/**
 * P3.05 — the credentials vault: `credential-types`, `credentials`, `credential-tests` and platform
 * credentials (spec: kn-dev/specs/p3/05-credentials-vault.md, §6).
 *
 * Kelta Next only. Black-box through the generic config routes and the platform-admin routes.
 * Status (2026-11-08): written with the spec, not yet run; every case skips until slice p3/05 is
 * built. Environment: support/api.ts (PLATFORM_BASE_URL and PLATFORM_TOKEN for the platform cases).
 *
 * Every case that writes a secret uses a fresh canary value and greps whole answers for it. No case
 * reaches GitHub or an SMTP server: a passing GitHub test needs slice p3/15's stand-in, and SMTP
 * authentication is a kn-notify integration test. Each case deletes what it created.
 */
import { expect, test } from '@playwright/test';

import {
  admin,
  call,
  expectError,
  member,
  need,
  platformAdmin,
  resourceOf,
  resourcesOf,
  show,
  tenantB,
  uniqueName,
  update,
} from '../support/api';
import { forSlice } from '../support/slices';
import {
  GITHUB_TOKEN,
  SMTP_LOGIN,
  canary,
  createCredential,
  deleteCredential,
  deletePlatformCredential,
  expectNoLeak,
  postCredential,
  postPlatformCredential,
  rawOf,
  testCredential,
} from '../support/vault';

test.describe('P3.05 credentials vault', forSlice('p3/05'), () => {
  const created: string[] = [];
  test.afterEach(async ({ request }) => {
    for (const id of created.splice(0)) await deleteCredential(request, admin, id);
  });

  test('the credential-types catalog lists github-token and smtp-login with their schemas', async ({ request }) => {
    const result = await call(request, admin, 'GET', '/api/credential-types');
    expect(result.status, show(result)).toBe(200);
    const byKey = new Map(resourcesOf(result).map((entry) => [entry.attributes.key, entry.attributes]));
    expect(byKey.get(GITHUB_TOKEN), show(result)).toMatchObject({ scopes: ['tenant'], testable: true });
    expect(byKey.get(SMTP_LOGIN), show(result)).toMatchObject({ scopes: ['platform'], testable: true });
    for (const key of [GITHUB_TOKEN, SMTP_LOGIN]) {
      expect(typeof byKey.get(key)?.propertiesSchema).toBe('object');
      expect(typeof byKey.get(key)?.secretSchema).toBe('object');
    }
    const write = await call(request, admin, 'POST', '/api/credential-types', {
      data: { type: 'credential-types', attributes: { key: 'tenant-made' } },
    });
    expect([403, 405], show(write)).toContain(write.status);
  });

  test('a saved secret is never served on any read path', async ({ request }) => {
    const token = canary();
    const credential = await createCredential(request, admin, { secret: { token } });
    created.push(credential.id);
    expect(credential.attributes).toMatchObject({ credentialType: GITHUB_TOKEN, secretSet: true });
    expect('secret' in credential.attributes, 'no secret attribute in the answer').toBe(false);
    expect(typeof credential.attributes.secretUpdatedAt).toBe('string');
    const reads = [
      await call(request, admin, 'GET', `/api/credentials/${credential.id}`),
      await call(request, admin, 'GET', `/api/credentials?filter[name]=${credential.attributes.name}`),
      await call(request, admin, 'GET', `/api/credentials/${credential.id}?fields[credentials]=name,secret`),
    ];
    for (const read of reads) {
      expect(read.status, show(read)).toBe(200);
      expectNoLeak(read, token);
    }
    const sparse = resourceOf(reads[2]);
    expect('secret' in sparse.attributes).toBe(false);
  });

  test('the tree export holds the credential by name without its secret', async ({ request }) => {
    const token = canary();
    const credential = await createCredential(request, admin, { secret: { token } });
    created.push(credential.id);
    const name = String(credential.attributes.name);
    const exported = await call(request, admin, 'POST', '/api/admin/config/exports', {
      data: { type: 'config-exports', attributes: { roots: [{ type: 'credentials', key: name }] } },
    });
    expect([200, 201], show(exported)).toContain(exported.status);
    expect(rawOf(exported)).toContain(name);
    expectNoLeak(exported, token);
    expect(rawOf(exported)).not.toContain('secretSet');
  });

  test("a secret outside the type's secret schema is refused at its pointer", async ({ request }) => {
    const result = await postCredential(request, admin, { secret: { token: 12345 } });
    expect(result.status, show(result)).toBe(422);
    const pointers = (result.body.errors as { source?: { pointer?: string } }[] | undefined ?? []).map((e) => e.source?.pointer);
    expect(pointers, show(result)).toContain('/data/attributes/secret/token');
  });

  test("properties outside the type's schema are refused at their pointer", async ({ request }) => {
    for (const properties of [
      { apiBaseUrl: 'https://api.github.com', repository: 'not a repository' },
      { apiBaseUrl: 'http://api.github.com', repository: 'example/config' },
    ]) {
      const result = await postCredential(request, admin, { properties });
      expect(result.status, show(result)).toBe(422);
      const pointers = (result.body.errors as { source?: { pointer?: string } }[] | undefined ?? []).map((e) => e.source?.pointer);
      expect(pointers.some((pointer) => pointer?.startsWith('/data/attributes/properties/')), show(result)).toBe(true);
    }
  });

  test('a platform-only type is refused in a tenant', async ({ request }) => {
    const result = await postCredential(request, admin, {
      credentialType: SMTP_LOGIN,
      properties: { host: 'smtp.example.com', username: 'x' },
    });
    expectError(result, 422, 'CREDENTIAL_TYPE_NOT_ALLOWED', '/data/attributes/credentialType');
  });

  test('the credential type cannot change after create', async ({ request }) => {
    const credential = await createCredential(request, admin);
    created.push(credential.id);
    const result = await update(request, admin, `/api/credentials/${credential.id}`, 'credentials', credential.id, {
      credentialType: SMTP_LOGIN,
    });
    expectError(result, 422, 'CREDENTIAL_TYPE_IMMUTABLE', '/data/attributes/credentialType');
  });

  test('an update without a secret keeps it', async ({ request }) => {
    const credential = await createCredential(request, admin, { secret: { token: canary() } });
    created.push(credential.id);
    const saved = await update(request, admin, `/api/credentials/${credential.id}`, 'credentials', credential.id, {
      description: 'changed',
    });
    expect(saved.status, show(saved)).toBe(200);
    expect(resourceOf(saved).attributes).toMatchObject({
      secretSet: true,
      secretUpdatedAt: credential.attributes.secretUpdatedAt,
    });
  });

  test('changing a binding property without a new secret clears the secret', async ({ request }) => {
    const credential = await createCredential(request, admin, { secret: { token: canary() } });
    created.push(credential.id);
    const moved = await update(request, admin, `/api/credentials/${credential.id}`, 'credentials', credential.id, {
      properties: { apiBaseUrl: 'https://api.github.com', repository: 'example/elsewhere' },
    });
    expect(moved.status, show(moved)).toBe(200);
    expect(resourceOf(moved).attributes.secretSet).toBe(false);
    expect(moved.body.meta, show(moved)).toMatchObject({ secretCleared: true });
    const token = canary();
    const both = await update(request, admin, `/api/credentials/${credential.id}`, 'credentials', credential.id, {
      properties: { apiBaseUrl: 'https://api.github.com', repository: 'example/config' },
      secret: { token },
    });
    expect(both.status, show(both)).toBe(200);
    expect(resourceOf(both).attributes.secretSet).toBe(true);
    expectNoLeak(both, token);
  });

  test('secret null clears the secret', async ({ request }) => {
    const credential = await createCredential(request, admin, { secret: { token: canary() } });
    created.push(credential.id);
    const cleared = await update(request, admin, `/api/credentials/${credential.id}`, 'credentials', credential.id, {
      secret: null,
    });
    expect(cleared.status, show(cleared)).toBe(200);
    expect(resourceOf(cleared).attributes).toMatchObject({ secretSet: false, secretUpdatedAt: null });
  });

  test('a test without a secret fails SECRET_MISSING and is recorded', async ({ request }) => {
    const credential = await createCredential(request, admin);
    created.push(credential.id);
    const tested = await testCredential(request, admin, credential.id);
    expect(tested.status, show(tested)).toBe(201);
    expect(resourceOf(tested).attributes).toMatchObject({ status: 'FAILED', code: 'SECRET_MISSING' });
    const read = await call(request, admin, 'GET', `/api/credentials/${credential.id}`);
    expect(resourceOf(read).attributes).toMatchObject({ lastTestStatus: 'FAILED', lastTestCode: 'SECRET_MISSING' });
    const listed = await call(request, admin, 'GET', `/api/credential-tests?filter[credential]=${credential.id}`);
    expect(resourcesOf(listed).map((row) => row.id)).toContain(resourceOf(tested).id);
  });

  test('a test whose destination is a private address fails DESTINATION_BLOCKED', async ({ request }) => {
    const token = canary();
    const credential = await createCredential(request, admin, {
      properties: { apiBaseUrl: 'https://127.0.0.1:9443', repository: 'example/config' },
      secret: { token },
    });
    created.push(credential.id);
    const tested = await testCredential(request, admin, credential.id);
    expect(tested.status, show(tested)).toBe(201);
    expect(resourceOf(tested).attributes).toMatchObject({ status: 'FAILED', code: 'DESTINATION_BLOCKED' });
    expectNoLeak(tested, token);
  });

  test('a second test inside the cooldown is 429 CREDENTIAL_TEST_TOO_SOON', async ({ request }) => {
    const credential = await createCredential(request, admin);
    created.push(credential.id);
    expect((await testCredential(request, admin, credential.id)).status).toBe(201);
    const again = await testCredential(request, admin, credential.id);
    expectError(again, 429, 'CREDENTIAL_TEST_TOO_SOON');
    expect(Number(again.headers['retry-after'])).toBeGreaterThan(0);
  });

  test('credential tests refuse edits and deletes', async ({ request }) => {
    const credential = await createCredential(request, admin);
    created.push(credential.id);
    const testId = resourceOf(await testCredential(request, admin, credential.id)).id;
    const edit = await update(request, admin, `/api/credential-tests/${testId}`, 'credential-tests', testId, { status: 'PASSED' });
    expect([403, 405], show(edit)).toContain(edit.status);
    const removed = await call(request, admin, 'DELETE', `/api/credential-tests/${testId}`);
    expect([403, 405], show(removed)).toContain(removed.status);
  });

  test('credential names are unique per tenant', async ({ request }) => {
    const name = uniqueName('acc-cred').replace(/_/g, '-');
    const first = await createCredential(request, admin, { name });
    created.push(first.id);
    const second = await postCredential(request, admin, { name });
    expect(second.status, show(second)).toBe(409);
  });

  test('a member can read credentials but not write or test them', async ({ request }) => {
    // Standard User holds VIEW_CREDENTIALS and not MANAGE_CREDENTIALS (spec p2/41's seed).
    const asMember = need(member, 'MEMBER_TOKEN is not set');
    const token = canary();
    const credential = await createCredential(request, admin, { secret: { token } });
    created.push(credential.id);
    const read = await call(request, asMember, 'GET', `/api/credentials/${credential.id}`);
    expect(read.status, show(read)).toBe(200);
    expectNoLeak(read, token);
    expect((await postCredential(request, asMember, {})).status).toBe(403);
    const edit = await update(request, asMember, `/api/credentials/${credential.id}`, 'credentials', credential.id, {
      description: 'member edit',
    });
    expect(edit.status, show(edit)).toBe(403);
    expect((await testCredential(request, asMember, credential.id)).status).toBe(403);
  });

  test("another tenant's credentials are invisible", async ({ request }) => {
    const other = need(tenantB, 'TENANT_B_BASE_URL and TENANT_B_TOKEN are not set');
    const credential = await createCredential(request, admin);
    created.push(credential.id);
    expect((await call(request, other, 'GET', `/api/credentials/${credential.id}`)).status).toBe(404);
    expect((await testCredential(request, other, credential.id)).status).toBeGreaterThanOrEqual(400);
  });
});

test.describe('P3.05 platform credentials', forSlice('p3/05'), () => {
  test('a platform admin keeps a write-only SMTP login', async ({ request }) => {
    const platform = need(platformAdmin, 'PLATFORM_BASE_URL and PLATFORM_TOKEN are not set');
    const password = canary();
    const created = await postPlatformCredential(request, platform, { secret: { password } });
    expect(created.status, show(created)).toBe(201);
    expectNoLeak(created, password);
    const id = resourceOf(created).id;
    try {
      expect(resourceOf(created).attributes).toMatchObject({ credentialType: SMTP_LOGIN, secretSet: true });
      const read = await call(request, platform, 'GET', `/api/admin/platform-credentials/${id}`);
      expect(read.status, show(read)).toBe(200);
      expectNoLeak(read, password);
      const list = await call(request, platform, 'GET', '/api/admin/platform-credentials');
      expectNoLeak(list, password);
    } finally {
      await deletePlatformCredential(request, platform, id);
    }
  });

  test('a tenant-only type is refused as a platform credential', async ({ request }) => {
    const platform = need(platformAdmin, 'PLATFORM_BASE_URL and PLATFORM_TOKEN are not set');
    const result = await postPlatformCredential(request, platform, {
      credentialType: GITHUB_TOKEN,
      properties: { apiBaseUrl: 'https://api.github.com', repository: 'example/config' },
    });
    expectError(result, 422, 'CREDENTIAL_TYPE_NOT_ALLOWED', '/data/attributes/credentialType');
  });

  test('a tenant admin cannot reach platform credentials', async ({ request }) => {
    const list = await call(request, admin, 'GET', '/api/admin/platform-credentials');
    expect(list.status, show(list)).toBe(403);
    const write = await postPlatformCredential(request, admin, { secret: { password: canary() } });
    expect(write.status, show(write)).toBe(403);
  });
});
