/**
 * P2.21 draft executable contract: protected values never reach a record event (spec
 * specs/p2/21-field-protection.md, R7, C6). Not an implementation or deployed result.
 *
 * Reads the record stream directly: the event store is the durable plaintext copy this slice has
 * to rule out. Environment: see support/events.ts.
 */
import { expect, test, type APIRequestContext } from '@playwright/test';
import { forSlice } from '../support/slices';
import {
  type Fixture,
  RECORDS_STREAM,
  call,
  collect,
  createFixture,
  createRecord,
  dataOf,
  deleteFixture,
  deleteRecord,
  fixtureSettle,
  nextSeq,
  payloadOf,
  recordFilter,
  resourceOf,
  tenantA,
  updateRecord,
} from '../support/events';

const SENTINEL = 'kn-p221-event-sentinel-41d2';

async function addField(request: APIRequestContext, fixture: Fixture, name: string, attributes: Record<string, unknown>): Promise<void> {
  const added = await call(request, tenantA, 'POST', '/api/fields', {
    data: {
      type: 'fields',
      attributes: { name, displayName: name, fieldType: 'STRING', ...attributes },
      relationships: { collectionId: { data: { type: 'collections', id: fixture.id } } },
    },
  });
  expect(added.status, JSON.stringify(added.body)).toBe(201);
}

test.describe('P2.21 record events', forSlice('p2/21'), () => {
  test.describe.configure({ mode: 'serial' });
  let fixture: Fixture | null = null;

  test.beforeAll(async ({ request }) => {
    fixture = await createFixture(request, tenantA, undefined, { canRead: true, canCreate: true, canEdit: true, canDelete: true });
    await addField(request, fixture, 'sealed', { encrypted: true });
    await addField(request, fixture, 'token', { classification: 'secret' });
    const name = fixture.name;
    await fixtureSettle('protected fields are writable', async () => {
      const probe = await call(request, tenantA, 'GET', `/api/collection-definitions/${name}`);
      return JSON.stringify(probe.body).includes('"token"');
    });
  });
  test.afterAll(async ({ request }) => {
    if (fixture !== null) await deleteFixture(request, tenantA, fixture);
  });

  test('no event carries a protected value, and an update of only protected fields names them', async ({ request }) => {
    const f = fixture!;
    const start = await nextSeq(RECORDS_STREAM);
    const created = await createRecord(request, tenantA, f, { name: 'event', code: 'E-1', sealed: SENTINEL, token: SENTINEL });
    expect(created.status, JSON.stringify(created.body)).toBe(201);
    const id = resourceOf(created).id;
    const updated = await updateRecord(request, tenantA, f, id, { sealed: `${SENTINEL}-2`, token: `${SENTINEL}-2` });
    expect(updated.status, JSON.stringify(updated.body)).toBe(200);
    const removed = await deleteRecord(request, tenantA, f, id);
    expect(removed.status, JSON.stringify(removed.body)).toBe(204);

    const events = await collect(RECORDS_STREAM, recordFilter(f.name), start, { expected: 3 });
    expect(events).toHaveLength(3);
    for (const event of events) {
      expect(JSON.stringify(event.body)).not.toContain(SENTINEL);
      const data = dataOf(event, 'data');
      expect(data).not.toHaveProperty('sealed');
      expect(data).not.toHaveProperty('token');
    }
    const update = payloadOf(events[1]!);
    expect(update.changedFields).toEqual(expect.arrayContaining(['sealed', 'token']));
  });
});
