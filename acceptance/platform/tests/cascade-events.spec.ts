/**
 * P1.08 — cascades publish events (spec C22, Q12; decides spec 07 Q12).
 *
 * Kelta Next suite, Kelta Next only. Status: not yet run (runs when 05 / 07 / 08 land). Next to
 * P1.05's `record-events.spec.ts`, with its support (../support/events.ts: HTTP through
 * API_BASE_URL, JetStream through NATS_URL).
 *
 * Deleting a record publishes `record.deleted` for every record a MASTER_DETAIL cascade deletes
 * with it (recursively, once each), and clears LOOKUP references to it through the engine: each
 * referencing record gets a new `updatedAt` and a `record.updated` event. Today the database
 * cascades silently. (review 2026-11-01, finding 10) LOOKUP references to a cascaded child are
 * cleared the same way. A cascaded `record.deleted` carries the deleted record as `data` and a
 * null `previousData` (spec 05 R7, finding 11). The cascade limit (`409 CASCADE_TOO_LARGE`) is
 * a kn-core integration test: a black-box case would need more than 10000 records.
 */
import { withCollectionPrefix } from '../../support/wire';
import { grantOwnedRecordAccess, releaseOwnedRecordAccess } from '../../support/owned-record-access';
import { sliceBuilt } from '../support/slices';
import { expect, test, type APIRequestContext } from '@playwright/test';
import {
  call,
  changeTypeOf,
  collect,
  dataOf,
  eventsFor,
  fixtureSettle,
  isRecord,
  payloadOf,
  READY_TIMEOUT_MS,
  RECORDS_STREAM,
  recordFilter,
  relatedId,
  resourceOf,
  runsWhen,
  seqAfter,
  storedEventId,
  slicesBuilt,
  tenantA,
  uniqueName,
  waitForRecordRoute,
  type Captured,
} from '../support/events';

test.skip(!slicesBuilt('05', '07', '08'), runsWhen('05', '07', '08'));

interface Made {
  readonly id: string;
  readonly name: string;
  /** Reference field name to its target collection's name. */
  readonly references: Readonly<Record<string, string>>;
  recordAccessGrant?: string;
}

interface FieldSpec {
  readonly name: string;
  readonly type: string;
  /** The target collection's id, for LOOKUP and MASTER_DETAIL. */
  readonly target?: string;
}

const made: Made[] = [];

test.afterEach(async ({ request }) => {
  // Children first: a referenced collection cannot be deleted (spec 07 C13).
  for (const collection of made.reverse()) {
    try {
      if (collection.recordAccessGrant !== undefined) await releaseOwnedRecordAccess(
        (method, path, body) => call(request, tenantA, method, path, body), fixtureSettle, collection.recordAccessGrant,
      );
    } finally {
      await call(request, tenantA, 'DELETE', `/api/collections/${collection.id}?confirmDestructive=true`);
    }
  }
  made.length = 0;
});

/** A user collection with `fields` (POST /api/collections, then POST /api/fields). */
async function makeCollection(request: APIRequestContext, name: string, fields: readonly FieldSpec[], canDelete = false): Promise<Made> {
  const created = await withCollectionPrefix(name, (idPrefix) => call(request, tenantA, 'POST', '/api/collections', {
    data: { type: 'collections', attributes: { name, displayName: `Acc ${name}`, idPrefix } },
  }));
  expect(created.status, JSON.stringify(created.body)).toBe(201);
  const references: Record<string, string> = {};
  for (const field of fields) {
    const target = made.find((other) => other.id === field.target);
    if (target !== undefined) references[field.name] = target.name;
  }
  const collection: Made = { id: resourceOf(created).id, name, references };
  made.push(collection);
  collection.recordAccessGrant = await grantOwnedRecordAccess(
    (method, path, body) => call(request, tenantA, method, path, body), fixtureSettle,
    sliceBuilt('p2/14'), collection, { canRead: true, canCreate: true, canDelete },
  );
  for (const field of fields) {
    // collectionId and referenceCollectionId are relationships (spec p2/40 D6).
    const relationships: Record<string, unknown> = { collectionId: { data: { type: 'collections', id: collection.id } } };
    if (field.target !== undefined) {
      relationships.referenceCollectionId = { data: { type: 'collections', id: field.target } };
    }
    const data: Record<string, unknown> = {
      type: 'fields',
      attributes: { name: field.name, displayName: field.name, fieldType: field.type },
      relationships,
    };
    const added = await call(request, tenantA, 'POST', '/api/fields', { data });
    expect(added.status, `${field.name}: ${JSON.stringify(added.body)}`).toBe(201);
  }
  await waitForRecordRoute(request, tenantA, name, READY_TIMEOUT_MS);
  return collection;
}

/** POSTs a record; its reference fields go in `relationships` (spec p2/40 D6). */
async function create(request: APIRequestContext, collection: Made, values: Record<string, unknown>): Promise<string> {
  const attributes: Record<string, unknown> = {};
  const relationships: Record<string, unknown> = {};
  for (const [name, value] of Object.entries(values)) {
    const target = collection.references[name];
    if (target === undefined) attributes[name] = value;
    else relationships[name] = { data: value === null ? null : { type: target, id: String(value) } };
  }
  const data = { type: collection.name, attributes, ...(Object.keys(relationships).length > 0 ? { relationships } : {}) };
  const reply = await call(request, tenantA, 'POST', `/api/${collection.name}`, { data });
  expect(reply.status, JSON.stringify(reply.body)).toBe(201);
  return resourceOf(reply).id;
}

/** The events of `collection` from `startSeq`, once `expected` arrived and nothing more came. */
function eventsOf(collection: Made, startSeq: number, expected: number): Promise<Captured[]> {
  return collect(RECORDS_STREAM, recordFilter(collection.name), startSeq, { expected });
}

test('a parent delete publishes one event per cascaded child', async ({ request }) => {
  const prefix = uniqueName('acc_p108e');
  const parents = await makeCollection(request, `${prefix}_parents`, [{ name: 'label', type: 'STRING' }], true);
  const children = await makeCollection(request, `${prefix}_children`, [
    { name: 'parent', type: 'MASTER_DETAIL', target: parents.id },
    { name: 'label', type: 'STRING' },
  ]);
  const grandchildren = await makeCollection(request, `${prefix}_grandchildren`, [
    { name: 'child', type: 'MASTER_DETAIL', target: children.id },
    { name: 'label', type: 'STRING' },
  ]);

  const doomed = await create(request, parents, { label: 'doomed' });
  const kept = await create(request, parents, { label: 'kept' });
  const c1 = await create(request, children, { parent: doomed, label: 'c1' });
  const c2 = await create(request, children, { parent: doomed, label: 'c2' });
  const c3 = await create(request, children, { parent: kept, label: 'c3' });
  const g1 = await create(request, grandchildren, { child: c1, label: 'g1' });
  // The outbox publishes in commit order: once g1's event is out, every setup event is.
  const start = await seqAfter(RECORDS_STREAM, recordFilter(grandchildren.name), 1, g1);

  const deleted = await call(request, tenantA, 'DELETE', `/api/${parents.name}/${doomed}`);
  expect(deleted.status, JSON.stringify(deleted.body)).toBe(204);

  const parentEvents = await eventsOf(parents, start, 1);
  const childEvents = await eventsOf(children, start, 2);
  const grandchildEvents = await eventsOf(grandchildren, start, 1);

  expect(parentEvents.map(changeTypeOf)).toEqual(['DELETED']);
  expect(payloadOf(parentEvents[0]).recordId).toBe(storedEventId(doomed));

  // One record.deleted per cascaded record, each once; c3 (another parent's) has none.
  expect(childEvents.map(changeTypeOf)).toEqual(['DELETED', 'DELETED']);
  for (const [id, label] of [[c1, 'c1'], [c2, 'c2']] as const) {
    const events = eventsFor(childEvents, id);
    expect(events, `events of ${label}`).toHaveLength(1);
    expect(events[0].body.eventType).toBe('record.deleted');
    // Spec 05 R7 (review 2026-11-01, finding 11): `data` is the deleted record.
    expect(dataOf(events[0], 'data').label).toBe(label);
    expect(payloadOf(events[0]).previousData).toBeNull();
  }
  expect(eventsFor(childEvents, c3)).toHaveLength(0);

  expect(grandchildEvents.map(changeTypeOf)).toEqual(['DELETED']);
  expect(payloadOf(grandchildEvents[0]).recordId).toBe(storedEventId(g1));

  // The rows are gone with their events; the other parent's child stays.
  expect((await call(request, tenantA, 'GET', `/api/${children.name}/${c1}`)).status).toBe(404);
  expect((await call(request, tenantA, 'GET', `/api/${grandchildren.name}/${g1}`)).status).toBe(404);
  expect((await call(request, tenantA, 'GET', `/api/${children.name}/${c3}`)).status).toBe(200);
});

test('a cleared lookup publishes record.updated', async ({ request }) => {
  const prefix = uniqueName('acc_p108e');
  const targets = await makeCollection(request, `${prefix}_targets`, [{ name: 'label', type: 'STRING' }], true);
  const refs = await makeCollection(request, `${prefix}_refs`, [
    { name: 'target', type: 'LOOKUP', target: targets.id },
    { name: 'label', type: 'STRING' },
  ]);

  const doomed = await create(request, targets, { label: 'doomed' });
  const r1 = await create(request, refs, { target: doomed, label: 'r1' });
  const r2 = await create(request, refs, { target: doomed, label: 'r2' });
  const r3 = await create(request, refs, { target: null, label: 'r3' });
  const start = await seqAfter(RECORDS_STREAM, recordFilter(refs.name), 1, r3);

  const before = await call(request, tenantA, 'GET', `/api/${refs.name}/${r1}`);
  expect(before.status).toBe(200);
  const updatedBefore = String(resourceOf(before).attributes.updatedAt);

  const deleted = await call(request, tenantA, 'DELETE', `/api/${targets.name}/${doomed}`);
  expect(deleted.status, JSON.stringify(deleted.body)).toBe(204);

  const targetEvents = await eventsOf(targets, start, 1);
  expect(targetEvents.map(changeTypeOf)).toEqual(['DELETED']);

  const refEvents = await eventsOf(refs, start, 2);
  expect(refEvents.map(changeTypeOf)).toEqual(['UPDATED', 'UPDATED']);
  for (const id of [r1, r2]) {
    const events = eventsFor(refEvents, id);
    expect(events, `events of ${id}`).toHaveLength(1);
    expect(events[0].body.eventType).toBe('record.updated');
    expect(dataOf(events[0], 'data').target ?? null).toBeNull();
    expect(dataOf(events[0], 'previousData').target).toBe(storedEventId(doomed));
    const changed = payloadOf(events[0]).changedFields;
    if (Array.isArray(changed)) {
      expect(changed).toContain('target');
    }
  }
  // r3 referenced nothing: no event.
  expect(eventsFor(refEvents, r3)).toHaveLength(0);

  // The clear went through the engine: the reference is null and updatedAt moved.
  const after = await call(request, tenantA, 'GET', `/api/${refs.name}/${r1}`);
  expect(after.status).toBe(200);
  const cleared = resourceOf(after);
  expect(relatedId(cleared, 'target')).toBeNull();
  expect(String(cleared.attributes.updatedAt)).not.toBe(updatedBefore);
  expect(isRecord(after.body.data) ? after.body.data.id : undefined).toBe(r1);
});

test('a lookup to a cascaded child is cleared with an event', async ({ request }) => {
  // C22, Q12 (review 2026-11-01, finding 10): a LOOKUP to a record the cascade deletes is
  // cleared through the engine like a LOOKUP to the deleted record itself.
  const prefix = uniqueName('acc_p108e');
  const parents = await makeCollection(request, `${prefix}_parents`, [{ name: 'label', type: 'STRING' }], true);
  const children = await makeCollection(request, `${prefix}_children`, [
    { name: 'parent', type: 'MASTER_DETAIL', target: parents.id },
    { name: 'label', type: 'STRING' },
  ]);
  const refs = await makeCollection(request, `${prefix}_refs`, [
    { name: 'target', type: 'LOOKUP', target: children.id },
    { name: 'label', type: 'STRING' },
  ]);

  const doomed = await create(request, parents, { label: 'doomed' });
  const kept = await create(request, parents, { label: 'kept' });
  const c1 = await create(request, children, { parent: doomed, label: 'c1' });
  const c2 = await create(request, children, { parent: kept, label: 'c2' });
  const r1 = await create(request, refs, { target: c1, label: 'r1' });
  const r2 = await create(request, refs, { target: c2, label: 'r2' });
  const start = await seqAfter(RECORDS_STREAM, recordFilter(refs.name), 1, r2);

  const deleted = await call(request, tenantA, 'DELETE', `/api/${parents.name}/${doomed}`);
  expect(deleted.status, JSON.stringify(deleted.body)).toBe(204);

  const childEvents = await eventsOf(children, start, 1);
  expect(childEvents.map(changeTypeOf)).toEqual(['DELETED']);
  expect(payloadOf(childEvents[0]).recordId).toBe(storedEventId(c1));

  // r1 pointed at the cascaded child: cleared, with one record.updated. r2 points at a kept
  // child: no event.
  const refEvents = await eventsOf(refs, start, 1);
  expect(refEvents.map(changeTypeOf)).toEqual(['UPDATED']);
  const events = eventsFor(refEvents, r1);
  expect(events, 'events of r1').toHaveLength(1);
  expect(events[0].body.eventType).toBe('record.updated');
  expect(dataOf(events[0], 'data').target ?? null).toBeNull();
  expect(dataOf(events[0], 'previousData').target).toBe(storedEventId(c1));
  expect(eventsFor(refEvents, r2)).toHaveLength(0);

  const after = await call(request, tenantA, 'GET', `/api/${refs.name}/${r1}`);
  expect(after.status).toBe(200);
  expect(relatedId(resourceOf(after), 'target')).toBeNull();
  const untouched = await call(request, tenantA, 'GET', `/api/${refs.name}/${r2}`);
  expect(relatedId(resourceOf(untouched), 'target')).toBe(c2);
});
