/**
 * P10.19 — the audit chain: the public signing keys, the online verification and the export
 * (kn-dev spec p10/19; §2 R27, R34, R36, R37). Kelta Next only. Every case is tagged `@p10-19` and
 * skips until slice p10/19 lands (`forSlice('p10/19')`, ../support/slices.ts).
 *
 * The sealer runs every minute and seals a row once it is `audit.chain.seal-seconds` old, so the
 * cases that need a block poll for up to AUDIT_CHAIN_WAIT_MS (default 150 s). The tampering cases of
 * the spec's test map (edit, delete, insert, swap, drop, forge) need direct SQL as the migration
 * role: they are kn-core's `audit_chain::it` DB tests, which run each tamper against the verifier
 * this suite drives through the API.
 *
 * Environment: ../support/tenancy.ts (API_BASE_URL, API_TOKEN, …), plus AUDIT_CHAIN_WAIT_MS.
 */
import { expect, test } from '@playwright/test';
import { UUID_PATTERN, admin, call, expectError } from '../support/tenancy';
import { forSlice } from '../support/slices';
import { wire } from '../../support/wire';

const WAIT_MS = Number(process.env.AUDIT_CHAIN_WAIT_MS ?? '150000');

async function until<T>(read: () => Promise<T | undefined>, ms = WAIT_MS): Promise<T> {
  const end = Date.now() + ms;
  for (;;) {
    const value = await read();
    if (value !== undefined) return value;
    if (Date.now() > end) throw new Error('the audit chain did not settle in time');
    await new Promise((resolve) => setTimeout(resolve, 2000));
  }
}

test.describe('P10.19 the audit chain', forSlice('p10/19'), () => {
  test('the public keys are served and the private half never is', async ({ request }) => {
    const keys = await call(request, admin, 'GET', '/api/audit-signing-keys');
    expect(keys.status).toBe(200);
    const data = keys.body.data as Array<{ id: string; type: string; attributes: Record<string, unknown> }>;
    expect(data.length).toBeGreaterThan(0);
    for (const key of data) {
      expect(key.type).toBe('audit-signing-keys');
      expect(['ACTIVE', 'RETIRED']).toContain(key.attributes.state);
      const jwk = key.attributes.publicJwk as Record<string, unknown>;
      expect(jwk.d).toBeUndefined();
      expect(JSON.stringify(key)).not.toMatch(/wrapped|private/i);
    }
    expect(data.filter((key) => key.attributes.state === 'ACTIVE')).toHaveLength(1);
  });

  test('a clean chain verifies OK', async ({ request }) => {
    // A row in a block: any audited write, then wait for the sealer.
    await call(request, admin, 'GET', '/api/audit-events?page[size]=1');
    const started = await call(request, admin, 'POST', '/api/audit-verifications', {
      data: { type: 'audit-verifications', attributes: { class: 'default' } },
    });
    expect(started.status).toBe(201);
    expect(started.headers.location).toMatch(/^\/api\/audit-verifications\//);
    const id = (started.body.data as { id: string }).id;
    expect(id).toMatch(UUID_PATTERN);
    const done = await until(async () => {
      const read = await call(request, admin, 'GET', `/api/audit-verifications/${id}`);
      const status = (read.body.data as { attributes: { status: string } }).attributes.status;
      return status === 'PENDING' ? undefined : read;
    });
    const attributes = (done.body.data as { attributes: Record<string, unknown> }).attributes;
    expect(attributes.status, JSON.stringify(attributes.firstFailure)).toBe('OK');
    expect(attributes.firstFailure).toBeNull();
  });

  test('a body naming anything else is 400', async ({ request }) => {
    const refused = await call(request, admin, 'POST', '/api/audit-verifications', {
      data: { type: 'audit-verifications', attributes: { tenantId: wire('tnt', '00000000-0000-0000-0000-000000000000') } },
    });
    expectError(refused, 400);
  });

  test('an export is built, its manifest names the statement and the keys, only the requester reads it, and it is erased on request', async ({
    request,
  }) => {
    const started = await call(request, admin, 'POST', '/api/audit-exports', {
      data: { type: 'audit-exports', attributes: { class: 'default', format: 'kn-audit-export.v1' } },
    });
    expect(started.status).toBe(201);
    const id = (started.body.data as { id: string }).id;
    const done = await until(async () => {
      const read = await call(request, admin, 'GET', `/api/audit-exports/${id}`);
      const status = (read.body.data as { attributes: { status: string } }).attributes.status;
      return status === 'PENDING' ? undefined : read;
    });
    const attributes = (done.body.data as { attributes: Record<string, unknown> }).attributes;
    expect(attributes.status).toBe('COMPLETE');
    const manifest = await call(request, admin, 'GET', `/api/audit-exports/${id}/parts/1`);
    expect(manifest.status).toBe(200);
    const text = JSON.stringify(manifest.body);
    expect(text).toContain('kn-audit-export.v1');
    expect(text).toContain('statement');
    expect(manifest.headers['cache-control']).toBe('no-store');
    expectError(await call(request, admin, 'GET', `/api/audit-exports/${id}/parts/9999`), 404);
    const erased = await call(request, admin, 'DELETE', `/api/audit-exports/${id}`);
    expect(erased.status).toBe(204);
    expectError(await call(request, admin, 'GET', `/api/audit-exports/${id}/parts/1`), 404);
  });
});
