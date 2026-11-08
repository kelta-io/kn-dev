/**
 * Helpers for the job and flow specs (specs p3/01–03). Not a test file.
 *
 * Config types are written through their generic routes: `/api/scheduled-jobs`, `/api/flows`,
 * `/api/flow-tools` (tenant subflow tools only). Runs are `/api/job-runs` and `/api/flow-runs`.
 */
import { expect, type APIRequestContext } from '@playwright/test';

import {
  RUN_WAIT_MS,
  call,
  create,
  isRecord,
  resourceOf,
  resourcesOf,
  show,
  uniqueName,
  until,
  type ApiResult,
  type Client,
  type Resource,
} from './api';

export const FINAL_JOB_STATUSES = ['SUCCEEDED', 'FAILED', 'SKIPPED', 'CANCELLED'] as const;
export const FINAL_RUN_STATUSES = ['SUCCEEDED', 'FAILED', 'CANCELLED'] as const;

/** The job type slice p3/01 ships: it bounds the job log. */
export const RETENTION_TYPE = 'core.job-runs.retention';

// ---------------------------------------------------------------------------------------------
// Scheduled jobs and job runs (spec p3/01).
// ---------------------------------------------------------------------------------------------

export function postScheduledJob(
  request: APIRequestContext,
  client: Client,
  attributes: Record<string, unknown>,
): Promise<ApiResult> {
  return create(request, client, '/api/scheduled-jobs', 'scheduled-jobs', {
    name: uniqueName('acc-job').replace(/_/g, '-'),
    jobType: RETENTION_TYPE,
    parameters: { dryRun: true, maxAgeDays: 60 },
    cron: '17 3 * * *',
    timeZone: 'UTC',
    ...attributes,
  });
}

/** Creates a scheduled job and returns its resource; asserts 201. */
export async function createScheduledJob(
  request: APIRequestContext,
  client: Client,
  attributes: Record<string, unknown> = {},
): Promise<Resource> {
  const created = await postScheduledJob(request, client, attributes);
  expect(created.status, show(created)).toBe(201);
  return resourceOf(created);
}

export async function deleteScheduledJob(request: APIRequestContext, client: Client, id: string): Promise<void> {
  await call(request, client, 'DELETE', `/api/scheduled-jobs/${id}`);
}

export function runNow(request: APIRequestContext, client: Client, jobId: string): Promise<ApiResult> {
  return create(request, client, '/api/job-runs', 'job-runs', {}, {
    scheduledJob: { data: { type: 'scheduled-jobs', id: jobId } },
  });
}

export async function jobRuns(request: APIRequestContext, client: Client, jobId: string): Promise<Resource[]> {
  const result = await call(request, client, 'GET', `/api/job-runs?filter[scheduledJob]=${jobId}&sort=-queuedAt`);
  expect(result.status, show(result)).toBe(200);
  return resourcesOf(result);
}

/** Reads a job run until it is final (or RUN_WAIT_MS passes); returns the last read. */
export async function finishedJobRun(request: APIRequestContext, client: Client, runId: string): Promise<Resource> {
  const last = await until(
    () => call(request, client, 'GET', `/api/job-runs/${runId}`),
    (result) => result.status === 200 && (FINAL_JOB_STATUSES as readonly unknown[]).includes(resourceOf(result).attributes.status),
    RUN_WAIT_MS,
  );
  expect(last.status, show(last)).toBe(200);
  return resourceOf(last);
}

// ---------------------------------------------------------------------------------------------
// Flows and flow runs (specs p3/02, p3/03).
// ---------------------------------------------------------------------------------------------

/** A definition that passes `result` through to `$.result` and succeeds. */
export function passThrough(result: Record<string, unknown> = { ok: true }): Record<string, unknown> {
  return {
    startAt: 'Done',
    states: { Done: { type: 'pass', result, resultPath: '$.result', end: true } },
  };
}

export function postFlow(
  request: APIRequestContext,
  client: Client,
  attributes: Record<string, unknown>,
): Promise<ApiResult> {
  return create(request, client, '/api/flows', 'flows', {
    name: uniqueName('acc-flow').replace(/_/g, '-'),
    displayName: 'Acceptance flow',
    active: true,
    trigger: { type: 'manual', config: {} },
    definition: passThrough(),
    ...attributes,
  });
}

/** Creates a flow and returns its resource; asserts 201. */
export async function createFlow(
  request: APIRequestContext,
  client: Client,
  attributes: Record<string, unknown>,
): Promise<Resource> {
  const created = await postFlow(request, client, attributes);
  expect(created.status, show(created)).toBe(201);
  return resourceOf(created);
}

export async function deleteFlow(request: APIRequestContext, client: Client, id: string): Promise<void> {
  await call(request, client, 'DELETE', `/api/flows/${id}`);
}

/** POST /api/flow-runs: launch `flowId` with `input`; asserts nothing. */
export function launch(
  request: APIRequestContext,
  client: Client,
  flowId: string,
  input: unknown,
  extra: Record<string, unknown> = {},
): Promise<ApiResult> {
  return create(request, client, '/api/flow-runs', 'flow-runs', { input, ...extra }, {
    flow: { data: { type: 'flows', id: flowId } },
  });
}

/** Launches and asserts 201 QUEUED or later; returns the run id. */
export async function launched(
  request: APIRequestContext,
  client: Client,
  flowId: string,
  input: unknown,
  extra: Record<string, unknown> = {},
): Promise<string> {
  const result = await launch(request, client, flowId, input, extra);
  expect(result.status, show(result)).toBe(201);
  expect(result.headers.location, 'a launch answers its Location').toMatch(/\/api\/flow-runs\/[^/]+$/);
  return resourceOf(result).id;
}

/** Reads a run until it is final; returns it. */
export async function finishedRun(request: APIRequestContext, client: Client, runId: string): Promise<Resource> {
  const last = await until(
    () => call(request, client, 'GET', `/api/flow-runs/${runId}`),
    (result) => result.status === 200 && (FINAL_RUN_STATUSES as readonly unknown[]).includes(resourceOf(result).attributes.status),
    RUN_WAIT_MS,
  );
  expect(last.status, show(last)).toBe(200);
  return resourceOf(last);
}

/** The run's steps in sequence order. */
export async function runSteps(request: APIRequestContext, client: Client, runId: string): Promise<Resource[]> {
  const result = await call(request, client, 'GET', `/api/flow-runs/${runId}/steps?sort=sequence`);
  expect(result.status, show(result)).toBe(200);
  return resourcesOf(result);
}

/** The `output` attribute of a final run, as an object. */
export function outputOf(run: Resource): Record<string, unknown> {
  const output = run.attributes.output;
  return isRecord(output) ? output : {};
}

/** The `error` attribute of a failed run or step. */
export function errorNameOf(resource: Resource): string | undefined {
  const error = resource.attributes.error;
  return isRecord(error) && typeof error.name === 'string' ? error.name : undefined;
}

/** The id of a relationship's single target, or null. */
export function relatedId(resource: Resource, name: string): string | null {
  const data = resource.relationships?.[name]?.data;
  return isRecord(data) && typeof data.id === 'string' ? data.id : null;
}
