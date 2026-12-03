/**
 * P8.09 — the `metric` view source on a published view (kn-dev spec specs/p8/09-metrics.md R18,
 * R19; inventory row `core.query.metrics`).
 *
 * Kelta Next suite, real shell and OIDC sign-in, no intercepted API replies. The describe takes
 * `forSlice('p8/09')`: tagged `@p8-09`, skipped until the stack has built the slice. Written with the
 * spec, before the slice is built.
 *
 * Fixture (this file's own): a collection (title STRING, happenedAt DATETIME) with five rows relative
 * to now, three in the last 24 hours and two 30 and 40 hours ago, and a metric counting it over
 * `happenedAt`; a second collection the member has no grant on, with one row and a metric of its
 * own. Environment: ../support/runtime.ts's (UI_BASE_URL, UI_TENANT_SLUG, API_TOKEN, UI_USERNAME,
 * UI_PASSWORD, UI_MEMBER_USERNAME, UI_MEMBER_PASSWORD) and MEMBER_TOKEN.
 */
import type { APIRequestContext } from '@playwright/test';
import { forSlice } from '../support/slices';
import { api, createView, definition, dropView, expect, heading, path, resource, signIn, test, type Json } from '../support/runtime';
import { createCollection, createRecord, dropCollection, unique, type OwnedCollection } from '../support/config';

const HOUR = 3_600_000;
const access = { canRead: true, canCreate: true, canEdit: true, canDelete: true };
const fields: Json[] = [
  { name: 'title', type: 'STRING' },
  { name: 'happenedAt', type: 'DATETIME' },
];

const node = (id: string, type: string, props: Json): Json => ({
  kind: 'component', id, type, componentVersion: '1.0.0', props, slots: {}, events: {},
});

/** A `kn.stat` bound to the metric source's `total.value` and `total.previous` (spec R19). */
const tile = (label: string): Json => node('total', 'kn.stat', {
  label,
  value: { $source: 'metric', path: ['data', 'attributes', 'total', 'value'] },
  compare: { $source: 'metric', path: ['data', 'attributes', 'total', 'previous'] },
  format: { kind: 'integer' },
});

test.describe('P8.09 the metric view source', forSlice('p8/09'), () => {
  let events: OwnedCollection | null = null;
  let closed: OwnedCollection | null = null;
  const views: string[] = [];
  const metrics: string[] = [];

  async function metric(request: APIRequestContext, collection: string): Promise<string> {
    const name = unique('acc-metric');
    const made = await api(request, 'POST', '/api/metrics', { data: { type: 'metrics', attributes: {
      name, displayName: `Acceptance ${name}`, collection, measure: { kind: 'count' }, timeField: 'happenedAt',
      dimensions: [], goodDirection: 'up', defaultRange: '24h',
    } } });
    expect(made.status, JSON.stringify(made.body)).toBe(201);
    metrics.push(String(resource(made.body).id));
    return name;
  }

  test.beforeAll(async ({ playwright }) => {
    test.setTimeout(180_000);
    const request = await playwright.request.newContext();
    try {
      // The member reads `events`; nobody grants it `closed`.
      events = await createCollection(request, fields, access, { canRead: true });
      closed = await createCollection(request, fields, access);
      const now = Date.now();
      for (const [title, hoursAgo] of [['Recent one', 1], ['Recent two', 2], ['Recent three', 3], ['Older one', 30], ['Older two', 40]] as const) {
        await createRecord(request, events.name, { title, happenedAt: new Date(now - hoursAgo * HOUR).toISOString() });
      }
      await createRecord(request, closed.name, { title: 'Hidden', happenedAt: new Date(now - HOUR).toISOString() });
    } finally {
      await request.dispose();
    }
  });

  test.afterAll(async ({ playwright }) => {
    const request = await playwright.request.newContext();
    try {
      // A published view holds its metric (409 IN_USE), so the views go first.
      for (const id of views) await dropView(request, id);
      for (const id of metrics) await api(request, 'DELETE', `/api/metrics/${id}`);
      for (const collection of [events, closed]) if (collection !== null) await dropCollection(request, collection);
    } finally {
      await request.dispose();
    }
  });

  async function view(request: APIRequestContext, metricName: string, label: string): Promise<string> {
    const made = await createView(request, {
      ...definition([heading('Metrics'), tile(label)]),
      sources: { metric: { kind: 'metric', metric: metricName, rangePreset: '24h', compareTo: 'previous' } },
    });
    views.push(made.id);
    return made.name;
  }

  test('a stat tile shows a metric with its delta', async ({ request, page }) => {
    if (events === null) throw new Error('fixture not created');
    const key = await view(request, await metric(request, events.name), 'Events');
    const reads: string[] = [];
    page.on('request', (sent) => {
      const url = new URL(sent.url());
      if (sent.method() === 'GET' && /\/api\/metric-definitions\/[^/]+\/results$/.test(url.pathname)) reads.push(url.search);
    });
    await signIn(page);
    await page.goto(path(key));
    const stat = page.getByTestId('view-node-total');
    // 24 h: three rows now, two in the 24 h before; +50.0 % (spec R19, p2/43 R24).
    await expect(stat.getByTestId('kn-stat-value')).toHaveText('3');
    const delta = stat.getByTestId('kn-stat-delta');
    await expect(delta).toContainText('50.0');
    await expect(delta).toHaveAttribute('data-trend', 'up');
    await expect(delta).toHaveAttribute('data-tone', 'positive');
    // One results read carries both numbers (spec R18), with the runtime's zone as timeZone.
    await expect.poll(() => reads.length).toBe(1);
    const search = new URLSearchParams(reads[0]);
    expect(search.get('rangePreset')).toBe('24h');
    expect(search.get('compareTo')).toBe('previous');
    expect(search.get('timeZone')).toBeTruthy();
  });

  test("an unreadable metric is the node's error", async ({ request, page }) => {
    if (closed === null) throw new Error('fixture not created');
    const key = await view(request, await metric(request, closed.name), 'Hidden events');
    await signIn(page, true);
    await page.goto(path(key));
    // The results route answers the member 404 METRIC_NOT_FOUND: the node's own error, not the view's.
    await expect(page.getByRole('heading', { name: 'Metrics', exact: true })).toBeVisible();
    await expect(page.getByTestId('view-node-total-error')).toBeVisible();
    await expect(page.getByTestId('view-node-total').getByTestId('kn-stat-value')).toHaveCount(0);
  });
});
