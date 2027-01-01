/**
 * Slice p11/06's helpers (kn-dev spec specs/p11/06-delivery.md): a report on a schedule, its runs and
 * what became of them. Not a test file.
 *
 * Nobody holds `SEND_REPORT_COPIES` at first (R21), and the seeded profiles are fixed. So a case that
 * needs it, or needs someone without a permission, moves the member to a profile of its own
 * (`onProfile`) and back.
 */
import { expect, type APIRequestContext } from '@playwright/test';

import { onOwnProfile, type OwnProfile } from '../../support/own-profile';
import { eventually } from './collections';
import { call, resourceOf, resourcesOf, show, tenantA, type ApiResult, type Client, type Resource } from './records';
import type { Json } from './reports';

export const SCHEDULES = '/api/report-schedules';
export const RUNS = '/api/report-schedule-runs';
export const COPIES = 'SEND_REPORT_COPIES';

/** Once a year: it never comes due while a case runs, so a run is what the case asks for. */
export const RARELY: Json = { cron: '0 3 29 2 *', timeZone: 'Europe/Berlin' };

export function postSchedule(request: APIRequestContext, client: Client, report: string, attributes: Json = {}): Promise<ApiResult> {
  const relationships = { report: { data: { type: 'reports', id: report } } };
  return call(request, client, 'POST', SCHEDULES, { body: { data: { type: 'report-schedules', attributes: { ...RARELY, ...attributes }, relationships } } });
}

/** A schedule `client` made. */
export async function scheduled(request: APIRequestContext, client: Client, report: string, attributes: Json = {}): Promise<Resource> {
  const reply = await postSchedule(request, client, report, attributes);
  expect(reply.status, show(reply)).toBe(201);
  return resourceOf(reply);
}

export function patchSchedule(request: APIRequestContext, client: Client, id: string, attributes: Json): Promise<ApiResult> {
  return call(request, client, 'PATCH', `${SCHEDULES}/${id}`, { body: { data: { type: 'report-schedules', id, attributes } } });
}

export function readSchedule(request: APIRequestContext, client: Client, id: string): Promise<ApiResult> {
  return call(request, client, 'GET', `${SCHEDULES}/${id}`);
}

/** Send now, or a test of a report: `named` is `['schedule', id]` or `['report', id]`. */
export function postScheduleRun(request: APIRequestContext, client: Client, named: readonly ['schedule' | 'report', string], attributes: Json = {}): Promise<ApiResult> {
  const [name, id] = named;
  const relationships = { [name]: { data: { type: name === 'schedule' ? 'report-schedules' : 'reports', id } } };
  return call(request, client, 'POST', RUNS, { body: { data: { type: 'report-schedule-runs', attributes, relationships } } });
}

/** The run once it is over. */
export async function overRun(request: APIRequestContext, client: Client, id: string): Promise<Resource> {
  let last: Resource | undefined;
  await eventually(`the run ${id} is over`, async () => {
    const reply = await call(request, client, 'GET', `${RUNS}/${id}`);
    expect(reply.status, show(reply)).toBe(200);
    last = resourceOf(reply);
    return last.attributes.status !== 'running';
  });
  return last as Resource;
}

/** Sends the schedule now; the run as it ended. */
export async function sentNow(request: APIRequestContext, client: Client, schedule: string): Promise<Resource> {
  const reply = await postScheduleRun(request, client, ['schedule', schedule]);
  expect(reply.status, show(reply)).toBe(202);
  return overRun(request, client, resourceOf(reply).id);
}

export async function deliveriesOf(request: APIRequestContext, client: Client, run: string): Promise<Json[]> {
  const reply = await call(request, client, 'GET', `/api/report-deliveries?filter[run]=${run}&page[size]=100`);
  expect(reply.status, show(reply)).toBe(200);
  return resourcesOf(reply).map(({ attributes }) => attributes);
}

/** Every schedule of `client`, taken back. */
export async function removeSchedules(request: APIRequestContext, client: Client): Promise<void> {
  const reply = await call(request, client, 'GET', `${SCHEDULES}?page[size]=100`);
  if (reply.status !== 200) return;
  for (const { id } of resourcesOf(reply)) await call(request, client, 'DELETE', `${SCHEDULES}/${id}`);
}

/** Moves `client` to a profile of its own ([`onOwnProfile`]). */
export function onProfile(request: APIRequestContext, client: Client, permissions: readonly string[]): Promise<OwnProfile> {
  const as = (who: Client) => (method: 'GET' | 'POST' | 'PATCH' | 'DELETE', path: string, body?: Json) =>
    call(request, who, method, path, body === undefined ? {} : { body });
  return onOwnProfile(as(tenantA), as(client), eventually, permissions);
}
