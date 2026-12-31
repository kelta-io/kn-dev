/**
 * Slice p11/02's helpers (kn-dev spec specs/p11/02-reports-and-sharing.md): saving, sharing, handing
 * over and running a report. Not a test file.
 */
import { expect, type APIRequestContext } from '@playwright/test';

import { call, idsOf, isRecord, resourceOf, resourcesOf, show, tenantA, type ApiResult, type Client, type Resource } from './records';
import type { Json } from './reports';

/** What it names besides the report: one relationship per entry, `[type, id]`. */
export type Named = Record<string, readonly [type: string, id: string]>;

function command(type: string, report: string, attributes: Json, named: Named = {}): { body: Json } {
  const relationships = Object.fromEntries(
    Object.entries({ report: ['reports', report] as const, ...named }).map(([name, [kind, id]]) => [name, { data: { type: kind, id } }]),
  );
  return { body: { data: { type, attributes, relationships } } };
}

export function postReport(request: APIRequestContext, client: Client, displayName: string, definition: Json, extra: Json = {}): Promise<ApiResult> {
  return call(request, client, 'POST', '/api/reports', { body: { data: { type: 'reports', attributes: { displayName, definition, ...extra } } } });
}

/** A report `client` saved. */
export async function saveReport(request: APIRequestContext, client: Client, displayName: string, definition: Json, extra: Json = {}): Promise<Resource> {
  const reply = await postReport(request, client, displayName, definition, extra);
  expect(reply.status, show(reply)).toBe(201);
  return resourceOf(reply);
}

export function patchReport(request: APIRequestContext, client: Client, id: string, attributes: Json, relationships?: Json): Promise<ApiResult> {
  const data = { type: 'reports', id, attributes, ...(relationships === undefined ? {} : { relationships }) };
  return call(request, client, 'PATCH', `/api/reports/${id}`, { body: { data } });
}

export function openReport(request: APIRequestContext, client: Client, id: string): Promise<ApiResult> {
  return call(request, client, 'GET', `/api/reports/${id}`);
}

export async function opened(request: APIRequestContext, client: Client, id: string): Promise<Resource> {
  const reply = await openReport(request, client, id);
  expect(reply.status, show(reply)).toBe(200);
  return resourceOf(reply);
}

/** The ids of the reports whose title has `text`, as `client` lists them with `query`. */
export async function listed(request: APIRequestContext, client: Client, text: string, query = ''): Promise<string[]> {
  const reply = await call(request, client, 'GET', `/api/reports?filter[displayName][contains]=${encodeURIComponent(text)}&page[size]=200${query}`);
  expect(reply.status, show(reply)).toBe(200);
  return idsOf(reply);
}

export function postShare(request: APIRequestContext, client: Client, report: string, named: Named, attributes: Json = {}): Promise<ApiResult> {
  return call(request, client, 'POST', '/api/report-shares', command('report-shares', report, attributes, named));
}

/** The share, once made; its id. */
export async function share(request: APIRequestContext, client: Client, report: string, named: Named, attributes: Json = {}): Promise<string> {
  const reply = await postShare(request, client, report, named, attributes);
  expect(reply.status, show(reply)).toBe(201);
  return resourceOf(reply).id;
}

export function transfer(request: APIRequestContext, client: Client, report: string, to: string, extra: Json = {}, named: Named = {}): Promise<ApiResult> {
  return call(request, client, 'POST', '/api/report-transfers', command('report-transfers', report, { to, ...extra }, named));
}

export function postRun(request: APIRequestContext, client: Client, report: string, attributes: Json = {}): Promise<ApiResult> {
  return call(request, client, 'POST', '/api/report-runs', command('report-runs', report, attributes));
}

/** The datasets a live run answers beside the run. */
export async function ranLive(request: APIRequestContext, client: Client, report: string, attributes: Json = {}): Promise<Json[]> {
  const reply = await postRun(request, client, report, attributes);
  expect(reply.status, show(reply)).toBe(201);
  const included = Array.isArray(reply.body.included) ? reply.body.included.filter(isRecord) : [];
  const result = included.find((entry) => entry.type === 'report-results');
  expect(result, show(reply)).toBeDefined();
  return ((result?.attributes as Json).datasets as unknown[]).filter(isRecord);
}

export function postDrill(request: APIRequestContext, client: Client, report: string, attributes: Json): Promise<ApiResult> {
  return call(request, client, 'POST', '/api/report-drills', command('report-drills', report, attributes));
}

export function codeOf(reply: ApiResult): unknown {
  const [first] = Array.isArray(reply.body.errors) ? reply.body.errors.filter(isRecord) : [];
  return first?.code;
}

/** Deletes every report this run made, whoever has it now. */
export async function removeReports(request: APIRequestContext, clients: readonly Client[], text: string): Promise<void> {
  for (const client of clients) {
    for (const id of await listed(request, client, text)) await call(request, client, 'DELETE', `/api/reports/${id}`);
  }
  const folders = await call(request, tenantA, 'GET', `/api/report-folders?filter[displayName][contains]=${encodeURIComponent(text)}`);
  if (folders.status === 200) {
    for (const folder of resourcesOf(folders)) await call(request, tenantA, 'DELETE', `/api/report-folders/${folder.id}`);
  }
}
