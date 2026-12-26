/**
 * P1.05 — shared environment and helpers for the event specs in ../tests
 * (spec: kn-dev/specs/p1/05-outbox-events.md). Not a test file.
 *
 * Status: streams.spec.ts passes from slice 05 (first run 2026-11-01); the HTTP cases have not
 * run yet.
 *
 * Kelta Next only (spec Q32). The specs drive writes over HTTP and read the resulting events
 * straight from NATS JetStream with ordered consumers. The streams and subjects they read are internal (spec Q32):
 * the specs read them because they are what this slice delivers. They never publish to NATS and
 * leave no durable consumer behind.
 *
 * Environment:
 *   API_BASE_URL        Base URL up to, not including, "/api", for tenant A: "<edge>/<tenant A
 *                       slug>". Every case that writes over HTTP needs it.
 *   API_TOKEN           Bearer token (access token or PAT) of a tenant A admin. Needed with
 *                       API_BASE_URL.
 *   SECOND_TOKEN        optional. Bearer token of a second tenant A admin (a different user).
 *                       The acting-user case skips without it.
 *   TENANT_B_BASE_URL   optional. Same as API_BASE_URL for a second tenant B; the cross-tenant
 *   TENANT_B_TOKEN      case skips without both. TENANT_B_TOKEN is a tenant B admin.
 *   NATS_URL            required. The stack's NATS server, e.g. "nats://nats:4222".
 *   NATS_CREDS_FILE     optional. A NATS credentials file, when the stack's NATS needs one
 *                       (spec Q12).
 *   NATS_USER           optional. Other NATS credentials, when the stack's NATS needs them.
 *   NATS_PASS
 *   NATS_TOKEN
 *   KN_PHASE            optional. The highest phase the stack under test has built (default 1).
 *                       The later-phase streams and the search check need it.
 *   KN_SLICES           optional. Comma-separated Phase 1 slices the stack has built, e.g.
 *                       "01,02,05". A case that needs a slice not listed skips with "runs when …
 *                       lands" (spec §6). Unset, or KN_PHASE 2 or later, means every Phase 1
 *                       slice: the gate run, where nothing skips for this reason.
 *   READY_TIMEOUT_MS    optional. How long to wait for a new field or table to be usable
 *                       (default 30000).
 *   SETTLE_MS           optional. How long the event reader waits after the last message
 *                       before it stops (default 2000).
 *   EVENT_TIMEOUT_MS    optional. Upper bound for one event read (default 60000).
 *   LOAD_RECORDS        optional. Records created by the load cases (default 200).
 *   KILL_CMD            optional. Shell command that kills one kn-core process (the all-in-one
 *   RECOVER_CMD         `kn` process in that topology), and the command that brings it back.
 *                       The writer-kill case skips without both.
 *   NATS_KILL_CMD       optional. Shell command that stops the NATS server without deleting its
 *   NATS_RECOVER_CMD    JetStream store, and the command that starts it again. The NATS-outage
 *                       case skips without both.
 *   RECOVER_TIMEOUT_MS  optional. How long to wait for the stack after a recover command
 *                       (default 180000).
 *   LARGE_EVENT         optional. "1" runs the oversized-record case.
 *   LARGE_EVENT_BYTES   optional. The oversized body's length (default: just over the slim limit).
 *   SEARCH_CHECK        optional. "1" runs the search-index part of the lost-event check.
 */
import { storedId, withCollectionPrefix } from '../../support/wire';
import { grantOwnedRecordAccess, releaseOwnedRecordAccess, type RecordAccess } from '../../support/owned-record-access';
import { sliceBuilt } from './slices';
import { exec } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { promisify } from 'node:util';
import { expect, type APIRequestContext } from '@playwright/test';
import {
  connect,
  credsAuthenticator,
  DeliverPolicy,
  type JsMsg,
  type NatsConnection,
  type StreamInfo,
} from 'nats';

function optional(name: string): string | null {
  const value = process.env[name];
  return value === undefined || value.trim() === '' ? null : value.trim();
}

function required(name: string): string {
  const value = optional(name);
  if (value === null) {
    throw new Error(`${name} is required (see README.md)`);
  }
  return value;
}

function trimBase(value: string): string {
  return value.replace(/\/+$/, '');
}

export const KN_PHASE = Number(optional('KN_PHASE') ?? '1');
export const READY_TIMEOUT_MS = Number(optional('READY_TIMEOUT_MS') ?? '30000');
export const SETTLE_MS = Number(optional('SETTLE_MS') ?? '2000');
export const EVENT_TIMEOUT_MS = Number(optional('EVENT_TIMEOUT_MS') ?? '60000');
export const LOAD_RECORDS = Number(optional('LOAD_RECORDS') ?? '200');
export const RECOVER_TIMEOUT_MS = Number(optional('RECOVER_TIMEOUT_MS') ?? '180000');
export const LARGE_EVENT = optional('LARGE_EVENT') === '1';
export const LARGE_EVENT_BYTES = optional('LARGE_EVENT_BYTES');
export const SEARCH_CHECK = optional('SEARCH_CHECK') === '1';

// ---------------------------------------------------------------------------------------------
// What the stack has built
// ---------------------------------------------------------------------------------------------

/** True when the stack under test has built `phase` (KN_PHASE). */
export function builtBy(phase: number): boolean {
  return KN_PHASE >= phase;
}

/** "5" and "05" name the same slice; "9a" is "09a". */
function sliceId(value: string): string {
  const id = value.trim().toLowerCase();
  return /^\d[a-z]?$/.test(id) ? `0${id}` : id;
}

const KN_SLICES = optional('KN_SLICES');
const builtSlices: ReadonlySet<string> | null =
  KN_SLICES === null ? null : new Set(KN_SLICES.split(',').map(sliceId).filter((id) => id !== ''));

/**
 * True when the stack has built every named Phase 1 slice. Unset KN_SLICES, or KN_PHASE 2 or
 * later, means every Phase 1 slice.
 */
export function slicesBuilt(...slices: string[]): boolean {
  if (builtBy(2) || builtSlices === null) {
    return true;
  }
  return slices.every((slice) => builtSlices.has(sliceId(slice)));
}

/** The skip reason of a case the spec marks "runs when … lands" (spec §6). */
export function runsWhen(...slices: string[]): string {
  const verb = slices.length === 1 ? 'lands' : 'land';
  return `runs when ${slices.join(' / ')} ${verb} (KN_SLICES=${KN_SLICES ?? ''})`;
}

// ---------------------------------------------------------------------------------------------
// HTTP
// ---------------------------------------------------------------------------------------------

export interface Client {
  readonly label: string;
  /** Empty when the variable is not set; `call` then refuses to run. */
  readonly base: string;
  readonly token: string;
}

const apiBase = trimBase(optional('API_BASE_URL') ?? '');

/** Tenant A's admin. Every HTTP case needs API_BASE_URL and API_TOKEN. */
export const tenantA: Client = { label: 'tenant A admin', base: apiBase, token: optional('API_TOKEN') ?? '' };

const secondToken = optional('SECOND_TOKEN');
export const secondUser: Client | null =
  secondToken !== null ? { label: 'second tenant A admin', base: apiBase, token: secondToken } : null;

const tenantBBase = optional('TENANT_B_BASE_URL');
const tenantBToken = optional('TENANT_B_TOKEN');
export const tenantB: Client | null =
  tenantBBase !== null && tenantBToken !== null
    ? { label: 'tenant B admin', base: trimBase(tenantBBase), token: tenantBToken }
    : null;

export interface ApiResult {
  readonly status: number;
  readonly body: Record<string, unknown>;
}

export interface Resource {
  readonly id: string;
  readonly type: string;
  readonly attributes: Record<string, unknown>;
  readonly relationships: Record<string, unknown>;
}

/** The id a to-one relationship links (`relationships.<name>.data.id`), or null. */
export function relatedId(resource: Resource, name: string): string | null {
  const relationship = resource.relationships[name];
  const data = isRecord(relationship) ? relationship.data : undefined;
  return isRecord(data) && typeof data.id === 'string' ? data.id : null;
}

export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

type Method = 'GET' | 'POST' | 'PATCH' | 'DELETE';

/**
 * One HTTP call with a JSON:API body. A network error (the writer was killed mid-request) is
 * returned as status 0, so load cases can count it instead of failing.
 */
export async function call(
  request: APIRequestContext,
  client: Client,
  method: Method,
  path: string,
  body?: unknown,
): Promise<ApiResult> {
  if (client.base === '' || client.token === '') {
    throw new Error(`${client.label}: API_BASE_URL and API_TOKEN are required (see README.md)`);
  }
  const headers: Record<string, string> = {
    Accept: 'application/vnd.api+json',
    Authorization: `Bearer ${client.token}`,
  };
  if (body !== undefined) {
    headers['Content-Type'] = 'application/vnd.api+json';
  }
  let response;
  try {
    response = await request.fetch(`${client.base}${path}`, {
      method,
      headers,
      data: body === undefined ? undefined : JSON.stringify(body),
      failOnStatusCode: false,
    });
  } catch (error) {
    return { status: 0, body: { networkError: String(error) } };
  }
  const text = await response.text();
  let parsed: unknown = {};
  if (text.trim() !== '') {
    try {
      parsed = JSON.parse(text);
    } catch {
      parsed = { raw: text };
    }
  }
  return { status: response.status(), body: isRecord(parsed) ? parsed : { value: parsed } };
}

export function resourceOf(result: ApiResult): Resource {
  const data = result.body.data;
  if (!isRecord(data) || typeof data.id !== 'string') {
    throw new Error(`expected one resource, got ${result.status}: ${JSON.stringify(result.body).slice(0, 2000)}`);
  }
  return {
    id: data.id,
    type: String(data.type),
    attributes: isRecord(data.attributes) ? data.attributes : {},
    relationships: isRecord(data.relationships) ? data.relationships : {},
  };
}

export function resourcesOf(result: ApiResult): Resource[] {
  const data = result.body.data;
  if (!Array.isArray(data)) {
    throw new Error(`expected a resource list, got ${result.status}: ${JSON.stringify(result.body).slice(0, 2000)}`);
  }
  return data.filter(isRecord).map((item) => ({
    id: String(item.id),
    type: String(item.type),
    attributes: isRecord(item.attributes) ? item.attributes : {},
    relationships: isRecord(item.relationships) ? item.relationships : {},
  }));
}

export async function sleep(ms: number): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, ms));
}

export function uniqueName(prefix: string): string {
  return `${prefix}_${Date.now()}_${Math.random().toString(36).slice(2, 8)}`;
}

/** A token the search index treats as one word (letters and digits only). */
export function searchToken(): string {
  return `acc${Math.random().toString(36).slice(2, 10)}${Date.now().toString(36)}`;
}

/** Stored tenant UUID for internal event subjects and envelopes (p10/09 R35). */
export async function ownTenantId(request: APIRequestContext, client: Client): Promise<string> {
  const result = await call(request, client, 'GET', '/api/tenants');
  expect(result.status, JSON.stringify(result.body)).toBe(200);
  const rows = resourcesOf(result);
  expect(rows.length, `${client.label} sees exactly its own tenant`).toBe(1);
  return storedId('tnt', rows[0].id);
}

/** Runs `fn` over `items` with at most `limit` calls in flight; keeps the input order. */
export async function pool<T, R>(items: readonly T[], limit: number, fn: (item: T, index: number) => Promise<R>): Promise<R[]> {
  const results: R[] = new Array<R>(items.length);
  let next = 0;
  async function worker(): Promise<void> {
    while (next < items.length) {
      const index = next;
      next += 1;
      results[index] = await fn(items[index], index);
    }
  }
  await Promise.all(Array.from({ length: Math.min(limit, items.length) }, () => worker()));
  return results;
}

export function range(count: number): number[] {
  return Array.from({ length: count }, (_, index) => index);
}

// ---------------------------------------------------------------------------------------------
// Fixture collection
// ---------------------------------------------------------------------------------------------

/**
 * A user collection with three string fields and one text field:
 *   name   "string"  (the search index's display-field fallback)
 *   note   "string"  (carries an update counter)
 *   code   "string", required (a create without it is refused)
 *   body   "text"    (holds the oversized value)
 */
export interface Fixture {
  readonly id: string;
  readonly name: string;
  readonly recordAccessGrant?: string;
}

export async function fixtureSettle(description: string, check: () => Promise<boolean>): Promise<void> {
  const deadline = Date.now() + READY_TIMEOUT_MS;
  while (Date.now() < deadline) {
    if (await check()) return;
    await sleep(250);
  }
  throw new Error(`Timed out waiting for ${description}`);
}

/**
 * A fixture write the stack refused with `503` (a replica a previous case restarted is not back,
 * or the tenant is converging) is sent again for up to READY_TIMEOUT_MS: the refusal came before
 * the write ran, and a repeat after one that ran fails visibly as a duplicate name.
 */
async function whileUnavailable<T extends { readonly status: number }>(send: () => Promise<T>): Promise<T> {
  const deadline = Date.now() + READY_TIMEOUT_MS;
  let reply = await send();
  while (reply.status === 503 && Date.now() < deadline) {
    await sleep(500);
    reply = await send();
  }
  return reply;
}

/** `name` defaults to a new unique name; two tenants may each create a fixture of one name. */
export async function createFixture(request: APIRequestContext, client: Client, name = uniqueName('acc_p105'), recordAccess?: RecordAccess): Promise<Fixture> {
  const created = await withCollectionPrefix(name, (idPrefix) => whileUnavailable(() => call(request, client, 'POST', '/api/collections', {
    data: { type: 'collections', attributes: { name, displayName: `Acc ${name}`, idPrefix, active: true } },
  })));
  expect(created.status, JSON.stringify(created.body)).toBe(201);
  const id = resourceOf(created).id;
  const recordAccessGrant = await grantOwnedRecordAccess((method, path, body) => call(request, client, method, path, body),
    fixtureSettle, sliceBuilt('p2/14'), {id, name}, recordAccess);
  const fields = [
    { name: 'name', displayName: 'Name', fieldType: 'string' },
    { name: 'note', displayName: 'Note', fieldType: 'string' },
    { name: 'code', displayName: 'Code', fieldType: 'string', required: true },
    { name: 'body', displayName: 'Body', fieldType: 'text' },
  ];
  for (const field of fields) {
    // Spec p1/07 Q13: fields are written at /api/fields with collectionId, a relationship (spec
    // p2/40 D6); the child route /api/collections/{id}/fields is Phase 2 (core.query.sub-resources).
    const added = await whileUnavailable(() => call(request, client, 'POST', '/api/fields', {
      data: { type: 'fields', attributes: field, relationships: { collectionId: { data: { type: 'collections', id } } } },
    }));
    expect(added.status, `${field.name}: ${JSON.stringify(added.body)}`).toBe(201);
  }
  await waitForFields(request, client, id, fields.map((field) => field.name));
  await waitForRecordRoute(request, client, name, READY_TIMEOUT_MS);
  return { id, name, ...(recordAccessGrant === undefined ? {} : {recordAccessGrant}) };
}

/** Marks a fixture field `searchable` (spec p2/32): a fixture has no display field, so nothing is indexed otherwise. */
export async function makeSearchable(request: APIRequestContext, client: Client, fixture: Fixture, field: string): Promise<void> {
  const read = await call(request, client, 'GET', `/api/fields?filter[collectionId][eq]=${fixture.id}&filter[name][eq]=${field}`);
  const rows = Array.isArray(read.body.data) ? read.body.data.filter(isRecord) : [];
  expect(rows.length, JSON.stringify(read.body).slice(0, 1000)).toBe(1);
  const id = String(rows[0]?.id);
  const updated = await call(request, client, 'PATCH', `/api/fields/${id}`, {
    data: { type: 'fields', id, attributes: { searchable: true } },
  });
  expect(updated.status, JSON.stringify(updated.body).slice(0, 1000)).toBe(200);
}

/** Waits until two reads in a row show every named field (a field add reaches replicas async). */
async function waitForFields(request: APIRequestContext, client: Client, collectionId: string, names: string[]): Promise<void> {
  const deadline = Date.now() + READY_TIMEOUT_MS;
  let seen = 0;
  while (Date.now() < deadline && seen < 2) {
    // Spec p1/07 Q13: a collection's fields are read with a filter on collectionId (`include` is
    // Phase 2, core.query.includes).
    const read = await call(request, client, 'GET', `/api/fields?filter[collectionId][eq]=${collectionId}&page[size]=200`);
    const listed = Array.isArray(read.body.data) ? read.body.data.filter(isRecord) : [];
    const present = new Set(
      listed
        .filter((item) => item.type === 'fields' && isRecord(item.attributes))
        .map((item) => String((item.attributes as Record<string, unknown>).name)),
    );
    seen = names.every((name) => present.has(name)) ? seen + 1 : 0;
    if (seen < 2) {
      await sleep(250);
    }
  }
  expect(seen, `fields ${names.join(', ')} visible`).toBeGreaterThanOrEqual(2);
}

/** Waits until a list read of the collection answers 200 (its table is routable). */
export async function waitForRecordRoute(
  request: APIRequestContext,
  client: Client,
  collection: string,
  timeoutMs: number,
): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  let status = 0;
  while (Date.now() < deadline) {
    status = (await call(request, client, 'GET', `/api/${collection}?page[size]=1`)).status;
    if (status === 200) {
      return;
    }
    await sleep(500);
  }
  throw new Error(`/api/${collection} still answers ${status} after ${timeoutMs} ms`);
}

export async function deleteFixture(request: APIRequestContext, client: Client, fixture: Fixture): Promise<void> {
  if (fixture.recordAccessGrant !== undefined) {
    await releaseOwnedRecordAccess((method, path, body) => call(request, client, method, path, body), fixtureSettle, fixture.recordAccessGrant);
  }
  const removed = await call(request, client, 'DELETE', `/api/collections/${fixture.id}?confirmDestructive=true`);
  if (sliceBuilt('p2/14')) expect(removed.status, JSON.stringify(removed.body)).toBe(204);
}

export async function createRecord(
  request: APIRequestContext,
  client: Client,
  fixture: Fixture,
  attributes: Record<string, unknown>,
): Promise<ApiResult> {
  return call(request, client, 'POST', `/api/${fixture.name}`, { data: { type: fixture.name, attributes } });
}

export async function updateRecord(
  request: APIRequestContext,
  client: Client,
  fixture: Fixture,
  id: string,
  attributes: Record<string, unknown>,
): Promise<ApiResult> {
  return call(request, client, 'PATCH', `/api/${fixture.name}/${id}`, {
    data: { type: fixture.name, id, attributes },
  });
}

export async function deleteRecord(request: APIRequestContext, client: Client, fixture: Fixture, id: string): Promise<ApiResult> {
  return call(request, client, 'DELETE', `/api/${fixture.name}/${id}`);
}

/** Every record id in the collection, read page by page (HTTP page size clamps at 200). */
export async function allRecordIds(request: APIRequestContext, client: Client, fixture: Fixture): Promise<Set<string>> {
  const ids = new Set<string>();
  for (let page = 1; page <= 1000; page += 1) {
    const result = await call(request, client, 'GET', `/api/${fixture.name}?page[size]=200&page[number]=${page}`);
    expect(result.status, JSON.stringify(result.body).slice(0, 2000)).toBe(200);
    const rows = resourcesOf(result);
    rows.forEach((row) => ids.add(row.id));
    if (rows.length < 200) {
      break;
    }
  }
  return ids;
}

// ---------------------------------------------------------------------------------------------
// Streams (spec §1 Streams contract)
// ---------------------------------------------------------------------------------------------

/** The record-change stream and subject prefix (internal, names kept; spec R1, R13, Q32). */
export const RECORDS_STREAM = 'KELTA_RECORDS';
export const RECORD_SUBJECT_PREFIX = 'kelta.record.changed';

/** The config broadcast and cache-invalidation streams (spec C15, C16, C21). */
export const CONFIG_STREAM = 'KN_CONFIG';
export const INVAL_STREAM = 'KN_INVAL';

const NANOS_PER_MS = 1_000_000;
export const MINUTE_NS = 60_000 * NANOS_PER_MS;
export const HOUR_NS = 60 * MINUTE_NS;
export const TWO_MINUTES_NS = 2 * MINUTE_NS;

/**
 * The platform setting that holds a stream's max age or duplicate window (spec Streams, Q33):
 * the stream name in lower case with "-" for "_".
 */
export function streamSetting(stream: string, key: 'max-age-ms' | 'duplicate-window-ms'): string {
  return `events.stream.${stream.toLowerCase().replace(/_/g, '-')}.${key}`;
}

// ---------------------------------------------------------------------------------------------
// NATS
// ---------------------------------------------------------------------------------------------

export async function natsConnect(): Promise<NatsConnection> {
  const credsFile = optional('NATS_CREDS_FILE');
  return connect({
    servers: required('NATS_URL'),
    name: 'kn-acceptance-p1-05',
    authenticator: credsFile !== null ? credsAuthenticator(readFileSync(credsFile)) : undefined,
    user: optional('NATS_USER') ?? undefined,
    pass: optional('NATS_PASS') ?? undefined,
    token: optional('NATS_TOKEN') ?? undefined,
    maxReconnectAttempts: 10,
  });
}

/** Opens a connection, runs `fn`, and closes the connection. */
export async function withNats<R>(fn: (nc: NatsConnection) => Promise<R>): Promise<R> {
  const nc = await natsConnect();
  try {
    return await fn(nc);
  } finally {
    await nc.drain().catch(() => nc.close());
  }
}

/** The stream's info, or null when it does not exist. */
export async function streamInfo(nc: NatsConnection, stream: string): Promise<StreamInfo | null> {
  const jsm = await nc.jetstreamManager();
  try {
    return await jsm.streams.info(stream);
  } catch (error) {
    if (/not found/i.test(String(error))) {
      return null;
    }
    throw error;
  }
}

export async function streamNames(nc: NatsConnection): Promise<string[]> {
  const jsm = await nc.jetstreamManager();
  const names: string[] = [];
  for await (const name of jsm.streams.names()) {
    names.push(name);
  }
  return names;
}

/** The sequence the next message stored in the stream will get. */
export async function nextSeq(stream: string): Promise<number> {
  return withNats(async (nc) => {
    const info = await streamInfo(nc, stream);
    if (info === null) {
      throw new Error(`stream ${stream} does not exist (kn-core migrate provisions it)`);
    }
    return info.state.last_seq + 1;
  });
}

export interface Captured {
  readonly subject: string;
  readonly streamSeq: number;
  readonly headers: Readonly<Record<string, string>>;
  readonly body: Record<string, unknown>;
  readonly bytes: number;
}

function capture(message: JsMsg): Captured {
  const headers: Record<string, string> = {};
  if (message.headers !== undefined) {
    for (const key of message.headers.keys()) {
      headers[key] = message.headers.get(key);
    }
  }
  let body: Record<string, unknown> = {};
  try {
    const parsed: unknown = message.json();
    body = isRecord(parsed) ? parsed : { value: parsed };
  } catch {
    body = { raw: message.string() };
  }
  return { subject: message.subject, streamSeq: message.seq, headers, body, bytes: message.data.length };
}

/** Header lookup that ignores the header name's case. */
export function header(message: Captured, name: string): string | undefined {
  const wanted = name.toLowerCase();
  const key = Object.keys(message.headers).find((candidate) => candidate.toLowerCase() === wanted);
  return key === undefined ? undefined : message.headers[key];
}

export interface CollectOptions {
  /** Stop as soon as this many messages arrived and SETTLE_MS passed without another one. */
  readonly expected?: number;
  /** Stop as soon as this holds and `idleMs` passed without another message (replaces `expected`). */
  readonly stopWhen?: (messages: readonly Captured[]) => boolean;
  readonly idleMs?: number;
  readonly timeoutMs?: number;
}

/**
 * Reads every message of `stream` matching `filter` from `startSeq`, with an ordered consumer
 * (no durable state is left on the server). Stops after `idleMs` without a new message once
 * `stopWhen` holds or `expected` messages arrived (at once when neither is given), or at
 * `timeoutMs`.
 */
export async function collect(
  stream: string,
  filter: string,
  startSeq: number,
  options: CollectOptions = {},
): Promise<Captured[]> {
  const idleMs = options.idleMs ?? SETTLE_MS;
  const timeoutMs = options.timeoutMs ?? EVENT_TIMEOUT_MS;
  return withNats(async (nc) => {
    const js = nc.jetstream();
    const consumer = await js.consumers.get(stream, {
      filterSubjects: [filter],
      deliver_policy: DeliverPolicy.StartSequence,
      opt_start_seq: startSeq,
    });
    const messages = await consumer.consume({ max_messages: 256 });
    const out: Captured[] = [];
    const started = Date.now();
    let last = Date.now();
    const timer = setInterval(() => {
      const enough =
        options.stopWhen !== undefined
          ? options.stopWhen(out)
          : options.expected === undefined || out.length >= options.expected;
      if ((enough && Date.now() - last >= idleMs) || Date.now() - started >= timeoutMs) {
        messages.stop();
      }
    }, 100);
    try {
      for await (const message of messages) {
        out.push(capture(message));
        last = Date.now();
      }
    } finally {
      clearInterval(timer);
    }
    return out;
  });
}

/** The record-change subject filter for one collection in any tenant. */
export function recordFilter(collection: string): string {
  return `${RECORD_SUBJECT_PREFIX}.*.${collection}`;
}

export function payloadOf(message: Captured): Record<string, unknown> {
  const payload = message.body.payload;
  if (!isRecord(payload)) {
    throw new Error(`message on ${message.subject} has no payload object: ${JSON.stringify(message.body).slice(0, 500)}`);
  }
  return payload;
}

export function dataOf(message: Captured, key: 'data' | 'previousData'): Record<string, unknown> {
  const value = payloadOf(message)[key];
  if (!isRecord(value)) {
    throw new Error(`message on ${message.subject} has no ${key} object`);
  }
  return value;
}

/** Convert an HTTP resource's wire id to the UUID its internal JetStream event carries (p10/09 R35). */
export function storedEventId(wireId: string): string {
  return storedId(wireId.slice(0, 3), wireId);
}

/** The internal events of one API record, in stream order. */
export function eventsFor(messages: readonly Captured[], recordId: string): Captured[] {
  const expected = storedEventId(recordId);
  return messages.filter((message) => isRecord(message.body.payload) && message.body.payload.recordId === expected);
}

/**
 * Waits for the event of a setup write (the first one whose payload names `recordId`) and
 * returns the stream sequence after every message read so far. The outbox publishes after the
 * commit (spec C1, C13), so a write's event can land after its HTTP response: a case that writes
 * before it notes where its own reads start must wait for its setup's events first.
 */
export async function seqAfter(stream: string, filter: string, startSeq: number, recordId: string): Promise<number> {
  const messages = await collect(stream, filter, startSeq, {
    stopWhen: (out) => eventsFor(out, recordId).length > 0,
    idleMs: 0,
  });
  expect(eventsFor(messages, recordId).length, `setup event of ${recordId} on ${filter}`).toBeGreaterThan(0);
  return Math.max(...messages.map((message) => message.streamSeq)) + 1;
}

/** The payload's `changeType`, or "?" for a message without one. */
export function changeTypeOf(message: Captured): string {
  const payload = message.body.payload;
  return isRecord(payload) ? String(payload.changeType) : '?';
}

// ---------------------------------------------------------------------------------------------
// Envelope (spec §1 Envelope contract, Headers contract)
// ---------------------------------------------------------------------------------------------

/** Envelope keys, in order (spec R3; `orgNodeId` from kn-dev spec p9/06 R36). */
export const ENVELOPE_KEYS = [
  'eventId',
  'eventType',
  'tenantId',
  'correlationId',
  'userId',
  'orgNodeId',
  'timestamp',
  'payload',
];

/** Record-change payload keys, in order, without `payloadOmitted` (p1/05 R4, p9/06 R11). */
export const PAYLOAD_KEYS = [
  'collectionName',
  'recordId',
  'changeType',
  'data',
  'previousData',
  'changedFields',
  'containsMaskedFields',
  'ownerScoped',
  'actorOrgAssignment',
  'actorBoundAt',
];

export const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
export const UUID_V7 = /^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;

/** RFC 3339 UTC with a `Z` and up to 9 fraction digits (spec Envelope contract). */
export const TIMESTAMP = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d{1,9})?Z$/;

export function sorted(keys: readonly string[]): string[] {
  return [...keys].sort();
}

/**
 * Checks what every tenant event carries (spec Envelope and Headers contracts, C27): the
 * envelope keys, the tenant in the body and in `X-Tenant-Id`, `Nats-Msg-Id` equal to the
 * `eventId`, and a decimal `Kelta-Outbox-Seq`. Keys are compared as sets; the key order is
 * pinned by kn-core's envelope golden.
 */
export function expectTenantEnvelope(message: Captured, tenantId: string): void {
  expect(sorted(Object.keys(message.body))).toEqual(sorted(ENVELOPE_KEYS));
  expect(String(message.body.eventId)).toMatch(UUID);
  expect(message.body.tenantId, 'a tenant event names its tenant').toBe(tenantId);
  const userId = message.body.userId;
  expect(userId === null || UUID.test(String(userId)), `userId ${String(userId)} is a uuid or null (spec C7)`).toBe(true);
  expect(String(message.body.orgNodeId), 'orgNodeId is the node the event is about (p9/06 R36)').toMatch(UUID);
  expect(String(message.body.timestamp)).toMatch(TIMESTAMP);
  expect(header(message, 'Nats-Msg-Id')).toBe(message.body.eventId);
  expect(header(message, 'X-Tenant-Id')).toBe(tenantId);
  expect(header(message, 'Kelta-Outbox-Seq') ?? '', 'Kelta-Outbox-Seq present and decimal').toMatch(/^\d+$/);
}

/**
 * Checks what every record event must carry (spec R3, R4, R11, R27): the tenant envelope, the
 * subject's tenant and collection, and the payload keys.
 */
export function expectRecordEvent(message: Captured, tenantId: string, collection: string): void {
  expect(message.subject).toBe(`${RECORD_SUBJECT_PREFIX}.${tenantId}.${collection}`);
  expectTenantEnvelope(message, tenantId);
  expect(['record.created', 'record.updated', 'record.deleted']).toContain(message.body.eventType);
  const payload = payloadOf(message);
  const omitted = payload.payloadOmitted === true;
  const expectedKeys = omitted ? PAYLOAD_KEYS.filter((key) => key !== 'data' && key !== 'previousData') : PAYLOAD_KEYS;
  expect(sorted(Object.keys(payload).filter((key) => key !== 'payloadOmitted'))).toEqual(sorted(expectedKeys));
  if ('payloadOmitted' in payload) {
    expect(payload.payloadOmitted, 'payloadOmitted appears only when true').toBe(true);
  }
  expect(payload.collectionName).toBe(collection);
  // These cases write as an authenticated user: the binding stays a UUID on the internal bus.
  expect(String(payload.actorOrgAssignment), 'the writer’s bound assignment (p9/06 R11)').toMatch(UUID);
  expect(String(payload.actorBoundAt), 'the write transaction’s binding check time (p9/06 R11)').toMatch(TIMESTAMP);
  expect(['CREATED', 'UPDATED', 'DELETED']).toContain(payload.changeType);
}

// ---------------------------------------------------------------------------------------------
// Fault commands
// ---------------------------------------------------------------------------------------------

const execAsync = promisify(exec);

export const KILL_CMD = optional('KILL_CMD');
export const RECOVER_CMD = optional('RECOVER_CMD');
export const NATS_KILL_CMD = optional('NATS_KILL_CMD');
export const NATS_RECOVER_CMD = optional('NATS_RECOVER_CMD');

/** Runs one operator-supplied shell command (throwaway stacks only; see README.md). */
export async function run(command: string): Promise<void> {
  await execAsync(command, { timeout: 120_000 });
}

/** Waits until a NATS connection can open and the stream answers. */
export async function waitForNats(stream: string, timeoutMs: number): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  let lastError = '';
  while (Date.now() < deadline) {
    try {
      const info = await withNats((nc) => streamInfo(nc, stream));
      if (info !== null) {
        return;
      }
      lastError = `stream ${stream} missing`;
    } catch (error) {
      lastError = String(error);
    }
    await sleep(1000);
  }
  throw new Error(`NATS not back after ${timeoutMs} ms: ${lastError}`);
}
