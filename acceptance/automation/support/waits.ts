/**
 * Helpers for the wait and resume spec (spec p3/08). Not a test file.
 *
 * A waiting run is a `flow-runs` row with status `WAITING` and a `waiting` attribute (spec p3/08
 * C5); a signal is a `flow-signals` row sent to a root run (C8, C13). A flow declares its signals
 * in its `signals` attribute, beside its definition (C7). Environment: support/api.ts.
 */
import { expect, type APIRequestContext } from '@playwright/test';

import {
  RUN_WAIT_MS,
  call,
  create,
  resourceOf,
  resourcesOf,
  show,
  until,
  update,
  type ApiResult,
  type Client,
  type Resource,
} from './api';

/** A wait meant to outlast its case: the case cancels the run. */
export const HOUR = 3600;

/** Reads a run until its status is `status` (or RUN_WAIT_MS passes); asserts it and returns the run. */
export async function runIn(request: APIRequestContext, client: Client, runId: string, status: string): Promise<Resource> {
  const last = await until(
    () => call(request, client, 'GET', `/api/flow-runs/${runId}`),
    (result) => result.status === 200 && resourceOf(result).attributes.status === status,
    RUN_WAIT_MS,
  );
  expect(last.status, show(last)).toBe(200);
  const run = resourceOf(last);
  expect(run.attributes.status, JSON.stringify(run.attributes)).toBe(status);
  return run;
}

/** Reads the child runs of `parentId` until `count` of them are WAITING; returns them. */
export async function waitingChildren(
  request: APIRequestContext,
  client: Client,
  parentId: string,
  count: number,
): Promise<Resource[]> {
  const path = `/api/flow-runs?filter[parentRun]=${parentId}&filter[status]=WAITING`;
  const last = await until(
    () => call(request, client, 'GET', path),
    (result) => result.status === 200 && resourcesOf(result).length >= count,
    RUN_WAIT_MS,
  );
  expect(last.status, show(last)).toBe(200);
  const children = resourcesOf(last);
  expect(children.length, show(last)).toBe(count);
  return children;
}

/** PATCH a run to CANCELLED; asserts nothing. */
export function cancel(request: APIRequestContext, client: Client, runId: string): Promise<ApiResult> {
  return update(request, client, `/api/flow-runs/${runId}`, 'flow-runs', runId, { status: 'CANCELLED' });
}

export interface SignalBody {
  readonly key?: string;
  readonly payload?: unknown;
}

/** POST /api/flow-signals to the run `runId`; asserts nothing. */
export function postSignal(
  request: APIRequestContext,
  client: Client,
  runId: string,
  name: string,
  body: SignalBody = {},
): Promise<ApiResult> {
  return create(request, client, '/api/flow-signals', 'flow-signals', { name, ...body }, {
    run: { data: { type: 'flow-runs', id: runId } },
  });
}

/** Sends a signal and asserts `201`; returns the signal row. */
export async function signal(
  request: APIRequestContext,
  client: Client,
  runId: string,
  name: string,
  body: SignalBody = {},
): Promise<Resource> {
  const sent = await postSignal(request, client, runId, name, body);
  expect(sent.status, show(sent)).toBe(201);
  return resourceOf(sent);
}

/** The signals of a run (its related link), oldest first. */
export async function signalsOf(request: APIRequestContext, client: Client, runId: string): Promise<Resource[]> {
  const result = await call(request, client, 'GET', `/api/flow-runs/${runId}/signals?sort=createdAt`);
  expect(result.status, show(result)).toBe(200);
  return resourcesOf(result);
}

/**
 * Flow attributes that declare the signal `name` and wait for it in the state `Wait`, writing its
 * payload to `$.answer`, then succeed. `wait` adds members to the wait (`key`, `timeoutSeconds`,
 * `catch`, …); `declaration` is the signal's declaration.
 */
export function signalFlow(
  name: string,
  wait: Record<string, unknown> = {},
  declaration: Record<string, unknown> = {},
): Record<string, unknown> {
  return {
    signals: { [name]: declaration },
    definition: {
      startAt: 'Wait',
      states: {
        Wait: { type: 'wait', signal: { name }, resultPath: '$.answer', next: 'Done', ...wait },
        Done: { type: 'succeed' },
      },
    },
  };
}

/** A definition whose state `Wait` has `wait` (one of the time forms) and then succeeds. */
export function timeWait(wait: Record<string, unknown>): Record<string, unknown> {
  return {
    startAt: 'Wait',
    states: { Wait: { type: 'wait', ...wait, next: 'Done' }, Done: { type: 'succeed' } },
  };
}

/** The step of the state `stateName` in `steps`; asserts there is one. */
export function stepOf(steps: Resource[], stateName: string): Resource {
  const step = steps.find((s) => s.attributes.stateName === stateName);
  expect(step, `a step of ${stateName} in ${JSON.stringify(steps.map((s) => s.attributes.stateName))}`).toBeDefined();
  return step as Resource;
}
