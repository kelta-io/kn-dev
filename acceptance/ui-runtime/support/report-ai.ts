/**
 * Kn-dev spec p11/03 fixtures of the browser suites: the answers a model has a hand in (options,
 * drafts, summaries), given at the page in the contract's shape. The report, its runs, previews,
 * drills and saves stay the server's own. What the server sends to a model and makes of its answer
 * is acceptance/api's (`reports/ask.spec.ts`, `reports/summary.spec.ts`), on the stand-in.
 */
import type { APIRequestContext, Page, Route } from '@playwright/test';
import { api, expect, object, resource, type Json } from './runtime';

const answer = (route: Route, status: number, body: unknown): Promise<void> =>
  route.fulfill({ status, headers: { 'content-type': 'application/vnd.api+json' }, body: JSON.stringify(body) });

/** What the caller may ask for. */
export async function options(page: Page, attributes: Json): Promise<void> {
  await page.route('**/api/report-options', (route) => answer(route, 200, { data: { type: 'report-options', id: 'mine', attributes } }));
}

/** A saved report's own `definition` and `page`, which a completed draft of it carries. */
export async function readReport(request: APIRequestContext, id: string): Promise<{ definition: Json; page: Json }> {
  const got = await api(request, 'GET', `/api/reports/${id}`);
  expect(got.status, JSON.stringify(got.body)).toBe(200);
  const attributes = resource(got.body).attributes as Json;
  expect(object(attributes.definition) && object(attributes.page)).toBe(true);
  return { definition: attributes.definition as Json, page: { ...(attributes.page as Json), actions: [] } };
}

export interface Asked {
  readonly id: string;
  readonly question: string;
  readonly previous: string | null;
  readonly report: string | null;
}

/**
 * The drafts of one page: `next(asked)` says what a question's draft holds once it is done. The first
 * read finds it running, so the page shows what it does before the answer.
 */
export async function drafts(page: Page, next: (asked: Asked, at: number) => Json): Promise<Asked[]> {
  const asked: Asked[] = [];
  const state = new Map<string, { asked: Asked; reads: number; cancelled: boolean; done: Json }>();
  const id = (relationships: Json, name: string): string | null => {
    const linked = relationships[name];
    return object(linked) && object(linked.data) ? String(linked.data.id) : null;
  };
  const document = (of: Asked, attributes: Json): Json => ({
    data: {
      type: 'report-drafts', id: of.id,
      attributes: { question: of.question, createdAt: new Date().toISOString(), earlier: [], ...attributes },
      relationships: {
        previous: { data: of.previous === null ? null : { type: 'report-drafts', id: of.previous } },
        report: { data: of.report === null ? null : { type: 'reports', id: of.report } },
      },
    },
  });
  await page.route('**/api/report-drafts', async (route) => {
    if (route.request().method() !== 'POST') return route.continue();
    const data = (route.request().postDataJSON() as { data: Json }).data;
    const relationships = object(data.relationships) ? data.relationships : {};
    const made: Asked = {
      id: `00000000-0000-7000-8000-${String(asked.length + 1).padStart(12, '0')}`,
      question: String((data.attributes as Json).question),
      previous: id(relationships, 'previous'), report: id(relationships, 'report'),
    };
    state.set(made.id, { asked: made, reads: 0, cancelled: false, done: next(made, asked.length) });
    asked.push(made);
    return answer(route, 202, document(made, { status: 'queued' }));
  });
  await page.route('**/api/report-drafts/*', async (route) => {
    const draft = state.get(new URL(route.request().url()).pathname.split('/').at(-1) ?? '');
    if (draft === undefined) return route.continue();
    if (route.request().method() === 'PATCH') draft.cancelled = true;
    if (draft.cancelled) return answer(route, 200, document(draft.asked, { status: 'cancelled' }));
    draft.reads += 1;
    if (draft.reads === 1 || draft.done.status === 'running') return answer(route, 200, document(draft.asked, { status: 'running', step: 'drafting' }));
    return answer(route, 200, document(draft.asked, draft.done));
  });
  return asked;
}

/** Links each run that asks for a summary with one, and answers it. */
export async function summaries(page: Page, attributes: Json): Promise<Json[]> {
  const asked: Json[] = [];
  await page.route('**/api/report-runs', async (route) => {
    const body = route.request().postDataJSON() as { data?: { attributes?: Json } } | null;
    const sent = body?.data?.attributes;
    if (route.request().method() !== 'POST' || sent === undefined) return route.continue();
    asked.push(sent);
    if (sent.summary !== true) return route.continue();
    // The server's summaries may be off: the run is its own, the link is the stand-in's.
    const { summary: _summary, ...own } = sent;
    const reply = await route.fetch({ postData: JSON.stringify({ data: { ...body?.data, attributes: own } }) });
    const document = (await reply.json()) as { data: { relationships: Json } };
    document.data.relationships.summary = { data: { type: 'report-summaries', id: 'sum1' } };
    const { 'content-length': _length, ...headers } = reply.headers();
    await route.fulfill({ status: reply.status(), headers, body: JSON.stringify(document) });
  });
  let reads = 0;
  await page.route('**/api/report-summaries/*', (route) => {
    reads += 1;
    const createdAt = new Date().toISOString();
    return answer(route, 200, { data: { type: 'report-summaries', id: 'sum1', attributes: reads === 1 ? { status: 'running', createdAt } : { status: 'completed', createdAt, ...attributes } } });
  });
  return asked;
}
