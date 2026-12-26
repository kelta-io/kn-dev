/**
 * P1.05 — the config broadcast as it appears on KN_CONFIG
 * (spec: kn-dev/specs/p1/05-outbox-events.md, C16, with C2 and C9 for config events; spec 03
 * `ConfigChanged` contract).
 *
 * Status: not yet run (runs when 03 and 07 land). Kelta Next only (spec
 * Q32).
 *
 * Slice 05 transports `ConfigChanged`; slice 03 emits it and slice 07 serves the collection and
 * field writes these cases make, so the file runs when 03 and 07 land. Every write here is a
 * tenant admin's write to its own tenant's config rows, so every event is a tenant event on
 * `kn.config.<collection>.changed.<tenantId>`. Platform events (`kn.config.<resource>.changed`,
 * no tenant, spec C27) have no HTTP writer and are covered by kn-sdk-rust and kn-core tests.
 * Environment: see support/events.ts.
 */
import { withCollectionPrefix } from '../../support/wire';
import { expect, test } from '@playwright/test';
import {
  type Captured,
  CONFIG_STREAM,
  UUID_V7,
  call,
  collect,
  expectTenantEnvelope,
  isRecord,
  nextSeq,
  ownTenantId,
  payloadOf,
  resourceOf,
  runsWhen,
  seqAfter,
  slicesBuilt,
  sorted,
  tenantA,
  uniqueName,
} from '../support/events';

test.skip(!slicesBuilt('03', '07'), runsWhen('03', '07'));
test.describe.configure({ mode: 'serial' });

/** The `ConfigChanged` payload keys (spec Q20; spec 03 `ConfigChanged` contract). */
const CONFIG_PAYLOAD_KEYS = ['collection', 'recordId', 'change', 'version', 'changedFields', 'parents'];

let tenantId = '';
const cleanup: string[] = [];

test.beforeAll(async ({ request }) => {
  tenantId = await ownTenantId(request, tenantA);
});

test.afterAll(async ({ request }) => {
  for (const id of cleanup) {
    await call(request, tenantA, 'DELETE', `/api/collections/${id}?confirmDestructive=true`);
  }
});

function configSubject(collection: string): string {
  return `kn.config.${collection}.changed.${tenantId}`;
}

function expectConfigEvent(message: Captured, collection: string): Record<string, unknown> {
  expect(message.subject).toBe(configSubject(collection));
  expectTenantEnvelope(message, tenantId);
  expect(message.body.eventType).toBe('kn.config.changed');
  expect(String(message.body.eventId)).toMatch(UUID_V7);
  const payload = payloadOf(message);
  expect(sorted(Object.keys(payload)), 'ids only: the payload repeats no envelope field').toEqual(sorted(CONFIG_PAYLOAD_KEYS));
  expect(payload.collection).toBe(collection);
  expect(Array.isArray(payload.changedFields), 'changedFields is a list').toBe(true);
  expect(isRecord(payload.parents), 'parents is an object').toBe(true);
  return payload;
}

/** The events whose payload names `recordId`. */
function eventsOf(messages: readonly Captured[], recordId: string): Captured[] {
  return messages.filter((message) => isRecord(message.body.payload) && message.body.payload.recordId === recordId);
}

async function createCollection(request: Parameters<typeof call>[0], name: string): Promise<string> {
  const created = await withCollectionPrefix(name, (idPrefix) => call(request, tenantA, 'POST', '/api/collections', {
    data: { type: 'collections', attributes: { name, displayName: `Acc ${name}`, idPrefix, active: true } },
  }));
  expect(created.status, JSON.stringify(created.body)).toBe(201);
  const id = resourceOf(created).id;
  cleanup.push(id);
  return id;
}

test('creating a collection publishes one kn.config event with ids only', async ({ request }) => {
  const start = await nextSeq(CONFIG_STREAM);
  const name = uniqueName('acc_p105_cfg');
  const id = await createCollection(request, name);

  const messages = eventsOf(await collect(CONFIG_STREAM, configSubject('collections'), start, { expected: 1 }), id);
  expect(messages, 'exactly one event for the new collection').toHaveLength(1);
  const payload = expectConfigEvent(messages[0], 'collections');
  expect(payload.change).toBe('created');
  expect(typeof payload.version, 'a config write adds a metadata version').toBe('number');
  expect(JSON.stringify(messages[0].body), 'ids only: the collection name is not in the event').not.toContain(name);
});

test('adding a field publishes one kn.config event naming its collection', async ({ request }) => {
  const collectionId = await createCollection(request, uniqueName('acc_p105_cfg'));
  const start = await nextSeq(CONFIG_STREAM);
  const fieldName = `f_${Math.random().toString(36).slice(2, 10)}`;
  // Spec p1/07 Q13: fields are written at /api/fields with collectionId, a relationship (spec
  // p2/40 D6).
  const added = await call(request, tenantA, 'POST', '/api/fields', {
    data: {
      type: 'fields',
      attributes: { name: fieldName, displayName: 'Field', fieldType: 'string' },
      relationships: { collectionId: { data: { type: 'collections', id: collectionId } } },
    },
  });
  expect(added.status, JSON.stringify(added.body)).toBe(201);
  const fieldId = resourceOf(added).id;

  const messages = eventsOf(await collect(CONFIG_STREAM, configSubject('fields'), start, { expected: 1 }), fieldId);
  expect(messages).toHaveLength(1);
  const payload = expectConfigEvent(messages[0], 'fields');
  expect(payload.change).toBe('created');
  expect((payload.parents as Record<string, unknown>).collectionId, 'parents names the field collection').toBe(collectionId);
  expect(JSON.stringify(messages[0].body), 'ids only: the field name is not in the event').not.toContain(fieldName);
});

test('a refused config write publishes nothing', async ({ request }) => {
  const name = uniqueName('acc_p105_cfg');
  const before = await nextSeq(CONFIG_STREAM);
  const id = await createCollection(request, name);
  // The outbox may publish the setup create's event after the HTTP response; start after it.
  const start = await seqAfter(CONFIG_STREAM, configSubject('collections'), before, id);
  // Events of collections the earlier cases created may still arrive; they are not this case's.
  const earlier = new Set(cleanup.filter((other) => other !== id));

  const duplicate = await withCollectionPrefix(`${name}_duplicate`, (idPrefix) => call(request, tenantA, 'POST', '/api/collections', {
    data: { type: 'collections', attributes: { name, displayName: 'Duplicate', idPrefix, active: true } },
  }));
  expect(duplicate.status, JSON.stringify(duplicate.body)).toBeGreaterThanOrEqual(400);
  expect(duplicate.status).toBeLessThan(500);
  expect(duplicate.body.errors).toEqual(expect.arrayContaining([expect.objectContaining({
    source: { pointer: '/data/attributes/name' },
    code: expect.stringMatching(/^(unique|UNIQUE_VIOLATION)$/),
  })]));

  // Sentinel: an accepted update after the refused create.
  const renamed = await call(request, tenantA, 'PATCH', `/api/collections/${id}`, {
    data: { type: 'collections', id, attributes: { displayName: 'Renamed' } },
  });
  expect(renamed.status, JSON.stringify(renamed.body)).toBe(200);

  // Not filtered by id: the refused create has none, so tenant A must have no other writer during
  // the run (README.md). Read until the sentinel's event, then SETTLE_MS more.
  const read = await collect(CONFIG_STREAM, configSubject('collections'), start, {
    stopWhen: (out) => eventsOf(out, id).length > 0,
  });
  const messages = read.filter((message) => !earlier.has(String(payloadOf(message).recordId)));
  const payloads = messages.map(payloadOf);
  expect(payloads.map((payload) => [payload.recordId, payload.change])).toEqual([[id, 'updated']]);
  expect(payloads[0].changedFields as unknown[]).toContain('displayName');
});
