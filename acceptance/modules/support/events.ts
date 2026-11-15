/**
 * P4.05 helpers: a fixture module with event subscriptions and its own event types; what it
 * received at `{base URL}/events/{key}`; dead letters, their replay and discard; publishing an
 * event as the install's principal; event flows (spec kn-dev/specs/p4/05-module-events.md). Not a
 * test file. Tokens are never printed: every token a case sends is registered as a run secret.
 */
import { expect, type APIRequestContext } from '@playwright/test';

import { call, create, isRecord, resourceOf, resourcesOf, show, uniqueName, until, type ApiResult, type Client, type Resource } from './api';
import {
  ACKNOWLEDGE,
  awaitInstall,
  installVersion,
  noticesSettled,
  permissionsOf,
  publishWithBaseUrl,
  relatedId,
  storeVersion,
  type FixtureInstall,
  type ObjectGrant,
} from './installs';
import { RUN_WAIT_MS, bodyOf, recordsFile } from './invocation';
import type { FixtureSpace, ModuleFixture, RecordedRequest } from './module-fixture.mjs';
import { moduleId, type Json, type Published, type TreeFile } from './modules';

export const MODULE_EVENTS = '/api/module-events';
export const DEAD_LETTERS = '/api/tenant-module-dead-letters';
export const DEAD_LETTER_REPLAYS = '/api/tenant-module-dead-letter-replays';

/** How long a case waits after its last expected delivery before it says no other one came. */
export const SETTLE_MS = 5000;

// ---------------------------------------------------------------------------------------------
// The module (spec C1, C20)
// ---------------------------------------------------------------------------------------------

/** One manifest `subscriptions[]` entry (spec p4/01 Annex A; spec C1). */
export interface SubscriptionEntry {
  readonly key: string;
  readonly eventTypes: readonly string[];
  readonly collections?: readonly string[];
  readonly timeoutMs?: number;
}

/** The three record entries of the catalog (spec p1/05). */
export const RECORD_EVENTS = ['record.created', 'record.updated', 'record.deleted'] as const;

/** The `event-types` name of a module's event (spec C20). */
export function eventName(id: string, suffix: string): string {
  return `${id}.${suffix}`;
}

/** The package `event-types` row of a module's event `suffix` (spec C20). */
export function eventTypeRow(id: string, suffix: string, extra: Json = {}): Json {
  return {
    name: eventName(id, suffix),
    displayName: `Acceptance ${suffix}`,
    description: 'An event the cases publish.',
    category: id,
    owner: `module:${id}`,
    producers: [`module:${id}`],
    scope: 'tenant',
    stream: 'KELTA_EVENTS',
    // Required by kn-protocol `event-types.v1`; core checks it is the module subject (spec C20).
    subject: `kelta.event.<tenantId>.${eventName(id, suffix)}`,
    audit: false,
    triggerable: true,
    inputSchema: { type: 'object', required: ['order'], properties: { order: { type: 'string' } }, additionalProperties: false },
    ...extra,
  };
}

/** What a case's module declares. Every list defaults to empty. */
export interface EventsSpec {
  /** The fixture space the module is served from; its URL is the module's base URL. */
  readonly space: FixtureSpace;
  /** The module id (default: a fresh `acc-…`); a case that names events by it makes it first. */
  readonly id?: string;
  readonly subscriptions?: readonly SubscriptionEntry[];
  /** The package's `event-types` rows. */
  readonly eventTypes?: readonly Json[];
  readonly grants?: readonly ObjectGrant[];
  readonly system?: readonly string[];
}

/** Publishes the module `declared` describes, its base URL at `declared.space`. */
export function publishEvents(fixture: ModuleFixture, declared: EventsSpec): Published {
  const id = declared.id ?? moduleId();
  const subscriptions = declared.subscriptions ?? [];
  const files: TreeFile[] = [];
  if ((declared.eventTypes ?? []).length > 0) files.push(recordsFile('event-types', declared.eventTypes ?? []));
  return publishWithBaseUrl(fixture, declared.space, {
    id,
    packageFiles: files,
    manifest: (manifest) => ({
      ...manifest,
      permissions: permissionsOf(declared.grants ?? [], declared.system ?? []),
      ...(subscriptions.length > 0 ? { subscriptions } : {}),
    }),
  });
}

/** Installs the module `declared` describes by URL, with consent; waits until it is active. */
export async function installEvents(
  request: APIRequestContext,
  client: Client,
  fixture: ModuleFixture,
  declared: EventsSpec,
): Promise<FixtureInstall> {
  declared.space.serve('lifecycle', ACKNOWLEDGE);
  const published = publishEvents(fixture, declared);
  const versionId = await storeVersion(request, client, published);
  const installId = await installVersion(request, client, versionId);
  const install = await awaitInstall(request, client, installId, (a) => a.status === 'active' && noticesSettled(a));
  const principalId = relatedId(install, 'principal');
  expect(principalId, `install ${installId} names no principal`).not.toBeNull();
  return { installId, moduleId: published.id, principalId: principalId as string, space: declared.space, versionId };
}

// ---------------------------------------------------------------------------------------------
// What the module received (spec C11, C12, Annex A)
// ---------------------------------------------------------------------------------------------

/** The deliveries of subscription `key` that `space` received, oldest first. */
export function deliveriesOf(space: FixtureSpace, key: string): RecordedRequest[] {
  const path = `${space.prefix}events/${key}`;
  return space.requests().filter((request) => request.method === 'POST' && request.path === path);
}

/** A delivery's `event` member, or `{}`. */
export function eventOf(delivery: RecordedRequest): Json {
  const event = bodyOf(delivery).event;
  return isRecord(event) ? event : {};
}

/** The `label` attribute of the record a record delivery carries. */
export function labelOf(delivery: RecordedRequest): unknown {
  const record = eventOf(delivery).record;
  const attributes = isRecord(record) ? record.attributes : undefined;
  return isRecord(attributes) ? attributes.label : undefined;
}

/** The deliveries of `key` whose record's `label` is `label`, oldest first. */
export function deliveriesLabelled(space: FixtureSpace, key: string, label: string): RecordedRequest[] {
  return deliveriesOf(space, key).filter((delivery) => labelOf(delivery) === label);
}

/** Waits until `read` returns at least `count` deliveries; asserts it; returns them. */
export async function awaitDeliveries(read: () => RecordedRequest[], count = 1, timeoutMs = RUN_WAIT_MS): Promise<RecordedRequest[]> {
  const found = await until(async () => read(), (deliveries) => deliveries.length >= count, timeoutMs);
  expect(found.length, `deliveries, wanted ${count}`).toBeGreaterThanOrEqual(count);
  return found;
}

// ---------------------------------------------------------------------------------------------
// Records that cause events
// ---------------------------------------------------------------------------------------------

/** Creates a record of `collection` with `label`; asserts 201; returns its id. */
export async function createLabelled(request: APIRequestContext, client: Client, collection: string, label: string): Promise<string> {
  const created = await create(request, client, `/api/${collection}`, collection, { label });
  expect(created.status, show(created)).toBe(201);
  return resourceOf(created).id;
}

/** A fresh record label. */
export function label(prefix: string): string {
  return uniqueName(prefix).replace(/_/g, '-');
}

/** A user collection named `name` with one `STRING` field `label`, once its record route answers. */
export async function namedCollection(request: APIRequestContext, client: Client, name: string): Promise<{ id: string; name: string }> {
  const created = await create(request, client, '/api/collections', 'collections', { name, displayName: `Acc ${name}` });
  expect(created.status, show(created)).toBe(201);
  const id = resourceOf(created).id;
  const field = await create(
    request,
    client,
    '/api/fields',
    'fields',
    { name: 'label', displayName: 'Label', fieldType: 'STRING' },
    { collectionId: { data: { type: 'collections', id } } },
  );
  expect(field.status, show(field)).toBe(201);
  const ready = await until(() => call(request, client, 'GET', `/api/${name}?page[size]=1`), (r) => r.status === 200, 60_000);
  expect(ready.status, show(ready)).toBe(200);
  return { id, name };
}

// ---------------------------------------------------------------------------------------------
// Dead letters (spec C16–C19)
// ---------------------------------------------------------------------------------------------

/** The dead letters of `installId`, oldest first; asserts 200. */
export async function deadLettersOf(request: APIRequestContext, client: Client, installId: string): Promise<Resource[]> {
  const listed = await call(request, client, 'GET', `${DEAD_LETTERS}?filter[tenantModule][eq]=${installId}&page[size]=100`);
  expect(listed.status, show(listed)).toBe(200);
  return resourcesOf(listed);
}

/** Reads the install's dead letters until there are `count`; asserts it; returns them. */
export async function awaitDeadLetters(request: APIRequestContext, client: Client, installId: string, count: number): Promise<Resource[]> {
  const found = await until(() => deadLettersOf(request, client, installId), (rows) => rows.length === count, RUN_WAIT_MS);
  expect(found.length, JSON.stringify(found.map((row) => row.attributes))).toBe(count);
  return found;
}

/** `POST /api/tenant-module-dead-letter-replays` for `deadLetterId`; asserts nothing. */
export function replayDeadLetter(request: APIRequestContext, client: Client, deadLetterId: string): Promise<ApiResult> {
  return create(request, client, DEAD_LETTER_REPLAYS, 'tenant-module-dead-letter-replays', {}, {
    deadLetter: { data: { type: 'tenant-module-dead-letters', id: deadLetterId } },
  });
}

/** `DELETE /api/tenant-module-dead-letters/{id}`; asserts nothing. */
export function discardDeadLetter(request: APIRequestContext, client: Client, deadLetterId: string): Promise<ApiResult> {
  return call(request, client, 'DELETE', `${DEAD_LETTERS}/${deadLetterId}`);
}

// ---------------------------------------------------------------------------------------------
// Publishing and event flows (spec C22, C23; spec p3/09)
// ---------------------------------------------------------------------------------------------

export interface PublishOptions {
  /** The event id the module chose (spec C22). */
  readonly id?: string;
  /** The flow run that caused the event (spec C23). */
  readonly runId?: string;
}

/** `POST /api/module-events` as `principal`; asserts nothing. */
export function publishEvent(
  request: APIRequestContext,
  principal: Client,
  eventType: string,
  payload: Json,
  options: PublishOptions = {},
): Promise<ApiResult> {
  const data: Record<string, unknown> = { type: 'module-events', attributes: { eventType, payload } };
  if (options.id !== undefined) data.id = options.id;
  if (options.runId !== undefined) data.relationships = { run: { data: { type: 'flow-runs', id: options.runId } } };
  return call(request, principal, 'POST', MODULE_EVENTS, { data });
}

/** Creates an active flow that starts on `event` and ends at once, run as `client`'s user; asserts 201. */
export async function createEventFlow(request: APIRequestContext, client: Client, event: string): Promise<Resource> {
  const me = await call(request, client, 'GET', '/api/me');
  expect(me.status, show(me)).toBe(200);
  const created = await create(request, client, '/api/flows', 'flows', {
    name: uniqueName('acc-flow').replace(/_/g, '-'),
    displayName: 'Acceptance event flow',
    active: true,
    trigger: { type: 'event', config: { event } },
    runAs: String(resourceOf(me).attributes.email),
    definition: { startAt: 'Done', states: { Done: { type: 'succeed' } } },
  });
  expect(created.status, show(created)).toBe(201);
  return resourceOf(created);
}

/** The runs of `flowId`; asserts 200. */
export async function runsOf(request: APIRequestContext, client: Client, flowId: string): Promise<Resource[]> {
  const listed = await call(request, client, 'GET', `/api/flow-runs?filter[flow]=${flowId}&page[size]=100`);
  expect(listed.status, show(listed)).toBe(200);
  return resourcesOf(listed);
}

/** Reads the runs of `flowId` until there are at least `count`; asserts it; returns them. */
export async function awaitRuns(request: APIRequestContext, client: Client, flowId: string, count = 1): Promise<Resource[]> {
  const found = await until(() => runsOf(request, client, flowId), (runs) => runs.length >= count, RUN_WAIT_MS);
  expect(found.length, `runs of ${flowId}`).toBeGreaterThanOrEqual(count);
  return found;
}

/** The `eventId` of a run's `trigger` attribute. */
export function triggerEventOf(run: Resource): unknown {
  const trigger = run.attributes.trigger;
  return isRecord(trigger) ? trigger.eventId : undefined;
}
