/**
 * P1.05 — the config broadcast as it appears on KN_CONFIG (new stack only)
 * (spec: kn-dev/specs/p1/05-outbox-events.md, C16, C2, C9; spec 03 `ConfigChanged` contract).
 *
 * Status: not yet run.
 *
 * Today's stack has no KN_CONFIG stream, so with SHOW_TODAY=1 every case fails at the first
 * read. The payload keys follow this spec's Q20 recommendation (the envelope carries eventId,
 * tenantId, userId, correlationId and timestamp); if Q20 is decided the other way, update
 * CONFIG_PAYLOAD_KEYS. Environment: see support.ts.
 */
import { expect, test } from '@playwright/test';
import {
  type Captured,
  KN_CONFIG_STREAM,
  RUN_KN_ONLY,
  UUID_V7,
  call,
  collect,
  header,
  isRecord,
  nextSeq,
  ownTenantId,
  payloadOf,
  resourceOf,
  tenantA,
  uniqueName,
} from './support';

test.skip(!RUN_KN_ONLY, 'new-stack only (spec C16); SHOW_TODAY=1 shows today');

/** Keys a `ConfigChanged` payload may carry (spec §1 ConfigChanged transport contract, Q20). */
const CONFIG_PAYLOAD_KEYS = ['collection', 'recordId', 'change', 'version', 'changedFields', 'parents'];

let tenantId = '';
const cleanup: string[] = [];

test.beforeAll(async ({ request }) => {
  tenantId = await ownTenantId(request, tenantA);
});

test.afterAll(async ({ request }) => {
  for (const id of cleanup) {
    await call(request, tenantA, 'DELETE', `/api/collections/${id}`);
  }
});

function configSubject(collection: string): string {
  return `kn.config.${collection}.changed.${tenantId}`;
}

function expectConfigEvent(message: Captured, collection: string): Record<string, unknown> {
  expect(message.subject).toBe(configSubject(collection));
  expect(message.body.eventType).toBe('kn.config.changed');
  expect(message.body.tenantId).toBe(tenantId);
  expect(String(message.body.eventId)).toMatch(UUID_V7);
  expect(header(message, 'Nats-Msg-Id')).toBe(message.body.eventId);
  expect(header(message, 'X-Tenant-Id')).toBe(tenantId);
  expect(header(message, 'Kelta-Outbox-Seq') ?? '').toMatch(/^\d+$/);
  const payload = payloadOf(message);
  Object.keys(payload).forEach((key) => expect(CONFIG_PAYLOAD_KEYS, `payload key ${key}`).toContain(key));
  expect(payload.collection).toBe(collection);
  return payload;
}

async function createCollection(request: Parameters<typeof call>[0], name: string): Promise<string> {
  const created = await call(request, tenantA, 'POST', '/api/collections', {
    data: { type: 'collections', attributes: { name, displayName: `Acc ${name}`, active: true } },
  });
  expect(created.status, JSON.stringify(created.body)).toBe(201);
  const id = resourceOf(created).id;
  cleanup.push(id);
  return id;
}

test('creating a collection publishes one kn.config event with ids only', async ({ request }) => {
  const start = await nextSeq(KN_CONFIG_STREAM);
  const name = uniqueName('acc_p105_cfg');
  const id = await createCollection(request, name);

  const messages = (await collect(KN_CONFIG_STREAM, configSubject('collections'), start, { expected: 1 })).filter(
    (message) => isRecord(message.body.payload) && message.body.payload.recordId === id,
  );
  expect(messages, 'exactly one event for the new collection').toHaveLength(1);
  const payload = expectConfigEvent(messages[0], 'collections');
  expect(payload.change).toBe('created');
  expect(JSON.stringify(messages[0].body), 'ids only: the collection name is not in the event').not.toContain(name);
});

test('adding a field publishes one kn.config event naming its collection', async ({ request }) => {
  const collectionId = await createCollection(request, uniqueName('acc_p105_cfg'));
  const start = await nextSeq(KN_CONFIG_STREAM);
  const fieldName = `f_${Math.random().toString(36).slice(2, 10)}`;
  const added = await call(request, tenantA, 'POST', `/api/collections/${collectionId}/fields`, {
    data: { type: 'fields', attributes: { name: fieldName, displayName: 'Field', type: 'string' } },
  });
  expect(added.status, JSON.stringify(added.body)).toBe(201);
  const fieldId = resourceOf(added).id;

  const messages = (await collect(KN_CONFIG_STREAM, configSubject('fields'), start, { expected: 1 })).filter(
    (message) => isRecord(message.body.payload) && message.body.payload.recordId === fieldId,
  );
  expect(messages).toHaveLength(1);
  const payload = expectConfigEvent(messages[0], 'fields');
  expect(payload.change).toBe('created');
  expect(isRecord(payload.parents) ? payload.parents.collectionId : undefined).toBe(collectionId);
  expect(JSON.stringify(messages[0].body), 'ids only: the field name is not in the event').not.toContain(fieldName);
});

test('a refused config write publishes nothing', async ({ request }) => {
  const name = uniqueName('acc_p105_cfg');
  const id = await createCollection(request, name);
  const start = await nextSeq(KN_CONFIG_STREAM);

  const duplicate = await call(request, tenantA, 'POST', '/api/collections', {
    data: { type: 'collections', attributes: { name, displayName: 'Duplicate', active: true } },
  });
  expect(duplicate.status, JSON.stringify(duplicate.body)).toBeGreaterThanOrEqual(400);
  expect(duplicate.status).toBeLessThan(500);

  // Sentinel: an accepted update after the refused create.
  const renamed = await call(request, tenantA, 'PATCH', `/api/collections/${id}`, {
    data: { type: 'collections', id, attributes: { displayName: 'Renamed' } },
  });
  expect(renamed.status, JSON.stringify(renamed.body)).toBe(200);

  // Unfiltered on purpose: the refused create has no id to filter by, so tenant A must have no
  // other writer during the run (README.md).
  const messages = await collect(KN_CONFIG_STREAM, configSubject('collections'), start, { expected: 1 });
  const payloads = messages.map(payloadOf);
  expect(payloads.map((payload) => [payload.recordId, payload.change])).toEqual([[id, 'updated']]);
  expect(payloads[0].changedFields as unknown[]).toContain('displayName');
});
