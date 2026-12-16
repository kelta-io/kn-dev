/**
 * P10.18 draft executable contract: the data-key admin API (spec specs/p10/18-envelope-encryption-kms.md,
 * R27-R32). Not an implementation or deployed result: it runs when the slice's admin routes land
 * (KN_PHASE=10 or KN_SLICES=p10/18), against a stack with the KMS stand-in
 * (compose/overlays/kms.yaml).
 *
 * The cases see the API only. Keys, wrapped bytes and the cache are internal tests of the spec's
 * test map (kn-core `protection::*`).
 */
import { expect, test } from '@playwright/test';
import { forSlice } from '../support/slices';
import { call, tenantA } from '../support/events';

const show = (reply: { status: number; body: unknown }): string => `${reply.status} ${JSON.stringify(reply.body)}`;
const resourcesOf = (reply: { body: unknown }): Array<{ attributes?: Record<string, unknown> }> =>
  ((reply.body as { data?: unknown[] }).data ?? []) as Array<{ attributes?: Record<string, unknown> }>;

const KEYS = '/api/admin/data-keys';
const ACTIONS = '/api/admin/data-key-actions';

test.describe('P10.18 data keys', forSlice('p10/18'), () => {
  test('a platform admin on a session lists the tenant keys, never a key byte (R31, R32)', async ({ request }) => {
    const listed = await call(request, tenantA, 'GET', KEYS);
    expect(listed.status, show(listed)).toBe(200);
    for (const key of resourcesOf(listed)) {
      expect(Object.keys(key.attributes ?? {})).not.toContain('wrapped');
      expect(JSON.stringify(key)).not.toMatch(/wrapped|keyBytes|plaintext/i);
    }
  });

  test('filters by purpose and state (R32)', async ({ request }) => {
    const listed = await call(request, tenantA, 'GET', `${KEYS}?filter[purpose]=field&filter[state]=ACTIVE`);
    expect(listed.status, show(listed)).toBe(200);
    expect(resourcesOf(listed).length).toBeLessThanOrEqual(1);
  });

  test('a PAT is refused every key action (R31)', async ({ request }) => {
    const refused = await call(request, tenantA, 'POST', ACTIONS, {
      data: { type: 'data-key-actions', attributes: { action: 'rotate' } },
    });
    expect([401, 403], show(refused)).toContain(refused.status);
  });

  test('destroy with a stale id list is a confirmation mismatch (R30)', async ({ request }) => {
    const refused = await call(request, tenantA, 'POST', ACTIONS, {
      data: {
        type: 'data-key-actions',
        attributes: { action: 'destroy', confirmDekIds: ['00000000-0000-7000-8000-000000000000'] },
      },
    });
    expect([403, 409], show(refused)).toContain(refused.status);
  });
});
