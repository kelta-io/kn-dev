/**
 * P1.05 — record-change events on KELTA_RECORDS
 * (spec: kn-dev/specs/p1/05-outbox-events.md, R1–R11, R27, R28, C4, C7–C10).
 *
 * Status: not yet run (runs when 08 lands). Kelta Next only (spec
 * Q32).
 *
 * Every case writes over HTTP, then reads the collection's subject from the stream sequence it
 * noted before the write. The fixture collection has a random name, so no other traffic shares
 * its subject. Every case writes records through the write pipeline, so the file runs when slice
 * 08 lands. Environment: see support/events.ts.
 */
import { expect, test } from '@playwright/test';
import { storedId, wire } from '../../support/wire';
import { grantOwnedRecordAccess, releaseOwnedRecordAccess } from '../../support/owned-record-access';
import { sliceBuilt } from '../support/slices';
import {
  type Captured,
  type Fixture,
  type Resource,
  LARGE_EVENT,
  LARGE_EVENT_BYTES,
  RECORDS_STREAM,
  RECORD_SUBJECT_PREFIX,
  UUID_V7,
  call,
  changeTypeOf,
  collect,
  createFixture,
  fixtureSettle,
  createRecord,
  dataOf,
  deleteFixture,
  deleteRecord,
  eventsFor,
  expectRecordEvent,
  header,
  isRecord,
  natsConnect,
  nextSeq,
  ownTenantId,
  payloadOf,
  recordFilter,
  relatedId,
  resourceOf,
  runsWhen,
  secondUser,
  seqAfter,
  slicesBuilt,
  storedEventId,
  tenantA,
  tenantB,
  updateRecord,
} from '../support/events';

test.skip(!slicesBuilt('08'), runsWhen('08'));
test.describe.configure({ mode: 'serial' });

let fixture: Fixture | null = null;
let tenantId = '';

test.beforeAll(async ({ request }) => {
  tenantId = await ownTenantId(request, tenantA);
  fixture = await createFixture(request, tenantA, undefined, {canRead: true, canCreate: true, canEdit: true, canDelete: true});
});

test.afterAll(async ({ request }) => {
  if (fixture !== null) {
    await deleteFixture(request, tenantA, fixture);
  }
});

function fx(): Fixture {
  if (fixture === null) {
    throw new Error('fixture not created');
  }
  return fixture;
}

async function eventsSince(start: number, expected: number): Promise<Captured[]> {
  return collect(RECORDS_STREAM, recordFilter(fx().name), start, { expected });
}

/**
 * Creates a setup record and waits for its CREATED event, which the outbox may publish after the
 * HTTP response. Returns the record and the stream sequence where the case's own reads start.
 */
async function setupRecord(
  request: Parameters<typeof createRecord>[0],
  attributes: Record<string, unknown>,
): Promise<{ record: Resource; start: number }> {
  const before = await nextSeq(RECORDS_STREAM);
  const created = await createRecord(request, tenantA, fx(), attributes);
  expect(created.status, JSON.stringify(created.body)).toBe(201);
  const record = resourceOf(created);
  return { record, start: await seqAfter(RECORDS_STREAM, recordFilter(fx().name), before, record.id) };
}

test.describe('record-change events (kept behavior)', () => {
  test('create publishes one record.created event', async ({ request }) => {
    const start = await nextSeq(RECORDS_STREAM);
    const created = await createRecord(request, tenantA, fx(), { name: 'alpha', note: 'n0', code: 'c-alpha' });
    expect(created.status, JSON.stringify(created.body)).toBe(201);
    const record = resourceOf(created);

    const messages = await eventsSince(start, 1);
    expect(messages, 'exactly one event on the collection').toHaveLength(1);
    const [event] = messages;
    expectRecordEvent(event, tenantId, fx().name);
    expect(event.body.eventType).toBe('record.created');
    const payload = payloadOf(event);
    expect(payload.recordId).toBe(storedEventId(record.id));
    expect(payload.changeType).toBe('CREATED');
    expect(payload.previousData).toBeNull();
    expect(payload.changedFields).toEqual([]);
    expect(payload.containsMaskedFields, 'no field of the fixture is masked').toBe(false);
    expect(payload.ownerScoped, 'the fixture is not owner-scoped').toBe(false);
    const data = dataOf(event, 'data');
    expect(data.name).toBe('alpha');
    expect(data.note).toBe('n0');
    expect(data.code).toBe('c-alpha');
  });

  test('update publishes one record.updated event', async ({ request }) => {
    const { record, start } = await setupRecord(request, { name: 'beta', note: 'n0', code: 'c-beta' });
    const updated = await updateRecord(request, tenantA, fx(), record.id, { note: 'n1' });
    expect(updated.status, JSON.stringify(updated.body)).toBe(200);

    const messages = await eventsSince(start, 1);
    expect(messages).toHaveLength(1);
    const [event] = messages;
    expectRecordEvent(event, tenantId, fx().name);
    expect(event.body.eventType).toBe('record.updated');
    const payload = payloadOf(event);
    expect(payload.recordId).toBe(storedEventId(record.id));
    expect(payload.changeType).toBe('UPDATED');
    const after = dataOf(event, 'data');
    const before = dataOf(event, 'previousData');
    expect(after.note).toBe('n1');
    expect(after.name, 'data is the whole record, not only the patch').toBe('beta');
    expect(before.note).toBe('n0');
    expect(before.name).toBe('beta');
    const changed = payload.changedFields as unknown[];
    expect(changed).toContain('note');
    expect(changed).not.toContain('name');
    expect(changed).not.toContain('updatedAt');
  });

  test('delete publishes one record.deleted event', async ({ request }) => {
    const { record, start } = await setupRecord(request, { name: 'gamma', note: 'n0', code: 'c-gamma' });
    const deleted = await deleteRecord(request, tenantA, fx(), record.id);
    expect(deleted.status, JSON.stringify(deleted.body)).toBe(204);

    const messages = await eventsSince(start, 1);
    expect(messages).toHaveLength(1);
    const [event] = messages;
    expectRecordEvent(event, tenantId, fx().name);
    expect(event.body.eventType).toBe('record.deleted');
    const payload = payloadOf(event);
    expect(payload.recordId).toBe(storedEventId(record.id));
    expect(payload.changeType).toBe('DELETED');
    expect(payload.previousData).toBeNull();
    expect(payload.changedFields).toEqual([]);
    expect(dataOf(event, 'data').name, 'data is the record before the delete').toBe('gamma');
  });

  test('refused writes publish nothing', async ({ request }) => {
    const { record, start } = await setupRecord(request, { name: 'delta', note: 'n0', code: 'c-delta' });
    const unknownId = wire(record.id.slice(0, 3), crypto.randomUUID());

    const missingRequired = await createRecord(request, tenantA, fx(), { name: 'no code' });
    expect(missingRequired.status, JSON.stringify(missingRequired.body)).toBe(400);
    const clearRequired = await updateRecord(request, tenantA, fx(), record.id, { code: null });
    expect(clearRequired.status, JSON.stringify(clearRequired.body)).toBe(400);
    const updateUnknown = await updateRecord(request, tenantA, fx(), unknownId, { note: 'x' });
    expect(updateUnknown.status, JSON.stringify(updateUnknown.body)).toBe(404);
    const deleteUnknown = await deleteRecord(request, tenantA, fx(), unknownId);
    expect(deleteUnknown.status, JSON.stringify(deleteUnknown.body)).toBe(404);

    // A sentinel write after the refused ones: its event proves the pipeline was flowing, so
    // the absence of the others means something.
    const sentinel = resourceOf(await createRecord(request, tenantA, fx(), { name: 'sentinel', note: 'n0', code: 'c-sentinel' }));
    const messages = await eventsSince(start, 1);
    expect(messages.map((message) => payloadOf(message).recordId)).toEqual([storedEventId(sentinel.id)]);
  });

  test('sequential updates arrive in order', async ({ request }) => {
    const { record, start } = await setupRecord(request, { name: 'epsilon', note: 'u00', code: 'c-epsilon' });
    const notes = Array.from({ length: 10 }, (_, index) => `u${String(index + 1).padStart(2, '0')}`);
    for (const note of notes) {
      const result = await updateRecord(request, tenantA, fx(), record.id, { note });
      expect(result.status, JSON.stringify(result.body)).toBe(200);
    }
    const messages = eventsFor(await eventsSince(start, notes.length), record.id);
    expect(messages.map(changeTypeOf)).toEqual(notes.map(() => 'UPDATED'));
    expect(messages.map((message) => dataOf(message, 'data').note)).toEqual(notes);
  });

  test('an oversized record publishes a slim event', async ({ request }) => {
    test.skip(!LARGE_EVENT, 'needs LARGE_EVENT=1');
    test.setTimeout(180_000);
    // With events.max-payload-bytes at its default 0, the limit is the server's max_payload
    // minus 65 536 bytes (spec R10, Q23); exceed it by 16 KiB.
    const nc = await natsConnect();
    const maxPayload = nc.info?.max_payload ?? 1_048_576;
    await nc.close();
    const size = Number(LARGE_EVENT_BYTES ?? String(maxPayload - 65_536 + 16_384));

    const start = await nextSeq(RECORDS_STREAM);
    const created = await createRecord(request, tenantA, fx(), {
      name: 'large',
      note: 'n0',
      code: 'c-large',
      body: 'x'.repeat(size),
    });
    expect(created.status, `create with a ${size}-character body`).toBe(201);
    const record = resourceOf(created);

    const messages = await eventsSince(start, 1);
    expect(messages).toHaveLength(1);
    const [event] = messages;
    expectRecordEvent(event, tenantId, fx().name);
    const payload = payloadOf(event);
    expect(payload.payloadOmitted).toBe(true);
    expect('data' in payload).toBe(false);
    expect('previousData' in payload).toBe(false);
    expect(payload.recordId).toBe(storedEventId(record.id));
    expect(event.bytes).toBeLessThan(maxPayload);

    // A consumer re-reads the record by id.
    const reread = await call(request, tenantA, 'GET', `/api/${fx().name}/${record.id}`);
    expect(reread.status).toBe(200);
    expect(String(resourceOf(reread).attributes.body).length).toBe(size);
  });

  test("another tenant's filter sees none of these events", async ({ request }) => {
    test.skip(tenantB === null, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN');
    const otherTenantId = await ownTenantId(request, tenantB!);
    expect(otherTenantId).not.toBe(tenantId);
    const start = await nextSeq(RECORDS_STREAM);
    const record = resourceOf(await createRecord(request, tenantA, fx(), { name: 'zeta', note: 'n0', code: 'c-zeta' }));

    const own = await eventsSince(start, 1);
    expect(own.map((message) => message.subject)).toEqual([`${RECORD_SUBJECT_PREFIX}.${tenantId}.${fx().name}`]);
    const other = await collect(RECORDS_STREAM, `${RECORD_SUBJECT_PREFIX}.${otherTenantId}.>`, start, {});
    const leaked = other.filter((message) => isRecord(message.body.payload) && message.body.payload.recordId === storedEventId(record.id));
    expect(leaked).toEqual([]);
    expect(other.every((message) => message.body.tenantId === otherTenantId)).toBe(true);
  });
});

test.describe('record-change events (deliberate changes)', () => {
  test('userId is the acting user', async ({ request }) => {
    if (sliceBuilt('p2/14')) expect(secondUser, 'selected P2 fixture requires SECOND_TOKEN').not.toBeNull();
    else test.skip(secondUser === null, 'needs SECOND_TOKEN');
    const operator = (method: 'GET' | 'POST' | 'DELETE', path: string, body?: Record<string, unknown>) => call(request, tenantA, method, path, body);
    let grant: string | undefined;
    if (sliceBuilt('p2/14')) {
      const owner = resourceOf(await call(request, tenantA, 'GET', '/api/me'));
      const actor = resourceOf(await call(request, secondUser!, 'GET', '/api/me'));
      const ownerProfile = relatedId(owner, 'profile');
      const actorProfile = relatedId(actor, 'profile');
      expect(typeof ownerProfile).toBe('string');
      expect(typeof actorProfile).toBe('string');
      if (ownerProfile !== actorProfile) grant = await grantOwnedRecordAccess(operator, fixtureSettle, true, fx(),
        {canRead: true, canEdit: true, canDelete: true},
        (method, path, body) => call(request, secondUser!, method, path, body));
    }
    try {
    const start = await nextSeq(RECORDS_STREAM);
    const created = resourceOf(await createRecord(request, tenantA, fx(), { name: 'eta', note: 'n0', code: 'c-eta' }));
    const creator = relatedId(created, 'createdBy');
    expect(typeof creator, 'createdBy is returned').toBe('string');

    const updated = await updateRecord(request, secondUser!, fx(), created.id, { note: 'by second user' });
    expect(updated.status, JSON.stringify(updated.body)).toBe(200);
    const editor = relatedId(resourceOf(updated), 'updatedBy');
    expect(typeof editor, 'updatedBy is returned').toBe('string');
    expect(editor, 'SECOND_TOKEN must belong to another user').not.toBe(creator);
    const deleted = await deleteRecord(request, secondUser!, fx(), created.id);
    expect(deleted.status).toBe(204);

    const messages = eventsFor(await eventsSince(start, 3), created.id);
    expect(messages.map(changeTypeOf)).toEqual(['CREATED', 'UPDATED', 'DELETED']);
    expect(messages[0].body.userId, 'create event names the creator (spec C7)').toBe(storedId('usr', String(creator)));
    expect(messages[1].body.userId, 'update event names the editor, not the creator (spec C7)').toBe(storedId('usr', String(editor)));
    expect(messages[2].body.userId, 'delete event names the deleting user (spec C7)').toBe(storedId('usr', String(editor)));
    } finally {
      if (grant !== undefined) await releaseOwnedRecordAccess(operator, fixtureSettle, grant);
    }
  });

  test('correlationId is set', async ({ request }) => {
    const start = await nextSeq(RECORDS_STREAM);
    const record = resourceOf(await createRecord(request, tenantA, fx(), { name: 'theta', note: 'n0', code: 'c-theta' }));
    const [event] = eventsFor(await eventsSince(start, 1), record.id);
    expect(typeof event.body.correlationId, 'the writing request id (spec C8)').toBe('string');
    expect(String(event.body.correlationId).length).toBeGreaterThan(0);
  });

  test('eventId is a UUIDv7', async ({ request }) => {
    const start = await nextSeq(RECORDS_STREAM);
    const record = resourceOf(await createRecord(request, tenantA, fx(), { name: 'iota', note: 'n0', code: 'c-iota' }));
    const [event] = eventsFor(await eventsSince(start, 1), record.id);
    expect(String(event.body.eventId)).toMatch(UUID_V7);
  });

  test('Kelta-Outbox-Seq increases per record', async ({ request }) => {
    const start = await nextSeq(RECORDS_STREAM);
    const record = resourceOf(await createRecord(request, tenantA, fx(), { name: 'kappa', note: 'n0', code: 'c-kappa' }));
    for (let round = 1; round <= 5; round += 1) {
      const result = await updateRecord(request, tenantA, fx(), record.id, { note: `n${round}` });
      expect(result.status).toBe(200);
    }
    const messages = eventsFor(await eventsSince(start, 6), record.id);
    expect(messages).toHaveLength(6);
    const seqs = messages.map((message) => header(message, 'Kelta-Outbox-Seq'));
    seqs.forEach((value) => expect(value ?? '', 'header present and decimal').toMatch(/^\d+$/));
    // Compare values of one record only (spec Q2): nothing is promised across records.
    const numbers = seqs.map((value) => BigInt(value ?? '0'));
    for (let index = 1; index < numbers.length; index += 1) {
      expect(numbers[index] > numbers[index - 1], `seq ${numbers[index]} after ${numbers[index - 1]}`).toBe(true);
    }
  });
});
