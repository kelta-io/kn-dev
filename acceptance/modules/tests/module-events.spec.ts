/**
 * P4.05 events to and from modules: subscriptions, deliveries, dead letters and published events
 * (kn-dev specs/p4/05-module-events.md §6).
 *
 * Kelta Next only. Every case installs a fixture module by URL, so it also needs slices p4/01–04.
 * A case serves `events/<key>` in its install's space and checks what the fixture received: each
 * delivery signed (support/module-call.ts, M1–M12).
 *
 * Status (2026-11-12): written with the spec, not yet run; every case skips until slice p4/05 is
 * built. The isolation case needs `TENANT_B_*`, the member case `MEMBER_TOKEN`.
 *
 * The retry cases wait for the first step of the default `modules.events.backoff-seconds` (5 s).
 * Tokens are never printed: a principal token is used only as a client's bearer.
 */
import { storedId, wire } from '../../support/wire';
import { randomUUID } from 'node:crypto';

import type { APIRequestContext } from '@playwright/test';

import { admin, call, expectError, isRecord, member, need, resourceOf, resourcesOf, show, sleep, tenantB, update, type Client } from '../support/api';
import {
  DEAD_LETTERS,
  RECORD_EVENTS,
  SETTLE_MS,
  awaitDeadLetters,
  awaitDeliveries,
  awaitRuns,
  createEventFlow,
  createLabelled,
  deadLettersOf,
  deliveriesLabelled,
  deliveriesOf,
  discardDeadLetter,
  eventName,
  eventOf,
  eventTypeRow,
  installEvents,
  label,
  namedCollection,
  publishEvent,
  publishEvents,
  replayDeadLetter,
  runsOf,
  triggerEventOf,
  type EventsSpec,
} from '../support/events';
import {
  awaitInstall,
  awaitNotice,
  baseUrlOf,
  blockersOf,
  dropVersionQuietly,
  planOf,
  section,
  setInstallEnabled,
  storeVersion,
  uninstallModule,
  type Finding,
  type FixtureInstall,
  type PlanRequest,
} from '../support/installs';
import { answer, bodyOf, deleteFlow } from '../support/invocation';
import { moduleIssuer, principalTokenOf, readJwks, verifyCall } from '../support/module-call';
import type { FixtureSpace, ModuleFixture, RecordedRequest } from '../support/module-fixture.mjs';
import { moduleId } from '../support/modules';
import { dropScratch, principalClient, scratchCollection, type Scratch } from '../support/principals';
import { forSlice } from '../support/slices';
import { expect, test } from '../support/test';

const ACCEPT = answer({});

/** M1–M12 on one call the fixture received; returns its claims. */
async function claimsOf(request: APIRequestContext, fixture: ModuleFixture, space: FixtureSpace, received: RecordedRequest): Promise<Record<string, unknown>> {
  const jwks = await readJwks(request);
  expect(jwks.status).toBe(200);
  const verdict = verifyCall(received, {
    issuer: moduleIssuer(),
    audience: baseUrlOf(space),
    origin: fixture.origin,
    keys: jwks.keys,
    now: Math.floor(received.at / 1000),
  });
  expect(verdict.ok, `${received.method} ${received.path}: ${JSON.stringify(verdict)}`).toBe(true);
  return verdict.ok ? verdict.claims : {};
}

function expectFinding(found: readonly Finding[], code: string, where: Partial<Finding> = {}): void {
  const match = found.find(
    (finding) =>
      finding.code === code &&
      (where.pointer === undefined || finding.pointer === where.pointer) &&
      (where.meta === undefined || Object.entries(where.meta).every(([key, value]) => finding.meta?.[key] === value)),
  );
  expect(match, `${code} ${JSON.stringify(where)} in ${JSON.stringify(found)}`).toBeDefined();
}

/** Stores the version `declared` describes and plans its install; the caller drops `versionId`. */
async function planned(request: APIRequestContext, fixture: ModuleFixture, declared: EventsSpec) {
  const versionId = await storeVersion(request, admin, publishEvents(fixture, declared));
  return { versionId, plan: await planOf(request, admin, { operation: 'install', versionId }) };
}

/** Installs a module subscribed to `eventTypes` of `scratch` under the key `changes`. */
async function subscribed(
  request: APIRequestContext,
  fixture: ModuleFixture,
  scratch: Scratch,
  more: Partial<EventsSpec> & { types?: readonly string[]; timeoutMs?: number } = {},
): Promise<{ install: FixtureInstall; space: FixtureSpace }> {
  const space = more.space ?? fixture.space('events');
  const { types, timeoutMs, ...rest } = more;
  const install = await installEvents(request, admin, fixture, {
    space,
    subscriptions: [
      {
        key: 'changes',
        eventTypes: types ?? RECORD_EVENTS,
        collections: [scratch.name],
        ...(timeoutMs === undefined ? {} : { timeoutMs }),
      },
    ],
    grants: [{ collection: scratch.name, actions: ['read'] }],
    ...rest,
  });
  return { install, space };
}

/** The principal of an install, from the token its `installed` notice carried. */
async function principalFor(space: FixtureSpace): Promise<Client> {
  const notice = await awaitNotice(space, (candidate) => candidate.event === 'installed');
  expect(notice.token, 'the installed notice carries Kn-Access-Token').not.toBeNull();
  return principalClient(admin.base, notice.token as string);
}

test.describe('P4.05 the plan', forSlice('p4/05'), () => {
  let scratch: Scratch | null = null;

  test.beforeAll(async ({ request }) => {
    scratch = await scratchCollection(request, admin);
  });

  test.afterAll(async ({ request }) => {
    await dropScratch(request, admin, scratch);
  });

  test('the plan lists subscriptions, and the module installs', async ({ request, moduleFixture }) => {
    const collection = (scratch as Scratch).name;
    const declared: EventsSpec = {
      space: moduleFixture.space('listed'),
      subscriptions: [{ key: 'changes', eventTypes: ['record.created', 'record.updated'], collections: [collection], timeoutMs: 5000 }],
      grants: [{ collection, actions: ['read'] }],
    };
    const { versionId, plan } = await planned(request, moduleFixture, declared);
    let install: FixtureInstall | null = null;
    try {
      expect(blockersOf(plan), show(plan)).toEqual([]);
      expect(section(plan, 'consent').capabilities).toEqual(
        expect.arrayContaining([
          expect.objectContaining({
            kind: 'subscription',
            key: 'changes',
            eventTypes: ['record.created', 'record.updated'],
            collections: [collection],
            timeoutMs: 5000,
          }),
        ]),
      );
      install = await installEvents(request, admin, moduleFixture, { ...declared, space: moduleFixture.space('listed-2') });
      const read = await awaitInstall(request, admin, install.installId, (a) => a.status === 'active');
      expect(read.attributes.deadLetters).toBe(0);
    } finally {
      await uninstallModule(request, admin, install);
      await dropVersionQuietly(request, admin, versionId);
    }
  });

  test('a subscription to an unknown or a platform event type blocks the plan', async ({ request, moduleFixture }) => {
    const { versionId, plan } = await planned(request, moduleFixture, {
      space: moduleFixture.space('unknown'),
      subscriptions: [{ key: 'odd', eventTypes: ['acc.no-such-event', 'platform-module-version.registered'] }],
    });
    try {
      const blockers = blockersOf(plan);
      expectFinding(blockers, 'EVENT_TYPE_UNKNOWN', { pointer: '/subscriptions/0/eventTypes/0' });
      expectFinding(blockers, 'EVENT_TYPE_NOT_SUBSCRIBABLE', { pointer: '/subscriptions/0/eventTypes/1' });
    } finally {
      await dropVersionQuietly(request, admin, versionId);
    }
  });

  test('a record subscription without a read grant on its collection blocks the plan', async ({ request, moduleFixture }) => {
    const { versionId, plan } = await planned(request, moduleFixture, {
      space: moduleFixture.space('unreadable'),
      subscriptions: [{ key: 'changes', eventTypes: ['record.created'], collections: [(scratch as Scratch).name] }],
      grants: [],
    });
    try {
      expectFinding(blockersOf(plan), 'SUBSCRIPTION_NOT_READABLE', { pointer: '/subscriptions/0/collections/0' });
    } finally {
      await dropVersionQuietly(request, admin, versionId);
    }
  });

  test('a subscription to an event type whose permission the consent lacks blocks the plan', async ({ request, moduleFixture }) => {
    // spec p3/09 C2: `pat.created` is triggerable and needs MANAGE_USERS
    const { versionId, plan } = await planned(request, moduleFixture, {
      space: moduleFixture.space('unpermitted'),
      subscriptions: [{ key: 'tokens', eventTypes: ['pat.created'] }],
    });
    try {
      expectFinding(blockersOf(plan), 'SUBSCRIPTION_NOT_PERMITTED', { pointer: '/subscriptions/0/eventTypes/0' });
    } finally {
      await dropVersionQuietly(request, admin, versionId);
    }
  });

  test('a record subscription without collections blocks the plan', async ({ request, moduleFixture }) => {
    const { versionId, plan } = await planned(request, moduleFixture, {
      space: moduleFixture.space('no-collections'),
      subscriptions: [{ key: 'changes', eventTypes: ['record.created'] }],
    });
    try {
      expectFinding(blockersOf(plan), 'MODULE_SUBSCRIPTION_INVALID', { meta: { member: 'collections' } });
    } finally {
      await dropVersionQuietly(request, admin, versionId);
    }
  });

  test("a packaged event type outside the module's namespace blocks the plan", async ({ request, moduleFixture }) => {
    const id = moduleId();
    const { versionId, plan } = await planned(request, moduleFixture, {
      space: moduleFixture.space('namespace'),
      id,
      eventTypes: [eventTypeRow(id, 'order-synced'), eventTypeRow(id, 'stolen', { name: 'record.stolen' })],
    });
    try {
      expectFinding(blockersOf(plan), 'MODULE_EVENT_TYPE_INVALID', {
        meta: { file: 'records/event-types.json', key: 'record.stolen', member: 'name' },
      });
    } finally {
      await dropVersionQuietly(request, admin, versionId);
    }
  });
});

test.describe('P4.05 deliveries', forSlice('p4/05'), () => {
  let scratch: Scratch | null = null;

  test.beforeAll(async ({ request }) => {
    scratch = await scratchCollection(request, admin, { canRead: true, canCreate: true, canEdit: true, canDelete: true });
  });

  test.afterAll(async ({ request }) => {
    await dropScratch(request, admin, scratch);
  });

  test('a record change is delivered once, signed, as the principal reads it', async ({ request, moduleFixture }) => {
    const collection = scratch as Scratch;
    const { install, space } = await subscribed(request, moduleFixture, collection);
    try {
      space.serve('events/changes', ACCEPT);
      const name = label('ok');
      const recordId = await createLabelled(request, admin, collection.name, name);
      const [delivery] = await awaitDeliveries(() => deliveriesLabelled(space, 'changes', name));
      await sleep(SETTLE_MS);
      expect(deliveriesLabelled(space, 'changes', name), 'an accepted delivery is not sent again').toHaveLength(1);

      const claims = await claimsOf(request, moduleFixture, space, delivery);
      expect(claims.sub).toBe(storedId('tmo', install.installId));
      expect(claims.caller, 'an event is not a user request').toBeUndefined();
      expect(principalTokenOf(delivery)).not.toBeNull();

      const body = bodyOf(delivery);
      expect(body).toMatchObject({ subscription: 'changes', attempt: 1 });
      expect(delivery.headers['idempotency-key']).toBe(body.deliveryId);
      expect(body.tenantId, 'the tenant is in the assertion, not in the body').toBeUndefined();
      expect(isRecord(body.settings), 'resolved settings ride on every call').toBe(true);
      expect(body.timeoutMs).toBe(10_000);
      const event = eventOf(delivery);
      expect(event).toMatchObject({
        type: 'record.created',
        change: 'created',
        record: { type: collection.name, id: recordId, attributes: { label: name } },
        previous: null,
      });
      expect(typeof event.id).toBe('string');
      expect(Number.isNaN(Date.parse(String(event.occurredAt)))).toBe(false);
    } finally {
      await uninstallModule(request, admin, install);
    }
  });

  test('an update carries the changed fields and the previous values, and a delete the last ones', async ({ request, moduleFixture }) => {
    const collection = scratch as Scratch;
    const { install, space } = await subscribed(request, moduleFixture, collection);
    try {
      space.serve('events/changes', ACCEPT);
      const before = label('before');
      const after = label('after');
      const recordId = await createLabelled(request, admin, collection.name, before);
      const changed = await update(request, admin, `/api/${collection.name}/${recordId}`, collection.name, recordId, { label: after });
      expect(changed.status, show(changed)).toBe(200);
      const [updated] = await awaitDeliveries(() =>
        deliveriesLabelled(space, 'changes', after).filter((delivery) => eventOf(delivery).change === 'updated'),
      );
      expect(eventOf(updated)).toMatchObject({
        type: 'record.updated',
        changedFields: ['label'],
        previous: { attributes: { label: before } },
      });

      const removed = await call(request, admin, 'DELETE', `/api/${collection.name}/${recordId}`);
      expect(removed.status, show(removed)).toBe(204);
      const [deleted] = await awaitDeliveries(() =>
        deliveriesOf(space, 'changes').filter((delivery) => eventOf(delivery).change === 'deleted'),
      );
      expect(eventOf(deleted)).toMatchObject({
        type: 'record.deleted',
        record: { type: collection.name, id: recordId, attributes: { label: after } },
        previous: null,
      });
    } finally {
      await uninstallModule(request, admin, install);
    }
  });

  test('a change type or a collection the subscription does not name is not delivered', async ({ request, moduleFixture }) => {
    const collection = scratch as Scratch;
    const other = await scratchCollection(request, admin, { canRead: true, canCreate: true });
    const { install, space } = await subscribed(request, moduleFixture, collection, { types: ['record.created'] });
    try {
      space.serve('events/changes', ACCEPT);
      const first = label('first');
      const recordId = await createLabelled(request, admin, collection.name, first);
      const renamed = await update(request, admin, `/api/${collection.name}/${recordId}`, collection.name, recordId, { label: label('renamed') });
      expect(renamed.status, show(renamed)).toBe(200);
      await createLabelled(request, admin, other.name, label('elsewhere'));
      const marker = label('marker');
      await createLabelled(request, admin, collection.name, marker);
      await awaitDeliveries(() => deliveriesLabelled(space, 'changes', marker));
      await sleep(SETTLE_MS);

      const events = deliveriesOf(space, 'changes').map(eventOf);
      expect(events.map((event) => event.type)).toEqual(['record.created', 'record.created']);
      expect(events.every((event) => isRecord(event.record) && event.record.type === collection.name)).toBe(true);
    } finally {
      await uninstallModule(request, admin, install);
      await dropScratch(request, admin, other);
    }
  });

  test('a 503 is retried with the same idempotency key and the next attempt number', async ({ request, moduleFixture }) => {
    const collection = scratch as Scratch;
    const { install, space } = await subscribed(request, moduleFixture, collection, { types: ['record.created'] });
    try {
      let seen = 0;
      space.serve('events/changes', () => {
        seen += 1;
        return seen === 1 ? { status: 503 } : ACCEPT;
      });
      const name = label('retry');
      await createLabelled(request, admin, collection.name, name);
      const attempts = await awaitDeliveries(() => deliveriesLabelled(space, 'changes', name), 2);
      expect(attempts).toHaveLength(2);
      expect(attempts[1].headers['idempotency-key']).toBe(attempts[0].headers['idempotency-key']);
      // `attempt` is the broker's delivery number (spec p4/05 C11), so an attempt that fails in core
      // before the call (authorization still converging just after the install) counts too: the
      // module's first call may be attempt 2. The retry is the next number either way.
      const firstAttempt = bodyOf(attempts[0]).attempt;
      expect(typeof firstAttempt === 'number' && firstAttempt >= 1, String(firstAttempt)).toBe(true);
      expect(bodyOf(attempts[1]).attempt).toBe((firstAttempt as number) + 1);
      expect(eventOf(attempts[1]).id).toBe(eventOf(attempts[0]).id);
      const first = await claimsOf(request, moduleFixture, space, attempts[0]);
      const second = await claimsOf(request, moduleFixture, space, attempts[1]);
      expect(second.jti, 'every attempt is a new signed call').not.toBe(first.jti);
      expect(attempts[1].at - attempts[0].at, 'the retry waits for the backoff').toBeGreaterThanOrEqual(1000);
      expect(await deadLettersOf(request, admin, install.installId)).toEqual([]);
    } finally {
      await uninstallModule(request, admin, install);
    }
  });

  test("a slow module is cut off at the subscription's timeoutMs and the delivery is retried", async ({ request, moduleFixture }) => {
    const collection = scratch as Scratch;
    const { install, space } = await subscribed(request, moduleFixture, collection, { types: ['record.created'], timeoutMs: 1000 });
    try {
      let seen = 0;
      space.serve('events/changes', () => {
        seen += 1;
        return seen === 1 ? { ...ACCEPT, delayMs: 20_000 } : ACCEPT;
      });
      const name = label('slow');
      await createLabelled(request, admin, collection.name, name);
      const attempts = await awaitDeliveries(() => deliveriesLabelled(space, 'changes', name), 2);
      expect(bodyOf(attempts[0]).timeoutMs).toBe(1000);
      // Observe the HTTP response's abandonment. A later broker attempt might fail before
      // reaching the module (C13), so its arrival time cannot measure the first call's deadline.
      expect(attempts[0].responseAbortedAt, 'the first HTTP response was abandoned').toBeDefined();
      expect((attempts[0].responseAbortedAt ?? Infinity) - attempts[0].at,
        'the deadline ended the first call before the slow response').toBeLessThan(20_000);
      const firstAttempt = bodyOf(attempts[0]).attempt;
      const retryAttempt = bodyOf(attempts[1]).attempt;
      expect(typeof firstAttempt === 'number' && firstAttempt >= 1).toBe(true);
      expect(typeof retryAttempt === 'number' && typeof firstAttempt === 'number' && retryAttempt > firstAttempt).toBe(true);
      expect(attempts[1].headers['idempotency-key']).toBe(attempts[0].headers['idempotency-key']);
      expect(eventOf(attempts[1]).id).toBe(eventOf(attempts[0]).id);
    } finally {
      await uninstallModule(request, admin, install);
    }
  });

  test('a disabled install gets nothing, and what happened meanwhile is not kept', async ({ request, moduleFixture }) => {
    const collection = scratch as Scratch;
    const { install, space } = await subscribed(request, moduleFixture, collection, { types: ['record.created'] });
    try {
      space.serve('events/changes', ACCEPT);
      await setInstallEnabled(request, admin, install, false);
      const missed = label('missed');
      await createLabelled(request, admin, collection.name, missed);
      await sleep(SETTLE_MS);
      expect(deliveriesOf(space, 'changes'), 'a disabled install is not called').toEqual([]);

      await setInstallEnabled(request, admin, install, true);
      const seen = label('seen');
      await createLabelled(request, admin, collection.name, seen);
      await awaitDeliveries(() => deliveriesLabelled(space, 'changes', seen));
      await sleep(SETTLE_MS);
      expect(deliveriesLabelled(space, 'changes', missed), 'events of the disabled time are not kept').toEqual([]);
    } finally {
      await uninstallModule(request, admin, install);
    }
  });

  test("the module's own write is not delivered back to it", async ({ request, moduleFixture }) => {
    const collection = scratch as Scratch;
    const { install, space } = await subscribed(request, moduleFixture, collection, {
      types: ['record.created'],
      grants: [{ collection: collection.name, actions: ['read', 'create'] }],
    });
    try {
      space.serve('events/changes', ACCEPT);
      const principal = await principalFor(space);
      const own = label('own');
      await createLabelled(request, principal, collection.name, own);
      const marker = label('marker');
      await createLabelled(request, admin, collection.name, marker);
      await awaitDeliveries(() => deliveriesLabelled(space, 'changes', marker));
      await sleep(SETTLE_MS);
      expect(deliveriesLabelled(space, 'changes', own)).toEqual([]);
    } finally {
      await uninstallModule(request, admin, install);
    }
  });

  test("another tenant's change is never delivered", async ({ request, moduleFixture }) => {
    const other = need(tenantB, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN');
    const collection = scratch as Scratch;
    const { install, space } = await subscribed(request, moduleFixture, collection, { types: ['record.created'] });
    let twin: Scratch | null = null;
    try {
      space.serve('events/changes', ACCEPT);
      // the same collection name in tenant B: only the tenant tells the two events apart
      twin = await namedCollection(request, other, collection.name);
      const foreign = label('foreign');
      await createLabelled(request, other, twin.name, foreign);
      const marker = label('marker');
      await createLabelled(request, admin, collection.name, marker);
      await awaitDeliveries(() => deliveriesLabelled(space, 'changes', marker));
      await sleep(SETTLE_MS);
      expect(deliveriesLabelled(space, 'changes', foreign)).toEqual([]);
    } finally {
      await uninstallModule(request, admin, install);
      await dropScratch(request, other, twin);
    }
  });
});

test.describe('P4.05 dead letters', forSlice('p4/05'), () => {
  let scratch: Scratch | null = null;

  test.beforeAll(async ({ request }) => {
    scratch = await scratchCollection(request, admin, { canRead: true, canCreate: true });
  });

  test.afterAll(async ({ request }) => {
    await dropScratch(request, admin, scratch);
  });

  /** An install whose one delivery the module refused with `422`: its dead letter and that attempt. */
  async function refused(request: APIRequestContext, fixture: ModuleFixture) {
    const collection = scratch as Scratch;
    const { install, space } = await subscribed(request, fixture, collection, { types: ['record.created'] });
    space.serve('events/changes', answer({ errors: [{ code: 'NOPE' }] }, 422));
    const name = label('dead');
    await createLabelled(request, admin, collection.name, name);
    const [attempt] = await awaitDeliveries(() => deliveriesLabelled(space, 'changes', name));
    const [deadLetter] = await awaitDeadLetters(request, admin, install.installId, 1);
    return { install, space, name, attempt, deadLetter };
  }

  test('a refused delivery is dead-lettered at once, listed, and its replay delivers it again', async ({ request, moduleFixture }) => {
    const { install, space, name, attempt, deadLetter } = await refused(request, moduleFixture);
    try {
      expect(deliveriesLabelled(space, 'changes', name), 'a refusal is not retried').toHaveLength(1);
      expect(deadLetter.attributes).toMatchObject({
        subscription: 'changes',
        eventType: 'record.created',
        eventId: storedId('evt', String(eventOf(attempt).id)),
        deliveries: 1,
        lastError: 'MODULE_STATUS_422',
      });
      expect(Object.keys(deadLetter.attributes), 'the event body is never an attribute').not.toEqual(
        expect.arrayContaining(['payload']),
      );
      expect(JSON.stringify(deadLetter.attributes)).not.toContain(name);
      expect(JSON.stringify(deadLetter.attributes), "the module's answer is not kept").not.toContain('NOPE');
      const read = await awaitInstall(request, admin, install.installId, (a) => a.deadLetters === 1);
      expect(read.attributes.deadLetters).toBe(1);

      space.serve('events/changes', ACCEPT);
      const replayed = await replayDeadLetter(request, admin, deadLetter.id);
      expect(replayed.status, show(replayed)).toBe(201);
      expect(replayed.headers.location, 'a replay is not a stored resource').toBeUndefined();
      const attempts = await awaitDeliveries(() => deliveriesLabelled(space, 'changes', name), 2);
      expect(attempts[1].headers['idempotency-key']).toBe(attempt.headers['idempotency-key']);
      expect(bodyOf(attempts[1]).attempt, 'a replay starts again at 1').toBe(1);
      expect(resourceOf(replayed).attributes.deliveryId).toBe(bodyOf(attempt).deliveryId);
      await awaitDeadLetters(request, admin, install.installId, 0);
      expect((await replayDeadLetter(request, admin, deadLetter.id)).status, 'a replayed row is gone').toBe(404);
    } finally {
      await uninstallModule(request, admin, install);
    }
  });

  test('a discarded dead letter is gone and is never delivered', async ({ request, moduleFixture }) => {
    const { install, space, name, deadLetter } = await refused(request, moduleFixture);
    try {
      space.serve('events/changes', ACCEPT);
      const discarded = await discardDeadLetter(request, admin, deadLetter.id);
      expect(discarded.status, show(discarded)).toBe(204);
      await awaitDeadLetters(request, admin, install.installId, 0);
      expectError(await discardDeadLetter(request, admin, deadLetter.id), 404, 'NOT_FOUND');
      await sleep(SETTLE_MS);
      expect(deliveriesLabelled(space, 'changes', name)).toHaveLength(1);
    } finally {
      await uninstallModule(request, admin, install);
    }
  });

  test('a member can neither read nor replay nor discard dead letters', async ({ request, moduleFixture }) => {
    const ordinary = need(member, 'needs MEMBER_TOKEN');
    const { install, deadLetter } = await refused(request, moduleFixture);
    try {
      const listed = await call(request, ordinary, 'GET', `${DEAD_LETTERS}?filter[tenantModule][eq]=${install.installId}`);
      expect(listed.status, show(listed)).toBe(403);
      expect((await replayDeadLetter(request, ordinary, deadLetter.id)).status).toBe(403);
      expect((await discardDeadLetter(request, ordinary, deadLetter.id)).status).toBe(403);
      expect(await deadLettersOf(request, admin, install.installId)).toHaveLength(1);
    } finally {
      await uninstallModule(request, admin, install);
    }
  });

  test("uninstall removes the install's dead letters", async ({ request, moduleFixture }) => {
    const { install, deadLetter } = await refused(request, moduleFixture);
    await uninstallModule(request, admin, install);
    const read = await call(request, admin, 'GET', `${DEAD_LETTERS}/${deadLetter.id}`);
    expect(read.status, show(read)).toBe(404);
    const listed = await call(request, admin, 'GET', `${DEAD_LETTERS}?filter[tenantModule][eq]=${install.installId}`);
    expect(listed.status, show(listed)).toBe(200);
    expect(listed.body.data).toEqual([]);
  });
});

test.describe('P4.05 published events', forSlice('p4/05'), () => {
  /** Installs a module that owns the triggerable event `<id>.order-synced`. */
  async function publisher(request: APIRequestContext, fixture: ModuleFixture): Promise<{ install: FixtureInstall; space: FixtureSpace; event: string; principal: Client }> {
    const space = fixture.space('publisher');
    const id = moduleId();
    const install = await installEvents(request, admin, fixture, { space, id, eventTypes: [eventTypeRow(id, 'order-synced')] });
    return { install, space, event: eventName(id, 'order-synced'), principal: await principalFor(space) };
  }

  test('a module publishes its event and a flow starts on it', async ({ request, moduleFixture }) => {
    const { install, event, principal } = await publisher(request, moduleFixture);
    let flowId: string | null = null;
    try {
      const entry = await call(request, admin, 'GET', `/api/event-types?filter[name][eq]=${encodeURIComponent(event)}`);
      expect(entry.status, show(entry)).toBe(200);
      expect(resourcesOf(entry).map((row) => row.attributes)).toHaveLength(1);
      expect(resourcesOf(entry)[0].attributes).toMatchObject({
        name: event,
        owner: `module:${install.moduleId}`,
        triggerable: true,
        audit: false,
      });

      flowId = (await createEventFlow(request, admin, event)).id;
      const published = await publishEvent(request, principal, event, { order: 'A-17' });
      expect(published.status, show(published)).toBe(201);
      expect(published.headers.location, 'a published event is not a stored resource').toBeUndefined();
      const eventId = resourceOf(published).id;
      expect(resourceOf(published).attributes.eventType).toBe(event);

      const [run] = await awaitRuns(request, admin, flowId);
      expect(triggerEventOf(run)).toBe(wire('evt', eventId));
      expect(run.attributes.trigger).toMatchObject({ type: 'event', event });
      expect(run.attributes.input).toEqual({ order: 'A-17' });
    } finally {
      await deleteFlow(request, admin, flowId);
      await uninstallModule(request, admin, install);
    }
  });

  test('a repeated publish with the same id starts no second run', async ({ request, moduleFixture }) => {
    const { install, event, principal } = await publisher(request, moduleFixture);
    let flowId: string | null = null;
    try {
      flowId = (await createEventFlow(request, admin, event)).id;
      const id = randomUUID();
      for (let round = 0; round < 2; round += 1) {
        const published = await publishEvent(request, principal, event, { order: 'A-18' }, { id });
        expect(published.status, show(published)).toBe(201);
        expect(resourceOf(published).id).toBe(id);
      }
      await awaitRuns(request, admin, flowId);
      await sleep(SETTLE_MS);
      const runs = await runsOf(request, admin, flowId);
      expect(runs.map(triggerEventOf)).toEqual([wire('evt', id)]);
    } finally {
      await deleteFlow(request, admin, flowId);
      await uninstallModule(request, admin, install);
    }
  });

  test("a user, another module's event type and a payload outside the schema are refused", async ({ request, moduleFixture }) => {
    const first = await publisher(request, moduleFixture);
    const second = await publisher(request, moduleFixture);
    let flowId: string | null = null;
    try {
      flowId = (await createEventFlow(request, admin, first.event)).id;
      expectError(await publishEvent(request, admin, first.event, { order: 'A-19' }), 403, 'FORBIDDEN');
      expectError(await publishEvent(request, second.principal, first.event, { order: 'A-19' }), 403, 'EVENT_TYPE_NOT_OWNED');
      expectError(await publishEvent(request, first.principal, 'acc.no-such-event', { order: 'A-19' }), 403, 'EVENT_TYPE_NOT_OWNED');
      expectError(await publishEvent(request, first.principal, first.event, { order: 19 }), 422, 'EVENT_PAYLOAD_INVALID');
      expectError(await publishEvent(request, first.principal, first.event, { order: 'A-19' }, { id: 'not-a-uuid' }), 400, 'format', '/data/id');
      await sleep(SETTLE_MS);
      expect(await runsOf(request, admin, flowId), 'a refused publish starts nothing').toEqual([]);
    } finally {
      await deleteFlow(request, admin, flowId);
      await uninstallModule(request, admin, first.install);
      await uninstallModule(request, admin, second.install);
    }
  });

  test("one module's event is delivered to another module's subscription", async ({ request, moduleFixture }) => {
    const source = await publisher(request, moduleFixture);
    const space = moduleFixture.space('listener');
    let listener: FixtureInstall | null = null;
    try {
      space.serve('events/orders', ACCEPT);
      listener = await installEvents(request, admin, moduleFixture, {
        space,
        subscriptions: [{ key: 'orders', eventTypes: [source.event] }],
      });
      const published = await publishEvent(request, source.principal, source.event, { order: 'A-20' });
      expect(published.status, show(published)).toBe(201);

      const [delivery] = await awaitDeliveries(() => deliveriesOf(space, 'orders'));
      const claims = await claimsOf(request, moduleFixture, space, delivery);
      expect(claims.sub).toBe(storedId('tmo', listener.installId));
      const event = eventOf(delivery);
      expect(event).toMatchObject({ id: wire('evt', resourceOf(published).id), type: source.event, payload: { order: 'A-20' } });
      expect(event.userId, 'the publisher is the event actor').toBe(source.install.principalId);
      expect(event.record, 'a catalog event carries a payload, not a record').toBeUndefined();
      await sleep(SETTLE_MS);
      expect(deliveriesOf(source.space, 'orders'), 'the publisher subscribed to nothing').toEqual([]);
    } finally {
      await uninstallModule(request, admin, listener);
      await uninstallModule(request, admin, source.install);
    }
  });

  test("an uninstall is blocked while a flow starts on the module's event type", async ({ request, moduleFixture }) => {
    const { install, event } = await publisher(request, moduleFixture);
    let flowId: string | null = null;
    try {
      flowId = (await createEventFlow(request, admin, event)).id;
      const uninstalling: PlanRequest = { operation: 'uninstall', installId: install.installId, removeData: true };
      const blocked = await planOf(request, admin, uninstalling);
      expect(blocked.status, show(blocked)).toBe(200);
      const inUse = blockersOf(blocked).find((finding) => finding.code === 'EVENT_TYPE_IN_USE');
      expect(inUse, JSON.stringify(blockersOf(blocked))).toBeDefined();
      expect(inUse?.meta).toMatchObject({ key: event, flows: 1 });

      await deleteFlow(request, admin, flowId);
      flowId = null;
      const free = await planOf(request, admin, uninstalling);
      expect(blockersOf(free), show(free)).toEqual([]);
    } finally {
      await deleteFlow(request, admin, flowId);
      await uninstallModule(request, admin, install);
    }
  });
});
