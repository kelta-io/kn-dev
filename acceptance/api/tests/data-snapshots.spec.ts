/**
 * P10.07 data snapshots (spec: kn-dev/specs/p10/07-data-snapshots.md, §6).
 *
 * Kelta Next only. Black-box through `snapshot-specs` and `/api/data-snapshots` (capture, list,
 * items, `_verify`, `_diff`, delete). Status: written with the slice, not run on a stack yet; every
 * case skips until slice p10/07 is built. The in-process proofs are kn-core `authz_it::data_snapshots`
 * (capture, refusals, immutability, visibility, tamper, audit, withheld content, retention with a
 * hold, redaction), `core_metadata::snapshots::*::tests` (digest, diff, spec rules) and
 * `wiring::tests::snapshot_spec_registry_mutates_only_in_config_changed`.
 *
 * Each case makes its own collection and spec under a unique name and deletes them.
 */
import { expect, test, type APIRequestContext } from '@playwright/test';

import {
  call,
  resourceOf,
  createNamedCollection,
  createRecord,
  deleteCollection,
  expectError,
  show,
  tenantA,
  uniqueName,
  type Resource,
  type UserCollection,
} from '../support/records';
import { forSlice } from '../support/slices';
import { wire } from '../../support/wire';

const SPECS = '/api/snapshot-specs';
const SNAPSHOTS = '/api/data-snapshots';

const idOf = (result: { body: Record<string, unknown> }): string => (result.body.data as { id: string }).id;
const metaOf = (result: { body: Record<string, unknown> }): Record<string, unknown> =>
  result.body.meta as Record<string, unknown>;

test.describe('P10.07 data snapshots', forSlice('p10/07'), () => {
  const specs: string[] = [];
  const snapshots: string[] = [];
  const collections: UserCollection[] = [];
  test.afterEach(async ({ request }) => {
    for (const id of snapshots.splice(0)) await call(request, tenantA, 'DELETE', `${SNAPSHOTS}/${id}`);
    for (const id of specs.splice(0)) await call(request, tenantA, 'DELETE', `${SPECS}/${id}`);
    for (const c of collections.splice(0)) await deleteCollection(request, tenantA, c);
  });

  async function invoices(request: APIRequestContext): Promise<{ collection: UserCollection; record: Resource }> {
    const collection = await createNamedCollection(request, tenantA, uniqueName('acc_inv'), [
      { name: 'number', type: 'STRING' },
    ]);
    collections.push(collection);
    const record = await createRecord(request, tenantA, collection.name, { number: '2026-1' });
    return { collection, record };
  }

  async function spec(request: APIRequestContext, attributes: Record<string, unknown>) {
    const result = await call(request, tenantA, 'POST', SPECS, {
      body: { data: { type: 'snapshot-specs', attributes } },
    });
    if (result.status === 201) specs.push(idOf(result));
    return result;
  }

  async function capture(
    request: APIRequestContext,
    name: string,
    params: Record<string, unknown> = {},
    subject?: { type: string; id: string },
  ) {
    const result = await call(request, tenantA, 'POST', SNAPSHOTS, {
      body: { data: {
        type: 'data-snapshots',
        attributes: { spec: name, params },
        ...(subject ? { relationships: { subject: { data: subject } } } : {}),
      } },
    });
    if (result.status === 201) snapshots.push(idOf(result));
    return result;
  }

  test('the spec type, its parameters and its limits are checked on save', async ({ request }) => {
    const name = uniqueName('acc-spec').replace(/_/g, '-');
    const unknownParam = await spec(request, {
      name,
      records: [{ collection: 'nothing', id: { param: 'missing' } }],
    });
    expectError(unknownParam, 400, 'snapshotSpec');
    const filterWithoutLimit = await spec(request, {
      name,
      records: [{ collection: 'nothing', filter: { number: { eq: 'x' } } }],
    });
    expectError(filterWithoutLimit, 400, 'snapshotSpec');
  });

  test('capture answers the check order and a first failure writes nothing', async ({ request }) => {
    const { collection, record } = await invoices(request);
    const name = uniqueName('acc-spec').replace(/_/g, '-');
    const made = await spec(request, {
      name,
      params: [{ name: 'invoice', type: 'uuid', required: true }],
      records: [{ collection: collection.name, id: { param: 'invoice' } }],
    });
    expect(made.status, show(made)).toBe(201);
    expect((await capture(request, uniqueName('acc-none'))).status).toBe(400);
    expect((await capture(request, name)).status).toBe(400);
    const hidden = await capture(request, name, { invoice: wire(record.id.slice(0, 3), '01900000-0000-7000-8000-000000000000') });
    expectError(hidden, 422, 'SNAPSHOT_ITEM_HIDDEN');
    const listed = await call(request, tenantA, 'GET', `${SNAPSHOTS}?filter[spec]=${name}`);
    expect(listed.body.data, show(listed)).toHaveLength(0);
    const ok = await capture(request, name, { invoice: record.id });
    expect(ok.status, show(ok)).toBe(201);
    expect(ok.headers['cache-control']).toContain('no-store');
  });

  test('a snapshot cannot be changed; a young one is not deleted', async ({ request }) => {
    const { collection, record } = await invoices(request);
    const name = uniqueName('acc-spec').replace(/_/g, '-');
    await spec(request, { name, records: [{ collection: collection.name, id: record.id }] });
    const made = await capture(request, name);
    expect(made.status, show(made)).toBe(201);
    const id = idOf(made);
    const patch = await call(request, tenantA, 'PATCH', `${SNAPSHOTS}/${id}`, {
      body: { data: { type: 'data-snapshots', id, attributes: { label: 'x' } } },
    });
    expect(patch.status, show(patch)).toBe(403);
    expect((await call(request, tenantA, 'DELETE', `${SNAPSHOTS}/${id}`)).status).toBe(403);
  });

  test('verify matches, a pin outlives a record change, and diff names the change', async ({ request }) => {
    const { collection, record } = await invoices(request);
    const name = uniqueName('acc-spec').replace(/_/g, '-');
    await spec(request, { name, records: [{ collection: collection.name, id: record.id }] });
    const first = await capture(request, name);
    const id = idOf(first);
    const patched = await call(request, tenantA, 'PATCH', `/api/${collection.name}/${record.id}`, {
      body: { data: { type: collection.name, id: record.id, attributes: { number: '2026-2' } } },
    });
    expect(patched.status, show(patched)).toBe(200);
    const items = await call(request, tenantA, 'GET', `${SNAPSHOTS}/${id}/items`);
    expect(JSON.stringify(items.body)).toContain('2026-1');
    const verified = await call(request, tenantA, 'GET', `${SNAPSHOTS}/${id}/_verify`);
    expect(verified.status, show(verified)).toBe(200);
    expect(resourceOf(verified).attributes.matches, show(verified)).toBe(true);
    const diff = await call(request, tenantA, 'GET', `${SNAPSHOTS}/${id}/_diff`);
    expect(diff.status, show(diff)).toBe(200);
    expect(metaOf(diff).identical, show(diff)).toBe(false);
    const second = await capture(request, name);
    const pair = await call(request, tenantA, 'GET', `${SNAPSHOTS}/${id}/_diff?withSnapshot=${idOf(second)}`);
    expect(pair.status, show(pair)).toBe(200);
    expect(metaOf(pair).identical, show(pair)).toBe(false);
  });

  test('a capture pins the config version used even after the spec changes', async ({ request }) => {
    const { collection, record } = await invoices(request);
    const name = uniqueName('acc-spec').replace(/_/g, '-');
    const made = await spec(request, { name, records: [{ collection: collection.name, id: record.id }] });
    expect(made.status, show(made)).toBe(201);

    const first = await capture(request, name);
    expect(first.status, show(first)).toBe(201);
    expect(resourceOf(first).attributes.specVersion).toBe(1);

    const id = idOf(made);
    const patched = await call(request, tenantA, 'PATCH', `${SPECS}/${id}`, {
      body: { data: { type: 'snapshot-specs', id, attributes: { retainDays: 5 } } },
    });
    expect(patched.status, show(patched)).toBe(200);
    const second = await capture(request, name);
    expect(second.status, show(second)).toBe(201);
    expect(resourceOf(second).attributes.specVersion).toBe(2);
    const stored = await call(request, tenantA, 'GET', `${SNAPSHOTS}/${idOf(first)}`);
    expect(stored.status, show(stored)).toBe(200);
    expect(resourceOf(stored).attributes.specVersion).toBe(1);
  });

  test('a wire subject filter matches only that subject on every page', async ({ request }) => {
    const { collection, record } = await invoices(request);
    const other = await createRecord(request, tenantA, collection.name, { number: '2026-2' });
    const name = uniqueName('acc-spec').replace(/_/g, '-');
    const made = await spec(request, { name, records: [{ collection: collection.name, id: record.id }] });
    expect(made.status, show(made)).toBe(201);

    const first = await capture(request, name, {}, { type: collection.name, id: record.id });
    const unrelated = await capture(request, name, {}, { type: collection.name, id: other.id });
    const last = await capture(request, name, {}, { type: collection.name, id: record.id });
    for (const result of [first, unrelated, last]) expect(result.status, show(result)).toBe(201);

    const filter = `filter[spec]=${name}&filter[subjectType]=${collection.name}&filter[subject]`;
    const page = await call(request, tenantA, 'GET', `${SNAPSHOTS}?${filter}=${record.id}&page[size]=1`);
    expect(page.status, show(page)).toBe(200);
    expect(page.body.data).toEqual([expect.objectContaining({ id: idOf(last) })]);
    const next = (page.body.links as { next: string }).next;
    const following = await call(request, tenantA, 'GET', next.slice(next.indexOf('/api/')));
    expect(following.status, show(following)).toBe(200);
    expect(following.body.data).toEqual([expect.objectContaining({ id: idOf(first) })]);
    expect((following.body.links as { next?: string }).next).toBeUndefined();

    const wrongPrefix = `usr_${record.id.slice(4)}`;
    const invalid = await call(request, tenantA, 'GET', `${SNAPSHOTS}?${filter}=${wrongPrefix}`);
    expectError(invalid, 400, 'INVALID_QUERY');
  });

  test('the audit event names the digest and no values', async ({ request }) => {
    const { collection, record } = await invoices(request);
    const name = uniqueName('acc-spec').replace(/_/g, '-');
    await spec(request, { name, records: [{ collection: collection.name, id: record.id }] });
    const made = await capture(request, name);
    expect(made.status, show(made)).toBe(201);
    const id = idOf(made);
    const { digest } = resourceOf(made).attributes;
    expect(digest).toMatch(/^sha256:[0-9a-f]{64}$/);
    await expect(async () => {
      const events = await call(request, tenantA, 'GET', `/api/audit-events?filter[eventType]=data-snapshot.captured&filter[targetId]=${id}&page[size]=20`);
      expect(events.status, show(events)).toBe(200);
      const row = (events.body.data as Resource[]).find(({ attributes }) => attributes.targetId === id);
      expect(row?.attributes.details).toMatchObject({ spec: name, digest, records: 1 });
      expect(JSON.stringify(row?.attributes.details)).not.toContain('2026-1');
    }).toPass({ timeout: 15_000 });
  });
});
