/**
 * Slice p9/06's helpers (kn-dev/specs/p9/06-async-and-module-surfaces.md): flows, schedules,
 * approvals, bulk jobs, kn-files, kn-mcp and the audit log, read from a binding below the root.
 * Not a test file. Self-contained: the suite never imports another suite's runtime, so the few
 * calls copied from the automation and platform-modules suites are written again here.
 *
 * Each case builds slice 03's world (support/reach.ts): root → A → {A1, A2}, root → B, and a person
 * holding System Administrator at A and A1, signed in at each (`atA`, `atA1`).
 */
import { expect, type APIRequestContext } from '@playwright/test';
import { createHash, randomBytes } from 'node:crypto';

import { admin, call, isRecord, resourceOf, resourcesOf, RUN, sleep, type ApiResult, type Client, type Resource } from './org-tree';
import type { Collection } from './reach';
import { registerSecret } from './run-secrets';

/** How long a case waits for a run, a job or a bulk job to end. */
export const RUN_WAIT_MS = Number(process.env.RUN_WAIT_MS ?? '60000');

export const FINAL_RUN_STATUSES = ['SUCCEEDED', 'FAILED', 'CANCELLED'] as const;
export const FINAL_JOB_STATUSES = ['SUCCEEDED', 'FAILED', 'SKIPPED', 'CANCELLED'] as const;
export const FINAL_BULK_STATUSES = ['COMPLETED', 'FAILED', 'CANCELLED'] as const;

/** Spec R4's error name and its reasons. */
export const ORG_CONTEXT_ENDED = 'Flow.OrgContextEnded';
export const RUN_AS_OUT_OF_REACH = 'Flow.RunAsOutOfReach';

export function show(result: ApiResult): string {
  return `${result.status} ${JSON.stringify(result.body)}`;
}

let counter = 0;
export function uniqueName(prefix: string): string {
  counter += 1;
  return `${prefix}-${RUN}-${counter}`;
}

/** Reads until `accept` holds or `waitMs` passes; returns the last read. */
export async function poll<T>(read: () => Promise<T>, accept: (value: T) => boolean, waitMs = RUN_WAIT_MS): Promise<T> {
  const deadline = Date.now() + waitMs;
  let last = await read();
  while (!accept(last) && Date.now() < deadline) {
    await sleep(250);
    last = await read();
  }
  return last;
}

export function relatedId(resource: Resource, name: string): string | null {
  const data = resource.relationships?.[name]?.data;
  return isRecord(data) && typeof data.id === 'string' ? data.id : null;
}

async function ownEmail(request: APIRequestContext, client: Client): Promise<string> {
  const me = await call(request, client, 'GET', '/api/me');
  expect(me.status, show(me)).toBe(200);
  return String(resourceOf(me).attributes.email);
}

export { ownEmail };

// ---------------------------------------------------------------------------------------------
// Flows (spec R9–R20)
// ---------------------------------------------------------------------------------------------

/** A definition that runs `record.query` on `collection` and keeps the page at `$.result`. */
export function queryDefinition(collection: Collection): Record<string, unknown> {
  return {
    startAt: 'Query',
    states: {
      Query: {
        type: 'task',
        tool: 'record.query',
        parameters: { collection: collection.name, fields: ['name'], sort: ['name'], pageSize: 200 },
        resultPath: '$.result',
        end: true,
      },
    },
  };
}

/** A definition that updates `$.input.id` in `collection` (sets `name` to `touched`). */
export function updateDefinition(collection: Collection): Record<string, unknown> {
  return {
    startAt: 'Touch',
    states: {
      Touch: {
        type: 'task',
        tool: 'record.update',
        parameters: { collection: collection.name, 'id.$': '$.input.id', attributes: { name: 'touched' } },
        resultPath: '$.result',
        end: true,
      },
    },
  };
}

/** A definition that waits for the signal `go`, then queries `collection`. */
export function waitThenQuery(collection: Collection): Record<string, unknown> {
  const query = queryDefinition(collection).states as Record<string, Record<string, unknown>>;
  return {
    startAt: 'Wait',
    states: {
      Wait: { type: 'wait', signal: { name: 'go' }, resultPath: '$.answer', next: 'Query' },
      Query: query.Query,
    },
  };
}

/** POST /api/flows as tenant A's admin (a root binding: flows are written at the root, R35). */
export function postFlow(request: APIRequestContext, attributes: Record<string, unknown>): Promise<ApiResult> {
  return call(request, admin, 'POST', '/api/flows', {
    data: {
      type: 'flows',
      attributes: {
        name: uniqueName('acc-p906-flow'),
        displayName: 'P9.06 flow',
        active: true,
        trigger: { type: 'manual', config: {} },
        ...attributes,
      },
    },
  });
}

export async function createFlow(request: APIRequestContext, attributes: Record<string, unknown>): Promise<Resource> {
  const created = await postFlow(request, attributes);
  expect(created.status, show(created)).toBe(201);
  return resourceOf(created);
}

export async function deleteFlow(request: APIRequestContext, id: string): Promise<void> {
  await call(request, admin, 'DELETE', `/api/flows/${id}`);
}

export function launch(request: APIRequestContext, client: Client, flowId: string, input: unknown = {}): Promise<ApiResult> {
  return call(request, client, 'POST', '/api/flow-runs', {
    data: { type: 'flow-runs', attributes: { input }, relationships: { flow: { data: { type: 'flows', id: flowId } } } },
  });
}

export async function launched(request: APIRequestContext, client: Client, flowId: string, input: unknown = {}): Promise<string> {
  const result = await launch(request, client, flowId, input);
  expect(result.status, show(result)).toBe(201);
  return resourceOf(result).id;
}

/** Reads a run as `client` until its status is one of `statuses`; returns it. */
export async function runIn(
  request: APIRequestContext,
  client: Client,
  runId: string,
  statuses: readonly string[] = FINAL_RUN_STATUSES,
): Promise<Resource> {
  const last = await poll(
    () => call(request, client, 'GET', `/api/flow-runs/${runId}`),
    (result) => result.status === 200 && statuses.includes(String(resourceOf(result).attributes.status)),
  );
  expect(last.status, show(last)).toBe(200);
  const run = resourceOf(last);
  expect(statuses, JSON.stringify(run.attributes)).toContain(String(run.attributes.status));
  return run;
}

/** The names a `record.query` run read, sorted. */
export function namesRead(run: Resource): string[] {
  const output = isRecord(run.attributes.output) ? run.attributes.output : {};
  const result = isRecord(output.result) ? output.result : {};
  const records = Array.isArray(result.records) ? (result.records as Resource[]) : [];
  return records.map((record) => String(record.attributes.name)).sort();
}

export function errorOf(run: Resource): { name?: string; reason?: string } {
  const error = run.attributes.error;
  if (!isRecord(error)) return {};
  const details = isRecord(error.details) ? error.details : {};
  return {
    name: typeof error.name === 'string' ? error.name : undefined,
    reason: typeof details.reason === 'string' ? details.reason : undefined,
  };
}

/** The runs of `flowId` as `client` sees them. */
export async function runsOf(request: APIRequestContext, client: Client, flowId: string): Promise<Resource[]> {
  const result = await call(request, client, 'GET', `/api/flow-runs?filter[flow]=${flowId}&page[size]=200`);
  expect(result.status, show(result)).toBe(200);
  return resourcesOf(result);
}

/** Polls the runs of `flowId` (as the admin) until `count` exist; returns them. */
export async function runsStarted(request: APIRequestContext, flowId: string, count: number): Promise<Resource[]> {
  const last = await poll(
    () => runsOf(request, admin, flowId),
    (runs) => runs.length >= count,
  );
  expect(last.length, `runs of ${flowId}`).toBe(count);
  return last;
}

export function postSignal(request: APIRequestContext, client: Client, runId: string, name = 'go'): Promise<ApiResult> {
  return call(request, client, 'POST', '/api/flow-signals', {
    data: { type: 'flow-signals', attributes: { name }, relationships: { run: { data: { type: 'flow-runs', id: runId } } } },
  });
}

// ---------------------------------------------------------------------------------------------
// Schedules (spec R21–R25)
// ---------------------------------------------------------------------------------------------

export function postSchedule(request: APIRequestContext, attributes: Record<string, unknown>): Promise<ApiResult> {
  return call(request, admin, 'POST', '/api/scheduled-jobs', {
    data: {
      type: 'scheduled-jobs',
      attributes: { name: uniqueName('acc-p906-job'), cron: '17 3 * * *', timeZone: 'UTC', active: false, ...attributes },
    },
  });
}

export async function deleteSchedule(request: APIRequestContext, id: string): Promise<void> {
  await call(request, admin, 'DELETE', `/api/scheduled-jobs/${id}`);
}

/** Runs a scheduled job now and waits for its job run to end; returns the job run. */
export async function runScheduleNow(request: APIRequestContext, jobId: string): Promise<Resource> {
  const started = await call(request, admin, 'POST', '/api/job-runs', {
    data: { type: 'job-runs', attributes: {}, relationships: { scheduledJob: { data: { type: 'scheduled-jobs', id: jobId } } } },
  });
  expect(started.status, show(started)).toBe(201);
  const id = resourceOf(started).id;
  const last = await poll(
    () => call(request, admin, 'GET', `/api/job-runs/${id}`),
    (result) => result.status === 200 && (FINAL_JOB_STATUSES as readonly unknown[]).includes(resourceOf(result).attributes.status),
  );
  expect(last.status, show(last)).toBe(200);
  return resourceOf(last);
}

// ---------------------------------------------------------------------------------------------
// Approvals (spec R26–R29)
// ---------------------------------------------------------------------------------------------

/** Adds a system-maintained STRING `stage` to `collection` (an approval's field updates need one). */
export async function addStageField(request: APIRequestContext, collection: Collection): Promise<void> {
  const result = await call(request, admin, 'POST', '/api/fields', {
    data: {
      type: 'fields',
      attributes: { name: 'stage', displayName: 'stage', fieldType: 'STRING', systemMaintained: true },
      relationships: { collectionId: { data: { type: 'collections', id: collection.id } } },
    },
  });
  expect(result.status, show(result)).toBe(201);
}

/** An approval process on `collection` whose one step's approver is `email`. */
export async function createProcess(request: APIRequestContext, collection: Collection, email: string): Promise<string> {
  const result = await call(request, admin, 'POST', '/api/approval-processes', {
    data: {
      type: 'approval-processes',
      attributes: {
        name: uniqueName('acc-p906-approval'),
        displayName: 'P9.06 approval',
        collection: collection.name,
        fieldUpdates: {
          submit: [{ field: 'stage', value: 'Submitted' }],
          approve: [{ field: 'stage', value: 'Approved' }],
          reject: [{ field: 'stage', value: 'Rejected' }],
          recall: [{ field: 'stage', value: 'Recalled' }],
        },
        steps: [{ name: 'one', approvers: [{ user: email }] }],
      },
    },
  });
  expect(result.status, show(result)).toBe(201);
  return resourceOf(result).id;
}

export async function deleteProcess(request: APIRequestContext, id: string): Promise<void> {
  await call(request, admin, 'DELETE', `/api/approval-processes/${id}`);
}

/** Submits `recordId` as the admin; returns the request. */
export async function submit(request: APIRequestContext, collection: Collection, recordId: string): Promise<Resource> {
  const result = await call(request, admin, 'POST', '/api/approval-requests', {
    data: { type: 'approval-requests', attributes: {}, relationships: { record: { data: { type: collection.name, id: recordId } } } },
  });
  expect(result.status, show(result)).toBe(201);
  return resourceOf(result);
}

/** The assignments of request `requestId`, as the admin sees them. */
export async function assignmentsOfRequest(request: APIRequestContext, requestId: string): Promise<Resource[]> {
  const result = await poll(
    () => call(request, admin, 'GET', `/api/approval-assignments?filter[request][eq]=${requestId}`),
    (read) => read.status === 200 && resourcesOf(read).length > 0,
  );
  expect(result.status, show(result)).toBe(200);
  return resourcesOf(result);
}

export function decide(request: APIRequestContext, client: Client, assignmentId: string, status: 'APPROVED' | 'REJECTED'): Promise<ApiResult> {
  return call(request, client, 'PATCH', `/api/approval-assignments/${assignmentId}`, {
    data: { type: 'approval-assignments', id: assignmentId, attributes: { status } },
  });
}

// ---------------------------------------------------------------------------------------------
// Bulk jobs (spec R30, R31)
// ---------------------------------------------------------------------------------------------

export function csvFile(text: string): Record<string, string> {
  return { name: 'rows.csv', mediaType: 'text/csv', content: Buffer.from(text, 'utf8').toString('base64') };
}

export function postBulk(request: APIRequestContext, client: Client, attributes: Record<string, unknown>): Promise<ApiResult> {
  return call(request, client, 'POST', '/api/bulk-jobs', { data: { type: 'bulk-jobs', attributes } });
}

export async function finishedBulk(request: APIRequestContext, client: Client, id: string): Promise<Resource> {
  const last = await poll(
    () => call(request, client, 'GET', `/api/bulk-jobs/${id}`),
    (result) => result.status === 200 && (FINAL_BULK_STATUSES as readonly unknown[]).includes(resourceOf(result).attributes.status),
  );
  expect(last.status, show(last)).toBe(200);
  return resourceOf(last);
}

export async function bulkResults(request: APIRequestContext, client: Client, id: string): Promise<Resource[]> {
  const result = await call(request, client, 'GET', `/api/bulk-jobs/${id}/results?page[size]=100`);
  expect(result.status, show(result)).toBe(200);
  return resourcesOf(result);
}

export function errorCodesOf(result: Resource): string[] {
  const errors = result.attributes.errors;
  return Array.isArray(errors) ? errors.map((error) => String((error as Record<string, unknown>).code)) : [];
}

// ---------------------------------------------------------------------------------------------
// kn-files (spec R50–R53)
// ---------------------------------------------------------------------------------------------

export const ATTACHMENTS = '/modules/kn-files/attachments';

/** A one-pixel PNG header with random bytes after it: sniffs as image/png. */
export const PNG = Buffer.concat([
  Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
  Buffer.from('0000000d49484452000000010000000108060000001f15c489', 'hex'),
  randomBytes(64),
]);

export function listAttachments(request: APIRequestContext, client: Client, collection: Collection, record: string): Promise<ApiResult> {
  const query = `filter[collection]=${encodeURIComponent(collection.name)}&filter[record]=${encodeURIComponent(record)}`;
  return call(request, client, 'GET', `${ATTACHMENTS}?${query}`);
}

/** Whether kn-files serves this tenant: the admin lists a real record's attachments. */
export async function filesServed(request: APIRequestContext, collection: Collection, record: string): Promise<boolean> {
  return (await listAttachments(request, admin, collection, record)).status === 200;
}

/** Creates, uploads and completes an attachment of `record` as the admin; returns its id. */
export async function storedAttachment(request: APIRequestContext, collection: Collection, record: string): Promise<string> {
  const created = await call(request, admin, 'POST', ATTACHMENTS, {
    data: {
      type: 'attachments',
      attributes: {
        collection: collection.name,
        record,
        name: 'photo.png',
        size: PNG.length,
        declaredType: 'image/png',
        sha256: createHash('sha256').update(PNG).digest('hex'),
      },
    },
  });
  expect(created.status, show(created)).toBe(201);
  const id = resourceOf(created).id;
  // kn-files answers the upload link in the resource's `meta` (JSON:API resource meta).
  const data = isRecord(created.body.data) ? created.body.data : {};
  const meta = isRecord(data.meta) ? data.meta : isRecord(created.body.meta) ? created.body.meta : {};
  const upload = isRecord(meta.upload) ? meta.upload : {};
  const headers = isRecord(upload.headers) ? (upload.headers as Record<string, string>) : {};
  expect(typeof upload.url, 'meta.upload.url is a string').toBe('string');
  registerSecret(String(upload.url));
  const put = await request.fetch(String(upload.url), { method: 'PUT', headers, data: PNG, failOnStatusCode: false, maxRedirects: 0 });
  expect(put.status(), 'the upload is stored').toBe(200);
  const done = await call(request, admin, 'POST', `${ATTACHMENTS}/${id}/completions`);
  expect(done.status, show(done)).toBe(200);
  return id;
}

/** A download link of attachment `id` as `client`; a link it answers is registered as a run secret. */
export async function downloadLink(request: APIRequestContext, client: Client, id: string): Promise<ApiResult> {
  const result = await call(request, client, 'POST', `${ATTACHMENTS}/${id}/download-links`);
  const data = isRecord(result.body.data) ? result.body.data : {};
  const attributes = isRecord(data.attributes) ? data.attributes : {};
  if (typeof attributes.url === 'string') registerSecret(attributes.url);
  return result;
}

// ---------------------------------------------------------------------------------------------
// kn-mcp (spec R54, R55)
// ---------------------------------------------------------------------------------------------

const MCP_PROTOCOL = '2025-11-25';

/** Whether kn-mcp is installed and enabled in the tenant. */
export async function mcpServed(request: APIRequestContext): Promise<boolean> {
  const listed = await call(request, admin, 'GET', '/api/tenant-modules?filter%5BmoduleId%5D=kn-mcp');
  if (listed.status !== 200) return false;
  return resourcesOf(listed).some((install) => install.attributes.moduleId === 'kn-mcp' && install.attributes.enabled !== false);
}

let rpcId = 1;

/**
 * One JSON-RPC request to kn-mcp as `client`; returns the response message (SSE or JSON). `address`
 * is `/admin` for the admin address (spec p8/41 R14).
 */
export async function mcp(
  request: APIRequestContext,
  client: Client,
  method: string,
  params?: Record<string, unknown>,
  address: '' | '/admin' = '',
): Promise<Record<string, unknown>> {
  const message: Record<string, unknown> = { jsonrpc: '2.0', id: rpcId++, method };
  if (params !== undefined) message.params = params;
  const response = await request.fetch(`${client.base}/modules/kn-mcp${address}`, {
    method: 'POST',
    headers: {
      Accept: 'application/json, text/event-stream',
      'Content-Type': 'application/json',
      'MCP-Protocol-Version': MCP_PROTOCOL,
      Authorization: `Bearer ${client.token}`,
    },
    data: Buffer.from(JSON.stringify(message), 'utf8'),
    failOnStatusCode: false,
    maxRedirects: 0,
  });
  const text = await response.text();
  expect(response.status(), `${method}: ${text}`).toBe(200);
  const json = (response.headers()['content-type'] ?? '').startsWith('text/event-stream')
    ? text
        .split('\n')
        .filter((line) => line.startsWith('data:'))
        .map((line) => line.slice(5).trim())
        .join('')
    : text;
  const parsed: unknown = JSON.parse(json);
  expect(isRecord(parsed), text).toBe(true);
  return parsed as Record<string, unknown>;
}

export async function toolNames(request: APIRequestContext, client: Client, address: '' | '/admin' = ''): Promise<string[]> {
  const answer = await mcp(request, client, 'tools/list', undefined, address);
  const result = isRecord(answer.result) ? answer.result : {};
  const tools = Array.isArray(result.tools) ? result.tools : [];
  return tools.map((tool) => String((tool as Record<string, unknown>).name)).sort();
}

/** The text of a `tools/call` result's first content block, parsed as JSON. */
export async function callTool(request: APIRequestContext, client: Client, name: string, args: Record<string, unknown>): Promise<unknown> {
  const answer = await mcp(request, client, 'tools/call', { name, arguments: args });
  const result = isRecord(answer.result) ? answer.result : {};
  expect(result.isError, JSON.stringify(answer)).not.toBe(true);
  if (result.structuredContent !== undefined) return result.structuredContent;
  const content = Array.isArray(result.content) ? (result.content as Record<string, unknown>[]) : [];
  return JSON.parse(String(content[0]?.text ?? 'null'));
}

// ---------------------------------------------------------------------------------------------
// The audit log (spec R56–R60)
// ---------------------------------------------------------------------------------------------

/** The tenant's audit events of `eventType` since `since` (ISO), newest first, as the admin. */
export async function auditEvents(request: APIRequestContext, eventType: string, since: string): Promise<Resource[]> {
  const query = `filter[eventType][eq]=${encodeURIComponent(eventType)}&filter[occurredAt][gte]=${encodeURIComponent(since)}&sort=-occurredAt&page[size]=100`;
  const result = await call(request, admin, 'GET', `/api/audit-events?${query}`);
  expect(result.status, show(result)).toBe(200);
  return resourcesOf(result);
}

/** Polls the audit log until an event of `eventType` since `since` matches `accept`; returns it or null. */
export async function auditEvent(
  request: APIRequestContext,
  eventType: string,
  since: string,
  accept: (event: Resource) => boolean,
): Promise<Resource | null> {
  const events = await poll(
    () => auditEvents(request, eventType, since),
    (found) => found.some(accept),
    15_000,
  );
  return events.find(accept) ?? null;
}

export const ANCESTOR_READ = 'records.ancestor-read';
