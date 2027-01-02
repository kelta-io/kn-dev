/**
 * P8.44d: an erasure reaches the copies, and its report is true (spec specs/p8/44-data-safety.md,
 * R26, R27). The rest of an erasure is erasure.spec.ts. Status: written with the spec, not yet run.
 *
 * The snapshot case goes when the spec's question Q1 removes data snapshots.
 */
import { expect, test, type APIRequestContext } from '@playwright/test';

import { createUserCollection, deleteCollection, tenantA, uniqueName, type UserCollection } from '../support/collections';
import { createRecord } from '../support/records';
import { forSlice } from '../support/slices';
import { call, findSettingValue, removeSettingValue, resourceOf, writeSettingValue } from '../support/tenancy';

const ACCESS = { recordAccess: { canRead: true, canCreate: true, canEdit: true, canDelete: true } };
const SWITCH = 'flows.log-retention.dry-run';

async function erase(request: APIRequestContext, collection: string, id: string): Promise<Record<string, unknown>> {
  const created = await call(request, tenantA, 'POST', '/api/erasure-requests', {
    data: { type: 'erasure-requests', attributes: { subjectCollection: collection, subjectId: id, mode: 'anonymize', reasonKey: 'subject-request' } },
  });
  expect(created.status, JSON.stringify(created.body)).toBe(201);
  const path = `/api/erasure-requests/${resourceOf(created).id}`;
  let now: Record<string, unknown> = {};
  const reaches = (status: string) =>
    expect.poll(async () => {
      now = resourceOf(await call(request, tenantA, 'GET', path)).attributes;
      return now.status;
    }, { timeout: 180_000 }).toBe(status);
  await reaches('PLANNED');
  const confirmed = await call(request, tenantA, 'PATCH', path, {
    data: { type: 'erasure-requests', id: resourceOf(created).id, attributes: { status: 'CONFIRMED', confirmCounts: (now.counts as { total: number }).total } },
  });
  expect(confirmed.status, JSON.stringify(confirmed.body)).toBe(200);
  await reaches('COMPLETED');
  return now;
}

test.describe('P8.44d erasure and its copies', forSlice('p8/44d'), () => {
  let collection: UserCollection;
  test.beforeEach(async ({ request }) => {
    collection = await createUserCollection(request, tenantA, [{ name: 'fullName', type: 'STRING', classification: 'pii' }], { name: uniqueName('acc_p844') }, ACCESS);
  });
  test.afterEach(async ({ request }) => {
    await deleteCollection(request, tenantA, collection);
  });

  test('an erased value leaves the data snapshots too', async ({ request }) => {
    const record = await createRecord(request, tenantA, collection.name, { fullName: 'Ada Lovelace' });
    const name = uniqueName('acc-p844').replace(/_/g, '-');
    const spec = await call(request, tenantA, 'POST', '/api/snapshot-specs', {
      data: { type: 'snapshot-specs', attributes: { name, records: [{ collection: collection.name, id: record.id }] } },
    });
    expect(spec.status, JSON.stringify(spec.body)).toBe(201);
    try {
      const taken = await call(request, tenantA, 'POST', '/api/data-snapshots', { data: { type: 'data-snapshots', attributes: { spec: name, params: {} } } });
      expect(taken.status, JSON.stringify(taken.body)).toBe(201);
      const snapshot = `/api/data-snapshots/${resourceOf(taken).id}`;
      expect(JSON.stringify((await call(request, tenantA, 'GET', `${snapshot}/items`)).body)).toContain('Ada Lovelace');

      await erase(request, collection.name, record.id);

      const items = await call(request, tenantA, 'GET', `${snapshot}/items`);
      expect(items.status, JSON.stringify(items.body)).toBe(200);
      expect(JSON.stringify(items.body)).not.toContain('Ada Lovelace');
      // The snapshot still proves itself: a cleared item keeps its key and digest (spec p10/07 R27).
      const verified = await call(request, tenantA, 'GET', `${snapshot}/_verify`);
      expect(resourceOf(verified).attributes.matches, JSON.stringify(verified.body)).toBe(true);
    } finally {
      await call(request, tenantA, 'DELETE', `/api/snapshot-specs/${resourceOf(spec).id}`);
    }
  });

  test('the report does not promise a date for a clean-up that is off', async ({ request }) => {
    const before = await findSettingValue(request, tenantA, SWITCH);
    const reported = async (): Promise<unknown> => {
      const record = await createRecord(request, tenantA, collection.name, { fullName: 'Ada Lovelace' });
      return ((await erase(request, collection.name, record.id)).surfaces as Record<string, unknown>).flowRuns;
    };
    try {
      expect((await writeSettingValue(request, tenantA, SWITCH, true)).status).toBeLessThan(300);
      const off = { retainedBy: 'flows.log-retention.max-age-days', cleanup: 'core.flow-runs.retention' };
      await expect.poll(reported, { timeout: 120_000 }).toMatchObject({ ...off, state: 'kept', armed: false, retainedUntil: null });
      expect((await writeSettingValue(request, tenantA, SWITCH, false)).status).toBeLessThan(300);
      await expect.poll(reported, { timeout: 120_000 }).toMatchObject({ ...off, state: 'retained', armed: true, retainedUntil: expect.any(String) });
    } finally {
      if (before === null) await removeSettingValue(request, tenantA, SWITCH);
      else await writeSettingValue(request, tenantA, SWITCH, before.value);
    }
  });
});
