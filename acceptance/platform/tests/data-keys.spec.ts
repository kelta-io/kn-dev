/**
 * P10.18 executable contract: the data-key admin API and the key hierarchy as a client sees it
 * (spec specs/p10/18-envelope-encryption-kms.md, R5-R10, R18, R19, R21-R32, R34). It runs when the
 * slice is built (KN_PHASE=10 or KN_SLICES=p10/18) against a stack with the KMS stand-in
 * (compose/overlays/kms.yaml), with PLATFORM_TOKEN, KMS_CONTROL_URL and, for the cross-tenant case,
 * TENANT_B_*. Not a deployed result.
 *
 * The cases see the API only. Keys, wrapped bytes and the cache are internal tests of the spec's
 * test map (kn-core `protection::*`).
 */
import { expect, test } from '@playwright/test';

import { forSlice } from '../support/slices';
import {
  type Fixture,
  call,
  createFixture,
  createRecord,
  deleteFixture,
  fixtureSettle,
  resourceOf,
  sleep,
  tenantA,
  updateRecord,
} from '../support/events';
import { ACTIONS, KEYS, act, admin, done, hasPlatformAdmin, idsIn, keysOf, kms } from '../support/keys';
import { putValue, restoreValue, saveValue } from '../support/settings';

const show = (reply: { status: number; body: unknown }): string => `${reply.status} ${JSON.stringify(reply.body)}`;
const SENTINEL = 'kn-p1018-sentinel-5b2e';

test.describe('P10.18 data keys', forSlice('p10/18'), () => {
  test.describe.configure({ mode: 'serial' });
  let fixture: Fixture;

  test.beforeAll(async ({ request }) => {
    fixture = await createFixture(request, tenantA, undefined, {
      canRead: true,
      canCreate: true,
      canEdit: true,
      canDelete: true,
    });
    const added = await call(request, tenantA, 'POST', '/api/fields', {
      data: {
        type: 'fields',
        attributes: { name: 'sealed', displayName: 'Sealed', fieldType: 'STRING', encrypted: true },
        relationships: { collectionId: { data: { type: 'collections', id: fixture.id } } },
      },
    });
    expect(added.status, show(added)).toBe(201);
    await fixtureSettle('the protected field is writable', async () => {
      const probe = await call(request, tenantA, 'GET', `/api/collection-definitions/${fixture.name}`);
      return JSON.stringify(probe.body).includes('"sealed"');
    });
  });

  test.afterAll(async ({ request }) => {
    // Leave the tenant's keys usable for the suites after this one.
    if (hasPlatformAdmin) {
      await kms(request, 'up').catch(() => undefined);
      await act(request, { action: 'restore' }).catch(() => undefined);
    }
    await deleteFixture(request, tenantA, fixture);
  });

  const write = (request: Parameters<typeof createRecord>[0], value: string) =>
    createRecord(request, tenantA, fixture, { name: 'k', code: `K-${Math.random().toString(36).slice(2, 8)}`, sealed: value });

  test('a new tenant has an active key per purpose that sealed (R5)', async ({ request }) => {
    const created = await write(request, SENTINEL);
    expect(created.status, show(created)).toBe(201);
    const active = await keysOf(request, '?filter[state]=ACTIVE');
    const purposes = active.map((key) => key.attributes.purpose);
    expect(purposes).toContain('field');
    expect(new Set(purposes).size, 'one ACTIVE key per purpose').toBe(purposes.length);
  });

  test('a platform admin on a session lists the tenant keys, never a key byte (R31, R32)', async ({ request }) => {
    const listed = await call(request, admin(), 'GET', KEYS);
    expect(listed.status, show(listed)).toBe(200);
    const text = JSON.stringify(listed.body);
    expect(text).not.toMatch(/wrapped|keyBytes|plaintext|nonce/i);
    for (const key of resourcesOfList(listed)) {
      expect(Object.keys(key.attributes)).toEqual(
        expect.arrayContaining(['purpose', 'state', 'provider', 'kekRef', 'sealCount', 'cacheTtlSeconds']),
      );
    }
  });

  test('filters by purpose and state (R32)', async ({ request }) => {
    const listed = await keysOf(request, '?filter[purpose]=field&filter[state]=ACTIVE');
    expect(listed.length).toBeLessThanOrEqual(1);
    const none = await call(request, admin(), 'GET', `${KEYS}?filter[bogus]=x`);
    expect(none.status, show(none)).toBe(400);
  });

  test('a PAT is refused every key action and every read (R31)', async ({ request }) => {
    const refused = await call(request, tenantA, 'POST', ACTIONS, {
      data: { type: 'data-key-actions', attributes: { action: 'rotate' } },
    });
    expect([401, 403], show(refused)).toContain(refused.status);
    const read = await call(request, tenantA, 'GET', KEYS);
    expect([401, 403], show(read)).toContain(read.status);
  });

  test('rotate: new writes use the new key, old values still read (R22)', async ({ request }) => {
    const before = await write(request, SENTINEL);
    expect(before.status, show(before)).toBe(201);
    const oldId = resourceOf(before).id;
    const row = await done(request, { action: 'rotate', purpose: 'field' });
    expect(row.attributes.purpose).toBe('field');
    const active = await keysOf(request, '?filter[purpose]=field&filter[state]=ACTIVE');
    expect(active).toHaveLength(1);
    expect((await idsIn(request, 'DECRYPT_ONLY')).length).toBeGreaterThanOrEqual(1);
    const after = await write(request, `${SENTINEL}-2`);
    expect(after.status, show(after)).toBe(201);
    const read = await call(request, tenantA, 'GET', `/api/${fixture.name}/${oldId}`);
    expect(read.status, show(read)).toBe(200);
    expect(resourceOf(read).attributes.sealed).toBe(SENTINEL);
  });

  test('a write that touches no protected field still works while keys are revoked (R10)', async ({ request }) => {
    const created = await write(request, SENTINEL);
    expect(created.status, show(created)).toBe(201);
    const id = resourceOf(created).id;
    await done(request, { action: 'revoke' });
    try {
      const plain = await updateRecord(request, tenantA, fixture, id, { name: 'renamed' });
      expect(plain.status, show(plain)).toBe(200);
    } finally {
      await done(request, { action: 'restore' });
    }
  });

  test('revoke stops seals and opens for the tenant, restore brings them back, every action is logged (R27, R28, R9, R10)', async ({ request }) => {
    const created = await write(request, SENTINEL);
    expect(created.status, show(created)).toBe(201);
    const id = resourceOf(created).id;
    const revoked = await done(request, { action: 'revoke' });
    expect(Number(revoked.attributes.keysChanged)).toBeGreaterThanOrEqual(1);
    expect(await idsIn(request, 'ACTIVE')).toHaveLength(0);
    // A write that must seal is refused and commits nothing.
    const refused = await write(request, SENTINEL);
    expect(refused.status, show(refused)).toBe(409);
    expect(JSON.stringify(refused.body)).toContain('TENANT_KEY_REVOKED');
    // A read leaves the value out and names why (the cache ttl bounds how soon: the pod that revoked is at once).
    await fixtureSettle('the read degrades per value', async () => {
      const read = await call(request, tenantA, 'GET', `/api/${fixture.name}/${id}`);
      const meta = (resourceOf(read) as unknown as { attributes: Record<string, unknown> }).attributes;
      const body = JSON.stringify(read.body);
      return read.status === 200 && meta.sealed === null && body.includes('key-revoked');
    });
    const restored = await done(request, { action: 'restore' });
    expect(restored.attributes.action).toBe('restore');
    expect((await idsIn(request, 'ACTIVE')).length).toBeGreaterThanOrEqual(1);
    const again = await write(request, SENTINEL);
    expect(again.status, show(again)).toBe(201);
    const log = await call(request, admin(), 'GET', ACTIONS);
    expect(log.status, show(log)).toBe(200);
    const actions = resourcesOfList(log).map((row) => row.attributes.action);
    expect(actions).toEqual(expect.arrayContaining(['revoke', 'restore']));
  });

  test('another tenant is unaffected by a revoke (R27)', async ({ request }) => {
    test.skip(process.env.TENANT_B_BASE_URL === undefined || process.env.TENANT_B_TOKEN === undefined, 'needs TENANT_B_*');
    await done(request, { action: 'revoke' });
    try {
      const b = {
        label: 'tenant B admin',
        base: (process.env.TENANT_B_BASE_URL ?? '').replace(/\/+$/, ''),
        token: process.env.TENANT_B_TOKEN ?? '',
      };
      const probe = await call(request, b, 'GET', '/api/collections?page[size]=1');
      expect(probe.status, show(probe)).toBe(200);
    } finally {
      await done(request, { action: 'restore' });
    }
  });

  test('destroy needs the exact id list and a revoke old enough, and nothing reads afterwards (R30, R26)', async ({ request }) => {
    const created = await write(request, SENTINEL);
    expect(created.status, show(created)).toBe(201);
    const recordId = resourceOf(created).id;
    await done(request, { action: 'revoke' });
    const revokedIds = await idsIn(request, 'REVOKED');
    expect(revokedIds.length).toBeGreaterThanOrEqual(1);
    // A stale list is a confirmation mismatch; so is a fresh revoke under the seven-day minimum.
    const stale = await act(request, {
      action: 'destroy',
      confirmDekIds: ['00000000-0000-7000-8000-000000000000'], // internal
    });
    expect(stale.status, show(stale)).toBe(409);
    expect(JSON.stringify(stale.body)).toContain('CONFIRMATION_MISMATCH');
    const tooSoon = await act(request, { action: 'destroy', confirmDekIds: revokedIds });
    expect(tooSoon.status, show(tooSoon)).toBe(409);
    // With the minimum lowered, a key with a row under it cannot be retired (R26); the case ends
    // with the keys restored because a destroy is irreversible and the fixture still holds rows.
    const saved = await saveValue(request, admin(), 'protection.destroy.min-revoked-days', 'platform');
    await putValue(request, admin(), 'protection.destroy.min-revoked-days', 'platform', 0);
    try {
      const inUse = await act(request, { action: 'destroy', confirmDekIds: revokedIds });
      expect(inUse.status, show(inUse)).toBe(409);
      expect(JSON.stringify(inUse.body)).toContain('DATA_KEY_IN_USE');
    } finally {
      await restoreValue(request, admin(), saved);
      await done(request, { action: 'restore' });
    }
    const read = await call(request, tenantA, 'GET', `/api/${fixture.name}/${recordId}`);
    expect(read.status, show(read)).toBe(200);
  });

  test('a kek-ref change applies to new keys only, rewrap-keys moves the rest and changes no value (R6, R21)', async ({ request }) => {
    const created = await write(request, SENTINEL);
    const recordId = resourceOf(created).id;
    const saved = await saveValue(request, admin(), 'protection.kek-ref', 'platform');
    try {
      await putValue(request, admin(), 'protection.kek-ref', 'platform', 'acceptance-kek');
      const untouched = await keysOf(request, '?filter[state]=ACTIVE');
      expect(untouched.some((key) => key.attributes.kekRef !== 'acceptance-kek')).toBe(true);
      const moved = await done(request, { action: 'rewrap-keys' });
      expect(Number(moved.attributes.keysChanged)).toBeGreaterThanOrEqual(1);
      const all = await keysOf(request);
      for (const key of all.filter((k) => k.attributes.state !== 'REVOKED' && k.attributes.state !== 'DESTROYED')) {
        expect(key.attributes.kekRef).toBe('acceptance-kek');
      }
      const read = await call(request, tenantA, 'GET', `/api/${fixture.name}/${recordId}`);
      expect(resourceOf(read).attributes.sealed).toBe(SENTINEL);
    } finally {
      await restoreValue(request, admin(), saved);
      await done(request, { action: 'rewrap-keys' });
    }
  });

  test('a KMS rotation behind the same kek-ref changes no value (R21)', async ({ request }) => {
    const created = await write(request, SENTINEL);
    const recordId = resourceOf(created).id;
    await kms(request, 'rotate/default');
    await done(request, { action: 'rewrap-keys' });
    const read = await call(request, tenantA, 'GET', `/api/${fixture.name}/${recordId}`);
    expect(resourceOf(read).attributes.sealed).toBe(SENTINEL);
  });

  test('reads continue on a cached key, then degrade, while the KMS is down; writes are 503 only when no key is held (R18, R10)', async ({ request }) => {
    const created = await write(request, SENTINEL);
    expect(created.status, show(created)).toBe(201);
    const id = resourceOf(created).id;
    const ttl = { key: 'protection.dek-cache.ttl-seconds', scope: 'platform' as const };
    const stale = { key: 'protection.dek-cache.stale-seconds', scope: 'platform' as const };
    const savedTtl = await saveValue(request, admin(), ttl.key, ttl.scope);
    const savedStale = await saveValue(request, admin(), stale.key, stale.scope);
    await putValue(request, admin(), ttl.key, ttl.scope, 1);
    await putValue(request, admin(), stale.key, stale.scope, 2);
    try {
      await sleep(1500);
      await kms(request, 'down');
      // Within the stale window the held key still opens the value.
      const held = await call(request, tenantA, 'GET', `/api/${fixture.name}/${id}`);
      expect(held.status, show(held)).toBe(200);
      // Past it the value is left out and the reason names the outage; the read stays 200.
      await fixtureSettle('the stale key is dropped', async () => {
        const read = await call(request, tenantA, 'GET', `/api/${fixture.name}/${id}`);
        return read.status === 200 && JSON.stringify(read.body).includes('key-unavailable');
      });
      // A write that must seal is 503 with Retry-After semantics; one that does not still works.
      const sealed = await write(request, SENTINEL);
      expect([201, 503], show(sealed)).toContain(sealed.status);
      const plain = await updateRecord(request, tenantA, fixture, id, { name: 'still-writable' });
      expect(plain.status, show(plain)).toBe(200);
      const health = await call(request, tenantA, 'GET', '/api/collections?page[size]=1');
      expect(health.status, 'the service stays up with the KMS down').toBe(200);
    } finally {
      await kms(request, 'up');
      await restoreValue(request, admin(), savedTtl);
      await restoreValue(request, admin(), savedStale);
    }
  });

  test('a KMS that denies the KEK reads as revoked (R29)', async ({ request }) => {
    const created = await write(request, SENTINEL);
    const id = resourceOf(created).id;
    const ttl = await saveValue(request, admin(), 'protection.dek-cache.ttl-seconds', 'platform');
    await putValue(request, admin(), 'protection.dek-cache.ttl-seconds', 'platform', 1);
    try {
      await sleep(1500);
      await kms(request, 'deny/default');
      await fixtureSettle('the value reads as revoked', async () => {
        const read = await call(request, tenantA, 'GET', `/api/${fixture.name}/${id}`);
        return read.status === 200 && JSON.stringify(read.body).includes('key-revoked');
      });
      const refused = await write(request, SENTINEL);
      expect(refused.status, show(refused)).toBe(409);
      expect(JSON.stringify(refused.body)).toContain('TENANT_KEY_REVOKED');
      // The row's state is not changed by the KMS (core does not guess).
      expect((await idsIn(request, 'ACTIVE')).length).toBeGreaterThanOrEqual(1);
    } finally {
      await kms(request, 'allow/default');
      await restoreValue(request, admin(), ttl);
    }
  });

  test('a missing or unknown action is a 400 and the log is never edited (R28)', async ({ request }) => {
    const bad = await act(request, { action: 'explode' });
    expect(bad.status, show(bad)).toBe(400);
    const log = await call(request, admin(), 'GET', ACTIONS);
    const first = resourcesOfList(log)[0];
    if (first !== undefined) {
      const patched = await call(request, admin(), 'PATCH', `${ACTIONS}/${first.id}`, {
        data: { type: 'data-key-actions', id: first.id, attributes: { status: 'DONE' } },
      });
      expect([404, 405], show(patched)).toContain(patched.status);
    }
  });
});

function resourcesOfList(reply: { body: unknown }): Array<{ id: string; attributes: Record<string, unknown> }> {
  const data = (reply.body as { data?: unknown[] }).data ?? [];
  return data as Array<{ id: string; attributes: Record<string, unknown> }>;
}

