/**
 * P10.19 — the platform audit chain (kn-dev spec p10/19 R40): the same verification, export and
 * signing-key resources under `/api/admin/audit-*`, for a platform admin only. Kelta Next only. Every
 * case is tagged `@p10-19` and skips until slice p10/19 lands (`forSlice('p10/19')`).
 *
 * Environment: ../support/tenancy.ts (`PLATFORM_TOKEN` for the platform admin), plus
 * AUDIT_CHAIN_WAIT_MS.
 */
import { expect, test } from '@playwright/test';
import { admin, call, expectError, need, platform } from '../support/tenancy';
import { forSlice } from '../support/slices';

const WAIT_MS = Number(process.env.AUDIT_CHAIN_WAIT_MS ?? '150000');

async function until<T>(read: () => Promise<T | undefined>, ms = WAIT_MS): Promise<T> {
  const end = Date.now() + ms;
  for (;;) {
    const value = await read();
    if (value !== undefined) return value;
    if (Date.now() > end) throw new Error('the platform audit chain did not settle in time');
    await new Promise((resolve) => setTimeout(resolve, 2000));
  }
}

test.describe('P10.19 the platform audit chain', forSlice('p10/19'), () => {
  test('a tenant admin is refused the platform routes', async ({ request }) => {
    for (const path of ['/api/admin/audit-verifications', '/api/admin/audit-exports', '/api/admin/audit-signing-keys']) {
      expectError(await call(request, admin, 'GET', path), 403);
    }
  });

  test('the platform chain seals, verifies and exports', async ({ request }) => {
    const operator = need(platform, 'a platform admin token');
    const keys = await call(request, operator, 'GET', '/api/admin/audit-signing-keys');
    expect(keys.status).toBe(200);
    expect((keys.body.data as unknown[]).length).toBeGreaterThan(0);

    const started = await call(request, operator, 'POST', '/api/admin/audit-verifications', {
      data: { type: 'audit-verifications', attributes: {} },
    });
    expect(started.status).toBe(201);
    const id = (started.body.data as { id: string }).id;
    const verdict = await until(async () => {
      const read = await call(request, operator, 'GET', `/api/admin/audit-verifications/${id}`);
      const status = (read.body.data as { attributes: { status: string } }).attributes.status;
      return status === 'PENDING' ? undefined : status;
    });
    expect(verdict).toBe('OK');
    // A tenant admin never reads the platform's rows.
    expectError(await call(request, admin, 'GET', `/api/admin/audit-verifications/${id}`), 403);

    const exported = await call(request, operator, 'POST', '/api/admin/audit-exports', {
      data: { type: 'audit-exports', attributes: { class: 'default' } },
    });
    expect(exported.status).toBe(201);
    const exportId = (exported.body.data as { id: string }).id;
    const done = await until(async () => {
      const read = await call(request, operator, 'GET', `/api/admin/audit-exports/${exportId}`);
      const status = (read.body.data as { attributes: { status: string } }).attributes.status;
      return status === 'PENDING' ? undefined : status;
    });
    expect(done).toBe('COMPLETE');
  });
});
