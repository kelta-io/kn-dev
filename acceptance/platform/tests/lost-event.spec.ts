/**
 * P1.05 — the lost-event check: a committed write's record-change event reaches the stream
 * exactly once, and an uncommitted write's never does
 * (spec: kn-dev/specs/p1/05-outbox-events.md, R26, C1, C2, C3, C5, Q18; ROADMAP acceptance suite).
 *
 * Status: not yet run (runs when 08 lands). Kelta Next only (spec
 * Q32).
 *
 * The database is the truth: after the load, the collection's records are listed over HTTP, and
 * every listed record must have exactly one CREATED event, while every CREATED event must belong
 * to a listed (or deliberately deleted) record. A write whose response was lost (status 0 or a
 * 5xx) may or may not have committed; the listing decides.
 *
 * Every case writes records through the write pipeline, so the file runs when slice 08 lands.
 * The fault cases run operator-supplied commands (KILL_CMD, NATS_KILL_CMD, …) and belong on a
 * throwaway stack only. Environment: see support/events.ts.
 */
import { expect, test } from '@playwright/test';
import {
  type ApiResult,
  type Captured,
  type Fixture,
  EVENT_TIMEOUT_MS,
  KILL_CMD,
  LOAD_RECORDS,
  NATS_KILL_CMD,
  NATS_RECOVER_CMD,
  RECORDS_STREAM,
  RECOVER_CMD,
  RECOVER_TIMEOUT_MS,
  SEARCH_CHECK,
  makeSearchable,
  allRecordIds,
  call,
  changeTypeOf,
  collect,
  createFixture,
  createRecord,
  dataOf,
  deleteFixture,
  deleteRecord,
  eventsFor,
  header,
  isRecord,
  nextSeq,
  payloadOf,
  pool,
  range,
  recordFilter,
  resourceOf,
  run,
  runsWhen,
  searchToken,
  sleep,
  slicesBuilt,
  storedEventId,
  tenantA,
  updateRecord,
  waitForNats,
  waitForRecordRoute,
} from '../support/events';
import { forSlice, sliceBuilt } from '../support/slices';

test.skip(!slicesBuilt('08'), runsWhen('08'));

let fixture: Fixture | null = null;

test.beforeEach(async ({ request }) => {
  fixture = await createFixture(request, tenantA, undefined, {canRead: true, canCreate: true, canEdit: true, canDelete: true});
});

test.afterEach(async ({ request }) => {
  if (fixture !== null) {
    await deleteFixture(request, tenantA, fixture);
    fixture = null;
  }
});

function fx(): Fixture {
  if (fixture === null) {
    throw new Error('fixture not created');
  }
  return fixture;
}

function idOf(result: ApiResult): string | null {
  return result.status === 201 ? resourceOf(result).id : null;
}

interface Audit {
  readonly missing: string[];
  readonly duplicated: string[];
  readonly phantom: string[];
  readonly duplicateEventIds: string[];
  readonly badMsgIds: number;
}

/**
 * Compares the CREATED events with the records that exist (plus the ones the case deleted on
 * purpose, which have a CREATED event too).
 */
/** Writers in flight at once: under a tenant's `tenancy.request-concurrency` (10 by default). */
const CONCURRENCY = 8;

function audit(messages: readonly Captured[], existing: ReadonlySet<string>, deletedOnPurpose: ReadonlySet<string>): Audit {
  const createdCounts = new Map<string, number>();
  for (const message of messages) {
    if (changeTypeOf(message) === 'CREATED') {
      const id = String(payloadOf(message).recordId);
      createdCounts.set(id, (createdCounts.get(id) ?? 0) + 1);
    }
  }
  const shouldHave = new Set([...existing, ...deletedOnPurpose].map(storedEventId));
  const missing = [...shouldHave].filter((id) => !createdCounts.has(id));
  const duplicated = [...createdCounts].filter(([, count]) => count > 1).map(([id]) => id);
  const phantom = [...createdCounts.keys()].filter((id) => !shouldHave.has(id));
  const seen = new Set<string>();
  const duplicateEventIds: string[] = [];
  for (const message of messages) {
    const eventId = String(message.body.eventId);
    if (seen.has(eventId)) {
      duplicateEventIds.push(eventId);
    }
    seen.add(eventId);
  }
  const badMsgIds = messages.filter((message) => header(message, 'Nats-Msg-Id') !== message.body.eventId).length;
  return { missing, duplicated, phantom, duplicateEventIds, badMsgIds };
}

function expectClean(result: Audit): void {
  expect(result.missing, 'records without a CREATED event (lost events)').toEqual([]);
  expect(result.duplicated, 'records with more than one CREATED event').toEqual([]);
  expect(result.phantom, 'CREATED events for records that do not exist (phantom events)').toEqual([]);
  expect(result.duplicateEventIds, 'eventIds stored twice (duplicate events)').toEqual([]);
  expect(result.badMsgIds, 'messages whose Nats-Msg-Id is not the eventId').toBe(0);
}

function note(label: string, value: unknown): void {
  test.info().annotations.push({ type: label, description: JSON.stringify(value) });
}

test('every committed write publishes exactly one event', async ({ request }) => {
  test.setTimeout(10 * 60_000);
  const start = await nextSeq(RECORDS_STREAM);

  const creates = await pool(range(LOAD_RECORDS), CONCURRENCY, (index) =>
    createRecord(request, tenantA, fx(), { name: `load ${index}`, note: 'v0', code: `c${index}` }),
  );
  const createdIds = creates.map(idOf).filter((id): id is string => id !== null);
  note('create statuses', creates.map((result) => result.status).filter((status) => status !== 201));
  expect(createdIds.length, 'steady state: every create commits').toBe(LOAD_RECORDS);

  const refused = await pool(range(10), CONCURRENCY, () => createRecord(request, tenantA, fx(), { name: 'refused' }));
  refused.forEach((result) => expect(result.status).toBe(400));

  const updatedIds = createdIds.slice(0, 20);
  await pool(updatedIds, CONCURRENCY, async (id) => {
    for (let round = 1; round <= 3; round += 1) {
      const result = await updateRecord(request, tenantA, fx(), id, { note: `v${round}` });
      expect(result.status, JSON.stringify(result.body)).toBe(200);
    }
  });
  const deletedIds = createdIds.slice(20, 30);
  await pool(deletedIds, CONCURRENCY, async (id) => {
    expect((await deleteRecord(request, tenantA, fx(), id)).status).toBe(204);
  });

  const expectedCount = createdIds.length + updatedIds.length * 3 + deletedIds.length;
  const messages = await collect(RECORDS_STREAM, recordFilter(fx().name), start, { expected: expectedCount });
  expect(messages.length, 'one message per committed write, none for the refused ones').toBe(expectedCount);

  const existing = await allRecordIds(request, tenantA, fx());
  expect(existing.size).toBe(createdIds.length - deletedIds.length);
  expectClean(audit(messages, existing, new Set(deletedIds)));

  // Each record's events, in stream order, match its writes in order.
  const updated = new Set(updatedIds);
  const deleted = new Set(deletedIds);
  for (const id of createdIds) {
    const own = eventsFor(messages, id);
    const want = ['CREATED', ...(updated.has(id) ? ['UPDATED', 'UPDATED', 'UPDATED'] : []), ...(deleted.has(id) ? ['DELETED'] : [])];
    expect(own.map(changeTypeOf), `events of ${id}`).toEqual(want);
    if (updated.has(id)) {
      expect(own.slice(1).map((message) => dataOf(message, 'data').note)).toEqual(['v1', 'v2', 'v3']);
    }
  }
});

test.describe('fault cases', () => {
  test('no event is lost or invented when a writer is killed', async ({ request }) => {
    test.skip(KILL_CMD === null || RECOVER_CMD === null, 'needs KILL_CMD and RECOVER_CMD');
    test.setTimeout(20 * 60_000);
    const start = await nextSeq(RECORDS_STREAM);
    const total = LOAD_RECORDS * 2;
    const fault: { kill: Promise<void> | null } = { kill: null };

    const outcomes = await pool(range(total), CONCURRENCY, async (index) => {
      if (fault.kill === null && index >= total / 2) {
        fault.kill = run(KILL_CMD!);
      }
      return createRecord(request, tenantA, fx(), { name: `kill ${index}`, note: 'v0', code: `k${index}` });
    });
    if (fault.kill !== null) {
      await fault.kill;
    }
    await run(RECOVER_CMD!);
    await waitForRecordRoute(request, tenantA, fx().name, RECOVER_TIMEOUT_MS);

    const acknowledged = outcomes.map(idOf).filter((id): id is string => id !== null);
    note('outcomes', {
      acknowledged: acknowledged.length,
      ambiguous: outcomes.filter((result) => result.status === 0 || result.status >= 500).length,
    });
    const existing = await allRecordIds(request, tenantA, fx());
    acknowledged.forEach((id) => expect(existing.has(id), `acknowledged create ${id} exists`).toBe(true));

    const messages = await collect(RECORDS_STREAM, recordFilter(fx().name), start, {
      expected: existing.size,
      timeoutMs: EVENT_TIMEOUT_MS * 3,
    });
    expectClean(audit(messages, existing, new Set()));
  });

  test('writes during a NATS outage keep their events', async ({ request }) => {
    test.skip(NATS_KILL_CMD === null || NATS_RECOVER_CMD === null, 'needs NATS_KILL_CMD and NATS_RECOVER_CMD');
    test.setTimeout(20 * 60_000);
    const failClosed = sliceBuilt('p2/14');
    test.info().annotations.push({ type: 'deliberate-change', description: failClosed
      ? 'P2/14: observed config loss refuses ordinary HTTP writes; refused writes emit no event. Production queued-event durability is also covered by the P2/14 relay-lock/outage fixture.'
      : 'P1 historical contract: tenant writes continue during a NATS outage and publish after recovery.' });
    const start = await nextSeq(RECORDS_STREAM);

    const before = await pool(range(50), CONCURRENCY, (index) =>
      createRecord(request, tenantA, fx(), { name: `before ${index}`, note: 'v0', code: `b${index}` }),
    );
    const beforeIds = before.map(idOf).filter((id): id is string => id !== null);
    expect(beforeIds).toHaveLength(50);

    await run(NATS_KILL_CMD!);
    await sleep(2000);
    const during = await pool(range(50), CONCURRENCY, (index) =>
      createRecord(request, tenantA, fx(), { name: `during ${index}`, note: 'v0', code: `d${index}` }),
    );
    const updatedIds = beforeIds.slice(0, 10);
    const updates = await pool(updatedIds, CONCURRENCY, async (id) => {
      const first = await updateRecord(request, tenantA, fx(), id, { note: 'o1' });
      const second = await updateRecord(request, tenantA, fx(), id, { note: 'o2' });
      return [first.status, second.status];
    });
    await run(NATS_RECOVER_CMD!);
    await waitForNats(RECORDS_STREAM, RECOVER_TIMEOUT_MS);
    if (failClosed) await waitForRecordRoute(request, tenantA, fx().name, RECOVER_TIMEOUT_MS);

    if (failClosed) {
      for (const result of during) expect([403, 503], 'P2/14 must refuse each create after observed loss').toContain(result.status);
      for (const status of updates.flat()) expect([403, 503], 'P2/14 must refuse each update after observed loss').toContain(status);
    } else {
      expect(during.map((result) => result.status), 'writes succeed while NATS is down (spec C3)').toEqual(during.map(() => 201));
      expect(updates.flat(), 'updates succeed while NATS is down (spec C3)').toEqual(updates.flat().map(() => 200));
    }

    const after = await pool(range(50), CONCURRENCY, (index) =>
      createRecord(request, tenantA, fx(), { name: `after ${index}`, note: 'v0', code: `a${index}` }),
    );
    expect(after.filter((result) => result.status === 201)).toHaveLength(50);

    const existing = await allRecordIds(request, tenantA, fx());
    expect(existing.size).toBe(failClosed ? 100 : 150);
    const messages = await collect(RECORDS_STREAM, recordFilter(fx().name), start, {
      expected: existing.size + (failClosed ? 0 : updatedIds.length * 2),
      timeoutMs: EVENT_TIMEOUT_MS * 3,
    });
    expectClean(audit(messages, existing, new Set()));
    for (const id of updatedIds) {
      const own = eventsFor(messages, id);
      expect(own.map(changeTypeOf), `events of ${id}, in committed write order (spec C3, P2/14)`).toEqual(failClosed ? ['CREATED'] : ['CREATED', 'UPDATED', 'UPDATED']);
      expect(own.slice(1).map((message) => dataOf(message, 'data').note)).toEqual(failClosed ? [] : ['o1', 'o2']);
    }
  });
});

// Maps to no rule of this slice: the search assertion of the lost-event check (spec Q18), from
// slice p2/32 (search). The flow assertion ("a flow still sees the change") is added here by the
// Phase 3 flow slice.
test('the search index sees every committed create', forSlice('p2/32'), async ({ request }) => {
  test.skip(!SEARCH_CHECK, 'needs SEARCH_CHECK=1');
  test.setTimeout(5 * 60_000);
  await makeSearchable(request, tenantA, fx(), 'name');
  const token = searchToken();
  const results = await pool(range(30), CONCURRENCY, (index) =>
    createRecord(request, tenantA, fx(), { name: `${token} item${index}`, note: 'v0', code: `s${index}` }),
  );
  const ids = results.map(idOf).filter((id): id is string => id !== null);
  expect(ids).toHaveLength(30);

  const deadline = Date.now() + EVENT_TIMEOUT_MS;
  let missing = ids;
  while (Date.now() < deadline && missing.length > 0) {
    const search = await call(request, tenantA, 'GET', `/api/_search?filter[text]=${encodeURIComponent(token)}&page[size]=100`);
    expect(search.status, JSON.stringify(search.body).slice(0, 1000)).toBe(200);
    const hits = Array.isArray(search.body.data) ? search.body.data.filter(isRecord).map((hit) => String(hit.id)) : [];
    missing = ids.filter((id) => !hits.includes(id));
    if (missing.length > 0) {
      await sleep(1000);
    }
  }
  expect(missing, 'committed creates the search index never saw').toEqual([]);
});
