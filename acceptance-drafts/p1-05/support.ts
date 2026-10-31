/**
 * P1.05 — shared environment and helpers for the drafts in this folder
 * (spec: kn-dev/specs/p1/05-outbox-events.md). Not a test file.
 *
 * Status: not yet run.
 *
 * The drafts drive writes over HTTP and read the resulting events from NATS JetStream, the way an
 * external consumer of the public streams would. They never publish to NATS.
 *
 * Environment:
 *   API_BASE_URL        required. Base URL up to, not including, "/api", for tenant A. Through
 *                       the gateway that is "<gateway>/<tenant A slug>".
 *   API_TOKEN           required. Bearer token (access token or PAT) of a tenant A admin.
 *   SECOND_TOKEN        optional. Bearer token of a second tenant A admin (a different user).
 *                       The acting-user case skips without it.
 *   TENANT_B_BASE_URL   optional. Same as API_BASE_URL for a second tenant B; the cross-tenant
 *   TENANT_B_TOKEN      case skips without both. TENANT_B_TOKEN is a tenant B admin.
 *   NATS_URL            required. The stack's NATS server, e.g. "nats://nats:4222".
 *   NATS_USER           optional. NATS credentials, when the stack's NATS needs them.
 *   NATS_PASS
 *   NATS_TOKEN
 *   STACK               "today" (default) or "kn". "kn" runs the new-stack-only cases.
 *   SHOW_TODAY          optional. "1" runs the new-stack-only cases on today's stack as well,
 *                       so their expected failures show. Never set it in CI.
 *   KN_PHASE            optional. The highest kn phase the stack under test has built
 *                       (default 1). Cases for later-phase streams and the search check need it.
 *   READY_TIMEOUT_MS    optional. How long to wait for a new field or table to be usable
 *                       (default 30000).
 *   SETTLE_MS           optional. How long the event reader waits after the last message
 *                       before it stops (default 2000).
 *   EVENT_TIMEOUT_MS    optional. Upper bound for one event read (default 60000).
 *   LOAD_RECORDS        optional. Records created by the load cases (default 200).
 *   KILL_CMD            optional. Shell command that kills one writer process (a worker today,
 *   RECOVER_CMD         a kn-core process on kn), and the command that brings it back. The
 *                       writer-kill case skips without both.
 *   NATS_KILL_CMD       optional. Shell command that stops the NATS server without deleting its
 *   NATS_RECOVER_CMD    JetStream store, and the command that starts it again. The NATS-outage
 *                       case skips without both.
 *   RECOVER_TIMEOUT_MS  optional. How long to wait for the stack after a recover command
 *                       (default 180000).
 *   LARGE_EVENT         optional. "1" runs the oversized-record case.
 *   SEARCH_CHECK        optional. "1" runs the search-index part of the lost-event check.
 */
import { exec } from 'node:child_process';
import { promisify } from 'node:util';
import { expect, type APIRequestContext } from '@playwright/test';
import { connect, DeliverPolicy, type JsMsg, type NatsConnection, type StreamInfo } from 'nats';

export const STACK: 'today' | 'kn' = process.env.STACK === 'kn' ? 'kn' : 'today';
export const SHOW_TODAY = process.env.SHOW_TODAY === '1';
export const KN_PHASE = Number(process.env.KN_PHASE ?? '1');
export const READY_TIMEOUT_MS = Number(process.env.READY_TIMEOUT_MS ?? '30000');
export const SETTLE_MS = Number(process.env.SETTLE_MS ?? '2000');
export const EVENT_TIMEOUT_MS = Number(process.env.EVENT_TIMEOUT_MS ?? '60000');
export const LOAD_RECORDS = Number(process.env.LOAD_RECORDS ?? '200');
export const RECOVER_TIMEOUT_MS = Number(process.env.RECOVER_TIMEOUT_MS ?? '180000');
export const LARGE_EVENT = process.env.LARGE_EVENT === '1';
export const SEARCH_CHECK = process.env.SEARCH_CHECK === '1';

/** True when a new-stack-only case should run. */
export const RUN_KN_ONLY = STACK === 'kn' || SHOW_TODAY;

/** True when the stack under test serves something kn builds in `phase`. Today serves it all. */
export function builtBy(phase: number): boolean {
  return STACK === 'today' || KN_PHASE >= phase;
}

/** The record-change stream and subject prefix (spec R1, R13). */
export const RECORDS_STREAM = 'KELTA_RECORDS';
export const RECORD_SUBJECT_PREFIX = 'kelta.record.changed';

/** The config stream on the new stack (spec C16). */
export const KN_CONFIG_STREAM = 'KN_CONFIG';

const NANOS_PER_MS = 1_000_000;
export const HOUR_NS = 3_600_000 * NANOS_PER_MS;
export const TWO_MINUTES_NS = 120_000 * NANOS_PER_MS;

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

// ---------------------------------------------------------------------------------------------
// HTTP
// ---------------------------------------------------------------------------------------------

export interface Client {
  readonly label: string;
  readonly base: string;
  readonly token: string | null;
}

const apiBase = trimBase(required('API_BASE_URL'));
export const tenantA: Client = { label: 'tenant A admin', base: apiBase, token: required('API_TOKEN') };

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
  const headers: Record<string, string> = { Accept: 'application/vnd.api+json, application/json' };
  if (client.token !== null) {
    headers.Authorization = `Bearer ${client.token}`;
  }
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
  return { id: data.id, type: String(data.type), attributes: isRecord(data.attributes) ? data.attributes : {} };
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

/** Tenant id of a non-platform admin: the one row its tenant list is narrowed to. */
export async function ownTenantId(request: APIRequestContext, client: Client): Promise<string> {
  const result = await call(request, client, 'GET', '/api/tenants');
  expect(result.status, JSON.stringify(result.body)).toBe(200);
  const rows = resourcesOf(result);
  expect(rows.length, `${client.label} sees exactly its own tenant`).toBe(1);
  return rows[0].id;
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
}

export async function createFixture(request: APIRequestContext, client: Client): Promise<Fixture> {
  const name = uniqueName('acc_p105');
  const created = await call(request, client, 'POST', '/api/collections', {
    data: { type: 'collections', attributes: { name, displayName: `Acc ${name}`, active: true } },
  });
  expect(created.status, JSON.stringify(created.body)).toBe(201);
  const id = resourceOf(created).id;
  const fields = [
    { name: 'name', displayName: 'Name', type: 'string' },
    { name: 'note', displayName: 'Note', type: 'string' },
    { name: 'code', displayName: 'Code', type: 'string', required: true },
    { name: 'body', displayName: 'Body', type: 'text' },
  ];
  for (const field of fields) {
    const added = await call(request, client, 'POST', `/api/collections/${id}/fields`, {
      data: { type: 'fields', attributes: field },
    });
    expect(added.status, `${field.name}: ${JSON.stringify(added.body)}`).toBe(201);
  }
  await waitForFields(request, client, id, fields.map((field) => field.name));
  await waitForRecordRoute(request, client, name, READY_TIMEOUT_MS);
  return { id, name };
}

/** Waits until two reads in a row show every named field (a field add reaches replicas async). */
async function waitForFields(request: APIRequestContext, client: Client, collectionId: string, names: string[]): Promise<void> {
  const deadline = Date.now() + READY_TIMEOUT_MS;
  let seen = 0;
  while (Date.now() < deadline && seen < 2) {
    const read = await call(request, client, 'GET', `/api/collections/${collectionId}?include=fields`);
    const included = Array.isArray(read.body.included) ? read.body.included.filter(isRecord) : [];
    const present = new Set(
      included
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
  await call(request, client, 'DELETE', `/api/collections/${fixture.id}`);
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
// NATS
// ---------------------------------------------------------------------------------------------

export async function natsConnect(): Promise<NatsConnection> {
  return connect({
    servers: required('NATS_URL'),
    name: 'kn-acceptance-p1-05',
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
      throw new Error(`stream ${stream} does not exist`);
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
  readonly idleMs?: number;
  readonly timeoutMs?: number;
}

/**
 * Reads every message of `stream` matching `filter` from `startSeq`, with an ordered consumer
 * (no durable state is left on the server). Stops after `idleMs` without a new message once
 * `expected` messages arrived (or at once when `expected` is not given), or at `timeoutMs`.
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
      const enough = options.expected === undefined || out.length >= options.expected;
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

/** The record events of one record, in stream order. */
export function eventsFor(messages: readonly Captured[], recordId: string): Captured[] {
  return messages.filter((message) => isRecord(message.body.payload) && message.body.payload.recordId === recordId);
}

/** Envelope keys, in order (spec R3). */
export const ENVELOPE_KEYS = ['eventId', 'eventType', 'tenantId', 'correlationId', 'userId', 'timestamp', 'payload'];

/** Payload keys, in order, without `payloadOmitted` (spec R4). */
export const PAYLOAD_KEYS = [
  'collectionName',
  'recordId',
  'changeType',
  'data',
  'previousData',
  'changedFields',
  'containsMaskedFields',
  'ownerScoped',
];

export const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
export const UUID_V7 = /^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;

function sorted(keys: readonly string[]): string[] {
  return [...keys].sort();
}

/**
 * Checks what every record event must carry (spec R3, R4, R11, R27): the envelope and payload
 * keys, the subject's tenant and collection, and the de-duplication and tenant headers. Keys
 * are compared as sets; the key order is pinned on kn by the envelope golden unit test.
 */
export function expectRecordEvent(message: Captured, tenantId: string, collection: string): void {
  expect(message.subject).toBe(`${RECORD_SUBJECT_PREFIX}.${tenantId}.${collection}`);
  expect(sorted(Object.keys(message.body))).toEqual(sorted(ENVELOPE_KEYS));
  expect(String(message.body.eventId)).toMatch(UUID);
  expect(message.body.tenantId).toBe(tenantId);
  expect(['record.created', 'record.updated', 'record.deleted']).toContain(message.body.eventType);
  expect(typeof message.body.timestamp).toBe('string');
  expect(Number.isNaN(Date.parse(String(message.body.timestamp)))).toBe(false);
  expect(String(message.body.timestamp)).toMatch(/Z$/);
  const payload = payloadOf(message);
  const omitted = payload.payloadOmitted === true;
  const expectedKeys = omitted ? PAYLOAD_KEYS.filter((key) => key !== 'data' && key !== 'previousData') : PAYLOAD_KEYS;
  expect(sorted(Object.keys(payload).filter((key) => key !== 'payloadOmitted'))).toEqual(sorted(expectedKeys));
  if ('payloadOmitted' in payload) {
    expect(payload.payloadOmitted, 'payloadOmitted appears only when true').toBe(true);
  }
  expect(payload.collectionName).toBe(collection);
  expect(['CREATED', 'UPDATED', 'DELETED']).toContain(payload.changeType);
  expect(header(message, 'Nats-Msg-Id')).toBe(message.body.eventId);
  expect(header(message, 'X-Tenant-Id')).toBe(tenantId);
}

/** The payload's `changeType`, or "?" for a message without one. */
export function changeTypeOf(message: Captured): string {
  const payload = message.body.payload;
  return isRecord(payload) ? String(payload.changeType) : '?';
}

export function range(count: number): number[] {
  return Array.from({ length: count }, (_, index) => index);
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
