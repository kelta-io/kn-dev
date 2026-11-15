/**
 * P4.04 helpers: a fixture module with actions, jobs, settings and credential reads; flows and job
 * runs that call it; module tasks, heartbeats, credential reads and health checks (spec
 * kn-dev/specs/p4/04-invocation.md). Not a test file. Tokens are never printed: every token a case
 * sends is registered as a run secret.
 *
 * An action call reaches the fixture at `{base URL}/actions/{key}`, a job call at
 * `{base URL}/jobs/{key}` and a health probe at `{base URL}/health` (spec C4, C17, C30), so a case
 * serves those paths in its install's space.
 */
import { expect, type APIRequestContext } from '@playwright/test';

import { call, create, isRecord, resourceOf, show, uniqueName, until, update, type ApiResult, type Client, type Resource } from './api';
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
import { principalTokenOf } from './module-call';
import type { FixtureResponse, FixtureSpace, ModuleFixture, RecordedRequest } from './module-fixture.mjs';
import { moduleId, type Json, type Published, type TreeFile } from './modules';
import { principalClient } from './principals';

export const TASKS = '/api/module-tasks';
export const HEARTBEATS = '/api/module-task-heartbeats';
export const CREDENTIAL_READS = '/api/module-credential-reads';
export const HEALTH_CHECKS = '/api/tenant-module-health-checks';
export const SETTINGS_FILE = 'module-settings.json';

/** How long a case waits for a run, a job run or a health change. */
export const RUN_WAIT_MS = 90_000;

const FINAL_RUN = ['SUCCEEDED', 'FAILED', 'CANCELLED'];
const FINAL_JOB = ['SUCCEEDED', 'FAILED', 'SKIPPED', 'CANCELLED'];

// ---------------------------------------------------------------------------------------------
// The package (spec C1, C15, C16, C19)
// ---------------------------------------------------------------------------------------------

/** `records/<type>.json` holding `rows` (spec p4/03 C6). */
export function recordsFile(type: string, rows: readonly Json[]): TreeFile {
  return { path: `records/${type}.json`, content: `${JSON.stringify({ collection: type, records: rows }, null, 2)}\n` };
}

/** The `flow-tools` and `job-types` key of a module's action or job (spec C1, C15). */
export function qualified(id: string, key: string): string {
  return `${id}.${key}`;
}

/** One manifest `actions[]` entry (spec p4/01 Annex A; `permission` is spec C7's). */
export interface ActionEntry {
  readonly key: string;
  readonly timeoutMs?: number;
  readonly async?: { readonly maxDurationSeconds: number };
  readonly permission?: string;
}

/** One manifest `jobs[]` entry. */
export interface JobEntry {
  readonly key: string;
  readonly timeoutMs?: number;
}

const OPEN_OBJECT: Json = { type: 'object' };

/** The package `flow-tools` row of `action` (spec C1). */
export function toolRow(id: string, key: string, extra: Json = {}): Json {
  return {
    key: qualified(id, key),
    displayName: `Acceptance ${key}`,
    kind: 'module',
    owner: `module:${id}`,
    inputSchema: OPEN_OBJECT,
    outputSchema: OPEN_OBJECT,
    errors: [],
    ...extra,
  };
}

/** The package `job-types` row of `job` (spec C15). */
export function jobTypeRow(id: string, key: string, extra: Json = {}): Json {
  return {
    key: qualified(id, key),
    displayName: `Acceptance ${key}`,
    description: 'A job the cases make.',
    owner: `module:${id}`,
    scopes: ['tenant'],
    runsAs: 'system',
    parametersSchema: OPEN_OBJECT,
    outputSchema: OPEN_OBJECT,
    timeoutSeconds: 30,
    retry: { maxAttempts: 1, backoffSeconds: 1 },
    ...extra,
  };
}

/** One definition of `module-settings.json` (spec C19; kn-protocol `module-settings.v1` requires `displayName`). */
export interface SettingDefinition {
  readonly key: string;
  readonly displayName: string;
  readonly schema: Json;
  readonly default: unknown;
}

/** `module-settings.json` holding `settings` (anything, so a case can write an invalid file). */
export function settingsFile(settings: readonly unknown[]): TreeFile {
  return { path: SETTINGS_FILE, content: `${JSON.stringify({ formatVersion: 1, settings }, null, 2)}\n` };
}

/** What a case's module declares. Every list defaults to empty. */
export interface ModuleSpec {
  /** The fixture space the module is served from; its URL is the module's base URL. */
  readonly space: FixtureSpace;
  /** The module id (default: a fresh `acc-…`); a case that names keys by it makes it first. */
  readonly id?: string;
  readonly actions?: readonly ActionEntry[];
  readonly jobs?: readonly JobEntry[];
  /** The package's `flow-tools` rows (default: `toolRow` of each action). */
  readonly tools?: readonly Json[];
  /** The package's `job-types` rows (default: `jobTypeRow` of each job). */
  readonly jobTypes?: readonly Json[];
  /** The package's `scheduled-jobs` rows. */
  readonly schedules?: readonly Json[];
  /** The package's `permissions` rows (a permission the module defines, spec p4/03 C7). */
  readonly permissions?: readonly Json[];
  readonly settings?: readonly SettingDefinition[];
  /** The manifest's `credentials` (spec C23). */
  readonly credentials?: readonly { readonly key: string; readonly type: string }[];
  /** The manifest's `egress.hosts`. */
  readonly egress?: readonly string[];
  readonly grants?: readonly ObjectGrant[];
  readonly system?: readonly string[];
}

/** Publishes the module `declared` describes, its base URL at `declared.space`. */
export function publishInvocation(fixture: ModuleFixture, declared: ModuleSpec): Published {
  const id = declared.id ?? moduleId();
  const actions = declared.actions ?? [];
  const jobs = declared.jobs ?? [];
  const files: TreeFile[] = [];
  const tools = declared.tools ?? actions.map((action) => toolRow(id, action.key));
  const jobTypes = declared.jobTypes ?? jobs.map((job) => jobTypeRow(id, job.key));
  if (tools.length > 0) files.push(recordsFile('flow-tools', tools));
  if (jobTypes.length > 0) files.push(recordsFile('job-types', jobTypes));
  if ((declared.schedules ?? []).length > 0) files.push(recordsFile('scheduled-jobs', declared.schedules ?? []));
  if ((declared.permissions ?? []).length > 0) files.push(recordsFile('permissions', declared.permissions ?? []));
  if (declared.settings !== undefined) files.push(settingsFile(declared.settings));
  return publishWithBaseUrl(fixture, declared.space, {
    id,
    packageFiles: files,
    manifest: (manifest) => ({
      ...manifest,
      permissions: permissionsOf(declared.grants ?? [], declared.system ?? []),
      ...(actions.length > 0 ? { actions } : {}),
      ...(jobs.length > 0 ? { jobs } : {}),
      ...(declared.credentials !== undefined ? { credentials: declared.credentials } : {}),
      ...(declared.egress !== undefined ? { egress: { hosts: declared.egress } } : {}),
    }),
  });
}

/** Installs the module `declared` describes by URL, with consent; waits until it is active. */
export async function installInvocation(
  request: APIRequestContext,
  client: Client,
  fixture: ModuleFixture,
  declared: ModuleSpec,
): Promise<FixtureInstall> {
  declared.space.serve('lifecycle', ACKNOWLEDGE);
  const published = publishInvocation(fixture, declared);
  const versionId = await storeVersion(request, client, published);
  const installId = await installVersion(request, client, versionId);
  const install = await awaitInstall(request, client, installId, (a) => a.status === 'active' && noticesSettled(a));
  const principalId = relatedId(install, 'principal');
  expect(principalId, `install ${installId} names no principal`).not.toBeNull();
  return { installId, moduleId: published.id, principalId: principalId as string, space: declared.space, versionId };
}

// ---------------------------------------------------------------------------------------------
// What the module received and answers (spec C4, C5, C17, C30)
// ---------------------------------------------------------------------------------------------

/** A JSON answer of the module. */
export function answer(body: unknown, status = 200): FixtureResponse {
  return { status, contentType: 'application/json', body: JSON.stringify(body) };
}

/** `200 {"output": output}` (spec C5). */
export function output(value: Json): FixtureResponse {
  return answer({ output: value });
}

/** `200 {"status": "ok"}` (spec C30). */
export const HEALTHY: FixtureResponse = answer({ status: 'ok' });

function received(space: FixtureSpace, method: string, relative: string): RecordedRequest[] {
  const path = `${space.prefix}${relative}`;
  return space.requests().filter((request) => request.method === method && request.path === path);
}

/** The calls of action `key` that `space` received, oldest first. */
export function actionCallsOf(space: FixtureSpace, key: string): RecordedRequest[] {
  return received(space, 'POST', `actions/${key}`);
}

/** The calls of job `key` that `space` received, oldest first. */
export function jobCallsOf(space: FixtureSpace, key: string): RecordedRequest[] {
  return received(space, 'POST', `jobs/${key}`);
}

/** The health probes `space` received, oldest first. */
export function healthCallsOf(space: FixtureSpace): RecordedRequest[] {
  return received(space, 'GET', 'health');
}

/** A received call's JSON body, or `{}`. */
export function bodyOf(call_: RecordedRequest): Json {
  try {
    const parsed: unknown = JSON.parse(call_.body.toString('utf8'));
    return isRecord(parsed) ? parsed : {};
  } catch {
    return {};
  }
}

/** Waits until `read` returns more than `after` calls; returns them. */
export async function awaitCalls(read: () => RecordedRequest[], after = 0, timeoutMs = RUN_WAIT_MS): Promise<RecordedRequest[]> {
  const calls = await until(async () => read(), (found) => found.length > after, timeoutMs);
  expect(calls.length, `calls after ${after}`).toBeGreaterThan(after);
  return calls;
}

/** A client that calls `client`'s tenant with the principal token `call_` carried. */
export function principalOf(client: Client, call_: RecordedRequest): Client {
  const token = principalTokenOf(call_);
  expect(token, 'the call carries Kn-Access-Token').not.toBeNull();
  return principalClient(client.base, token as string);
}

// ---------------------------------------------------------------------------------------------
// Flows that call an action (specs p3/02, p3/03)
// ---------------------------------------------------------------------------------------------

export interface TaskOptions {
  readonly parameters?: Json;
  readonly timeoutSeconds?: number;
  readonly retry?: readonly Json[];
  /** Error names a catch takes to the `Caught` state, the error at `$.caught`. */
  readonly catchErrors?: readonly string[];
}

/** A definition with one task `Call` of `tool`, its result at `$.result`. */
export function taskFlow(tool: string, options: TaskOptions = {}): Json {
  const task: Record<string, unknown> = {
    type: 'task',
    tool,
    parameters: options.parameters ?? { 'greeting.$': '$.input.greeting' },
    resultPath: '$.result',
    end: true,
  };
  if (options.timeoutSeconds !== undefined) task.timeoutSeconds = options.timeoutSeconds;
  if (options.retry !== undefined) task.retry = options.retry;
  const states: Record<string, unknown> = { Call: task };
  if (options.catchErrors !== undefined) {
    task.catch = [{ errorEquals: [...options.catchErrors], resultPath: '$.caught', next: 'Caught' }];
    states.Caught = { type: 'succeed' };
  }
  return { startAt: 'Call', states };
}

/** Creates an active manual flow with `definition`; asserts 201. */
export async function createFlow(request: APIRequestContext, client: Client, definition: Json): Promise<Resource> {
  const created = await create(request, client, '/api/flows', 'flows', {
    name: uniqueName('acc-flow').replace(/_/g, '-'),
    displayName: 'Acceptance flow',
    active: true,
    trigger: { type: 'manual', config: {} },
    definition,
  });
  expect(created.status, show(created)).toBe(201);
  return resourceOf(created);
}

export async function deleteFlow(request: APIRequestContext, client: Client, id: string | null): Promise<void> {
  if (id !== null) await call(request, client, 'DELETE', `/api/flows/${id}`);
}

/** Launches `flowId` with `input`; asserts 201; returns the run id. */
export async function launched(request: APIRequestContext, client: Client, flowId: string, input: unknown = { greeting: 'hi' }): Promise<string> {
  const result = await create(request, client, '/api/flow-runs', 'flow-runs', { input }, {
    flow: { data: { type: 'flows', id: flowId } },
  });
  expect(result.status, show(result)).toBe(201);
  return resourceOf(result).id;
}

/** Reads a run until its status is one of `statuses` (default: final); returns it. */
export async function runIn(
  request: APIRequestContext,
  client: Client,
  runId: string,
  statuses: readonly string[] = FINAL_RUN,
): Promise<Resource> {
  const last = await until(
    () => call(request, client, 'GET', `/api/flow-runs/${runId}`),
    (result) => result.status === 200 && statuses.includes(String(resourceOf(result).attributes.status)),
    RUN_WAIT_MS,
  );
  expect(last.status, show(last)).toBe(200);
  expect(statuses, show(last)).toContain(resourceOf(last).attributes.status);
  return resourceOf(last);
}

/** Creates a flow of one task of `tool`, launches it and returns the final run; deletes the flow. */
export async function runTask(
  request: APIRequestContext,
  client: Client,
  tool: string,
  options: TaskOptions = {},
  input: unknown = { greeting: 'hi' },
): Promise<Resource> {
  const flow = await createFlow(request, client, taskFlow(tool, options));
  try {
    return await runIn(request, client, await launched(request, client, flow.id, input));
  } finally {
    await deleteFlow(request, client, flow.id);
  }
}

export function cancelRun(request: APIRequestContext, client: Client, runId: string): Promise<ApiResult> {
  return update(request, client, `/api/flow-runs/${runId}`, 'flow-runs', runId, { status: 'CANCELLED' });
}

/** A member of a final run's `output`. */
export function outputMember(run: Resource, name: string): unknown {
  const value = run.attributes.output;
  return isRecord(value) ? value[name] : undefined;
}

/** The error name of a failed run, or of what its catch took to `$.caught`. */
export function errorNameOf(run: Resource): string | undefined {
  const error = run.attributes.error;
  if (isRecord(error) && typeof error.name === 'string') return error.name;
  const caught = outputMember(run, 'caught');
  if (!isRecord(caught)) return undefined;
  const name = caught.name ?? caught.Error ?? caught.error;
  return typeof name === 'string' ? name : undefined;
}

// ---------------------------------------------------------------------------------------------
// Scheduled jobs and job runs (spec p3/01)
// ---------------------------------------------------------------------------------------------

/** Creates a scheduled job of `jobType` that no slot runs in a case's time; asserts 201. */
export async function createSchedule(request: APIRequestContext, client: Client, jobType: string, parameters: Json = {}): Promise<Resource> {
  const created = await create(request, client, '/api/scheduled-jobs', 'scheduled-jobs', {
    name: uniqueName('acc-job').replace(/_/g, '-'),
    jobType,
    parameters,
    cron: '17 3 1 1 *',
    timeZone: 'UTC',
  });
  expect(created.status, show(created)).toBe(201);
  return resourceOf(created);
}

export async function deleteSchedule(request: APIRequestContext, client: Client, id: string | null): Promise<void> {
  if (id !== null) await call(request, client, 'DELETE', `/api/scheduled-jobs/${id}`);
}

/** Runs `jobId` now and reads the run until it is final; returns it. */
export async function ranNow(request: APIRequestContext, client: Client, jobId: string): Promise<Resource> {
  const queued = await create(request, client, '/api/job-runs', 'job-runs', {}, {
    scheduledJob: { data: { type: 'scheduled-jobs', id: jobId } },
  });
  expect(queued.status, show(queued)).toBe(201);
  const runId = resourceOf(queued).id;
  const last = await until(
    () => call(request, client, 'GET', `/api/job-runs/${runId}`),
    (result) => result.status === 200 && FINAL_JOB.includes(String(resourceOf(result).attributes.status)),
    RUN_WAIT_MS,
  );
  expect(last.status, show(last)).toBe(200);
  return resourceOf(last);
}

/** The tenant's scheduled jobs named `name`. */
export async function schedulesNamed(request: APIRequestContext, client: Client, name: string): Promise<Resource[]> {
  const listed = await call(request, client, 'GET', `/api/scheduled-jobs?filter[name][eq]=${encodeURIComponent(name)}`);
  expect(listed.status, show(listed)).toBe(200);
  const data = listed.body.data;
  return Array.isArray(data) ? (data.filter(isRecord) as unknown as Resource[]) : [];
}

// ---------------------------------------------------------------------------------------------
// Module tasks, credential reads, settings and health (spec C12, C14, C20, C24, C31, C32)
// ---------------------------------------------------------------------------------------------

/** `PATCH /api/module-tasks/{id}` with `attributes`; asserts nothing. */
export function completeTask(request: APIRequestContext, principal: Client, taskId: string, attributes: Json): Promise<ApiResult> {
  return update(request, principal, `${TASKS}/${taskId}`, 'module-tasks', taskId, attributes);
}

/** `POST /api/module-task-heartbeats` for `taskId`; asserts nothing. */
export function heartbeat(request: APIRequestContext, principal: Client, taskId: string): Promise<ApiResult> {
  return create(request, principal, HEARTBEATS, 'module-task-heartbeats', {}, {
    task: { data: { type: 'module-tasks', id: taskId } },
  });
}

/** The `task` member of an async action call's body (spec C10). */
export function taskOf(call_: RecordedRequest): { id: string; expiresAt: string } {
  const task = bodyOf(call_).task;
  expect(isRecord(task), 'an async call carries task').toBe(true);
  const { id, expiresAt } = task as Record<string, unknown>;
  expect(typeof id === 'string' && typeof expiresAt === 'string', JSON.stringify(task)).toBe(true);
  return { id: String(id), expiresAt: String(expiresAt) };
}

/** `POST /api/module-credential-reads` of `key`; asserts nothing. */
export function readCredential(request: APIRequestContext, principal: Client, key: string, purpose?: string): Promise<ApiResult> {
  return create(request, principal, CREDENTIAL_READS, 'module-credential-reads', purpose === undefined ? { key } : { key, purpose });
}

/** `PATCH /api/tenant-modules/{id}` with `settings` (spec C20); asserts nothing. */
export function patchSettings(request: APIRequestContext, client: Client, installId: string, settings: Json): Promise<ApiResult> {
  return update(request, client, `/api/tenant-modules/${installId}`, 'tenant-modules', installId, { settings });
}

/** `POST /api/tenant-module-health-checks` for `installId`; asserts nothing. */
export function checkHealth(request: APIRequestContext, client: Client, installId: string): Promise<ApiResult> {
  return create(request, client, HEALTH_CHECKS, 'tenant-module-health-checks', {}, {
    tenantModule: { data: { type: 'tenant-modules', id: installId } },
  });
}

/** Reads the install until its `health.state` is `state`; returns the `health` object. */
export async function awaitHealth(
  request: APIRequestContext,
  client: Client,
  installId: string,
  state: 'ok' | 'degraded',
): Promise<Record<string, unknown>> {
  const install = await awaitInstall(
    request,
    client,
    installId,
    (attributes) => isRecord(attributes.health) && attributes.health.state === state,
    RUN_WAIT_MS,
  );
  return install.attributes.health as Record<string, unknown>;
}
