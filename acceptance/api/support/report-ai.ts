/**
 * Slice p11/03's helpers (kn-dev spec specs/p11/03-ai.md): a model for reports, which is the stand-in
 * of compose/llm-stand-in, the drafts of Ask and the summaries of runs. Not a test file.
 *
 * Environment:
 *   LLM_STAND_IN_ADMIN  the stand-in's admin address; the cases that need a model skip without it.
 *   LLM_STAND_IN_URL    optional. Its provider address as the stack reaches it (default
 *                       https://llm.stand-in.test).
 *   PLATFORM_TOKEN      a platform admin: `llm.enabled` is theirs to write.
 */
import { expect, type APIRequestContext } from '@playwright/test';

import { eventually, uniqueName } from './collections';
import { call, isRecord, resourceOf, resourcesOf, show, tenantA, type ApiResult, type Client, type Resource } from './records';
import type { Json } from './reports';

export const providerAdmin = process.env.LLM_STAND_IN_ADMIN ?? '';
const provider = new URL(process.env.LLM_STAND_IN_URL ?? 'https://llm.stand-in.test');
export const NO_MODEL = 'needs the LLM test overlay and LLM_STAND_IN_ADMIN';

/** The settings a workspace chooses for the two jobs (R15). */
export const AI = {
  model: 'reports.ai.model', drafts: 'reports.ai.drafts', summaries: 'reports.ai.summaries',
  personal: 'reports.ai.leave-out-personal', hourly: 'reports.ai.max-requests-per-user-per-hour', smallest: 'reports.ai.min-group-records',
} as const;

// ---- the tenant's settings ------------------------------------------------------------------------

/** `ask` again while the answer is `503`: a replica that has not taken the last change in yet. */
async function settled(ask: () => Promise<ApiResult>): Promise<ApiResult> {
  const deadline = Date.now() + 30_000;
  let answer = await ask();
  while (answer.status === 503 && Date.now() < deadline) {
    await new Promise((resolve) => setTimeout(resolve, 250));
    answer = await ask();
  }
  return answer;
}

/** Tenant A's own value of `key`, `undefined` for none, as `writer` may set it. */
export async function setTenantSetting(request: APIRequestContext, writer: Client, key: string, value: unknown): Promise<void> {
  const [path, row] = await rowOf(request, writer, key);
  if (value === undefined) {
    if (row !== undefined) expect((await settled(() => call(request, writer, 'DELETE', `${path}/${row.id}`))).status).toBe(204);
    return;
  }
  const attributes = row === undefined ? { key, scope: 'tenant', value } : { value };
  const data = { type: 'setting-values', ...(row === undefined ? {} : { id: row.id }), attributes };
  const written = await settled(() => call(request, writer, row === undefined ? 'POST' : 'PATCH', row === undefined ? path : `${path}/${row.id}`, { body: { data } }));
  expect([200, 201], `${key}: ${show(written)}`).toContain(written.status);
}

async function rowOf(request: APIRequestContext, writer: Client, key: string): Promise<[string, Resource | undefined]> {
  let path = '/api/admin/setting-values';
  if (writer !== tenantA) {
    const me = resourceOf(await call(request, tenantA, 'GET', '/api/me'));
    const tenant = me.relationships?.tenant as { data: { id: string } };
    path = `/api/admin/tenants/${tenant.data.id}/setting-values`;
  }
  const rows = await settled(() => call(request, writer, 'GET', `${path}?filter[key]=${encodeURIComponent(key)}`));
  expect(rows.status, show(rows)).toBe(200);
  return [path, resourcesOf(rows).find((row) => row.attributes.key === key && row.attributes.scope === 'tenant')];
}

/** Puts back what `keys` were. */
export async function remember(request: APIRequestContext, writer: Client, keys: readonly string[]): Promise<(request: APIRequestContext) => Promise<void>> {
  const before: [string, unknown][] = [];
  for (const key of keys) before.push([key, (await rowOf(request, writer, key))[1]?.attributes.value]);
  return async (later) => {
    for (const [key, value] of before) await setTenantSetting(later, writer, key, value);
  };
}

// ---- the model ------------------------------------------------------------------------------------

const MODELS = 'acc-report-ai-';

/** Removes the models of [`standInModel`], an ended run's too: a workspace may have only so many. */
export async function dropStandInModels(request: APIRequestContext): Promise<void> {
  for (const type of ['llm-models', 'credentials']) {
    const rows = await settled(() => call(request, tenantA, 'GET', `/api/${type}?filter[name][starts]=${MODELS}&page[size]=100`));
    expect(rows.status, show(rows)).toBe(200);
    for (const row of resourcesOf(rows)) {
      const gone = await settled(() => call(request, tenantA, 'DELETE', `/api/${type}/${row.id}`));
      expect([204, 404], show(gone)).toContain(gone.status);
    }
  }
}

/** An `llm-models` row for the stand-in; its name. */
export async function standInModel(request: APIRequestContext): Promise<string> {
  await dropStandInModels(request);
  const name = uniqueName('acc-report-ai').replace(/_/g, '-');
  const make = async (type: string, attributes: Json): Promise<void> => {
    const made = await call(request, tenantA, 'POST', `/api/${type}`, { body: { data: { type, attributes } } });
    expect(made.status, show(made)).toBe(201);
  };
  const port = provider.port === '' ? 443 : Number(provider.port);
  const hosts = await call(request, tenantA, 'GET', `/api/egress-hosts?filter[host][eq]=${provider.hostname}`);
  expect(hosts.status, show(hosts)).toBe(200);
  if (!resourcesOf(hosts).some((row) => (row.attributes.port ?? 443) === port)) {
    await make('egress-hosts', { host: provider.hostname, port, description: 'LLM acceptance fixture' });
  }
  await make('credentials', { name, credentialType: 'bearer-token', properties: { baseUrl: provider.origin }, secret: { token: `${name}-test` } });
  await make('llm-models', {
    name, displayName: name, protocol: 'messages', baseUrl: provider.origin, model: 'test-provider', credential: name, limits: { maxOutputTokens: 16000 },
  });
  return name;
}

/**
 * What the model answers to the calls that hold `[acc:<tag>]`, one after the other; the last stays. A
 * workspace with many collections has those a question needs chosen first (R22): that call is answered
 * apart, with the collections the answers name, so a case holds in a workspace of any size.
 */
export async function answers(request: APIRequestContext, tag: string, outputs: readonly unknown[], extra: Json = {}): Promise<void> {
  const collections = [...new Set([...JSON.stringify(outputs).matchAll(/"collection":"([^"]+)"/g)].map((found) => found[1]))];
  const put = await request.put(`${providerAdmin}/_admin/cases/${tag}`, { data: { outputs, aside: { system: PICKS, output: { collections } }, ...extra } });
  expect(put.status(), await put.text()).toBe(200);
}

/** How the packaged prompt `core-report-pick` begins. */
const PICKS = 'You choose which collections of a workspace are needed';

/** The bodies of the calls the model got for `tag`; `asides` are those that chose its collections. */
export async function calls(request: APIRequestContext, tag: string, kind: 'requests' | 'asides' = 'requests'): Promise<Json[]> {
  const got = await request.get(`${providerAdmin}/_admin/cases/${tag}`);
  expect(got.status(), await got.text()).toBe(200);
  return ((await got.json()) as Record<typeof kind, { body: Json }[]>)[kind].map(({ body }) => body);
}

/** An answer to a question: this report. */
export function proposal(definition: Json, extra: Json = {}): Json {
  return { title: 'As proposed', definition, assumptions: [], questions: [], suggestions: [], ...extra };
}

// ---- drafts and summaries -------------------------------------------------------------------------

export async function options(request: APIRequestContext, client: Client = tenantA): Promise<Json> {
  const got = await call(request, client, 'GET', '/api/report-options');
  expect(got.status, show(got)).toBe(200);
  return resourceOf(got).attributes;
}

export function postQuestion(request: APIRequestContext, client: Client, attributes: Json, named: Record<string, readonly [string, string]> = {}): Promise<ApiResult> {
  const relationships = Object.fromEntries(Object.entries(named).map(([name, [type, id]]) => [name, { data: { type, id } }]));
  const data = { type: 'report-drafts', attributes, ...(Object.keys(named).length === 0 ? {} : { relationships }) };
  return call(request, client, 'POST', '/api/report-drafts', { body: { data } });
}

/** The draft or summary at `path` once it ended. */
export async function done(request: APIRequestContext, client: Client, path: string): Promise<Resource> {
  let last: Resource | undefined;
  await eventually(`${path} ends`, async () => {
    const got = await call(request, client, 'GET', path);
    expect(got.status, show(got)).toBe(200);
    last = resourceOf(got);
    return !['queued', 'running'].includes(String(last.attributes.status));
  });
  return last as Resource;
}

/** The draft of a question, once it is done. */
export async function asked(request: APIRequestContext, client: Client, attributes: Json, named: Record<string, readonly [string, string]> = {}): Promise<Resource> {
  const queued = await postQuestion(request, client, attributes, named);
  expect(queued.status, show(queued)).toBe(202);
  return done(request, client, `/api/report-drafts/${resourceOf(queued).id}`);
}

/** The id of the summary a run named, if it did. */
export function summaryOf(run: ApiResult): string | undefined {
  const summary = resourceOf(run).relationships?.summary;
  return isRecord(summary) && isRecord(summary.data) ? String(summary.data.id) : undefined;
}

/** A summary as a person reads it: its values as `[column=value]`, its labels as `[label]`. */
export function read(parts: unknown): string {
  return (parts as Json[]).map((part) => {
    if ('text' in part) return String(part.text);
    if ('column' in part) return `[${JSON.stringify(part.value)}]`;
    return (part.keys as { key: Json }[]).map(({ key }) => `[${String(key.label ?? key.state)}]`).join('');
  }).join('');
}
