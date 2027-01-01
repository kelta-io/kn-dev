/** Kn-dev spec p11/02 fixtures: a collection of deals, saved reports over it, and the page's own run requests. */
import AxeBuilder from '@axe-core/playwright';
import type { APIRequestContext, Page, Request } from '@playwright/test';
import { createCollection, createRecord, dropCollection, idOf, jsonapi, memberToken, type OwnedCollection } from './config';
import { api, expect, resource, type Json } from './runtime';
import { shellPath } from './routing';

const access = { canRead: true, canCreate: true, canEdit: true, canDelete: true };
/** Region, stage, size: north is 30 (20 of it won), south 5. */
const DEALS = [['North', 'open', 10], ['North', 'won', 20], ['South', 'open', 5]] as const;

export async function makeDeals(request: APIRequestContext): Promise<OwnedCollection> {
  const deals = await createCollection(request, [
    { name: 'title', type: 'STRING' }, { name: 'region', type: 'STRING' },
    { name: 'stage', type: 'STRING' }, { name: 'size', type: 'INTEGER' },
  ], access, { canRead: true });
  for (const [region, stage, size] of DEALS) {
    await createRecord(request, deals.name, { title: `${region} ${stage}`, region, stage, size });
  }
  return deals;
}

const block = (id: string, type: string, props: Json): Json => ({ kind: 'component', id, type, componentVersion: '1.0.0', props });

/** The size of the deals by region and stage, with a choice of stage and a smallest size. */
export function byRegion(deals: OwnedCollection): Json {
  return {
    schemaVersion: 1,
    parameters: [
      { key: 'stage', type: 'choice', label: 'Stage', options: [{ value: 'open', label: 'Open' }, { value: 'won', label: 'Won' }] },
      { key: 'above', type: 'number', label: 'Larger than' },
    ],
    datasets: [{
      key: 'deals', title: 'Deals by region', collection: deals.name,
      filter: { all: [{ field: 'stage', op: 'eq', value: { param: 'stage' } }, { field: 'size', op: 'gt', value: { param: 'above' } }] },
      rows: [{ key: 'region', field: 'region' }], columns: [{ key: 'stage', field: 'stage' }],
      values: [{ key: 'size', fn: 'sum', field: 'size' }], totals: ['rows', 'columns'],
      drill: { fields: ['title', 'size'] },
    }],
    layout: { nodes: [
      block('total', 'kn.stat', { label: 'All deals', value: { $source: 'deals', path: ['total', 'size'] } }),
      block('cross', 'kn.pivot', { source: 'deals', title: 'Deals by region' }),
    ] },
  };
}

/** Saves a report of the caller's own and answers its id. */
export async function saveReport(request: APIRequestContext, displayName: string, definition: Json, relationships?: Json): Promise<string> {
  const key = `acc_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 8)}`;
  const made = await api(request, 'POST', '/api/reports', jsonapi('reports', { name: key, displayName, definition }, relationships));
  expect(made.status, JSON.stringify(made.body)).toBe(201);
  return idOf(made);
}

export async function dropReports(request: APIRequestContext, ids: readonly string[]): Promise<void> {
  for (const id of ids) {
    const gone = await api(request, 'DELETE', `/api/reports/${id}`);
    expect([204, 404], JSON.stringify(gone.body)).toContain(gone.status);
  }
}

export { dropCollection as dropDeals };

export async function memberId(request: APIRequestContext): Promise<string> {
  const me = await api(request, 'GET', '/api/me', undefined, { token: memberToken() });
  expect(me.status, JSON.stringify(me.body)).toBe(200);
  return String(resource(me.body).id);
}

export async function shareWithMember(request: APIRequestContext, report: string, access: 'open' | 'edit' = 'open'): Promise<void> {
  const made = await api(request, 'POST', '/api/report-shares', jsonapi('report-shares', { access }, {
    report: { data: { type: 'reports', id: report } }, user: { data: { type: 'users', id: await memberId(request) } },
  }));
  expect(made.status, JSON.stringify(made.body)).toBe(201);
}

/** Gives the report to the workspace, so that everyone may open it and a page may hold it (spec p11/07 R2). */
export async function publish(request: APIRequestContext, report: string): Promise<void> {
  const made = await api(request, 'POST', '/api/report-transfers', jsonapi('report-transfers', { to: 'workspace' },
    { report: { data: { type: 'reports', id: report } } }));
  expect(made.status, JSON.stringify(made.body)).toBe(201);
}

export const reportPath = (id: string, query = '') => shellPath(`/app/reports/${id}${query}`);

/** The attributes of each run the page asks for, in order. */
export function runsOf(page: Page): Json[] {
  const runs: Json[] = [];
  page.on('request', (sent: Request) => {
    if (sent.method() !== 'POST' || !new URL(sent.url()).pathname.endsWith('/api/report-runs')) return;
    runs.push(((sent.postDataJSON() as { data: { attributes: Json } }).data).attributes);
  });
  return runs;
}

/** What axe finds that stops someone, `within` a part or on the whole page, once it has stopped changing its colors. */
export async function axeFindings(page: Page, within?: string): Promise<unknown[]> {
  await page.evaluate(async () => {
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    await Promise.allSettled(document.getAnimations().filter((each) => each instanceof CSSTransition).map((each) => each.finished));
  });
  const all = new AxeBuilder({ page });
  const found = await (within === undefined ? all : all.include(within)).analyze();
  return found.violations.filter((each) => each.impact === 'serious' || each.impact === 'critical');
}
