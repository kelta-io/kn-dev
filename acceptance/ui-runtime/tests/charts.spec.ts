/**
 * P2.43 — `kn.chart`, `kn.stat` and `kn.date-range-input` on a published view (kn-dev spec
 * specs/p2/43-chart-stat-date-range.md; inventory rows `shell.chart`, `shell.stat`,
 * `shell.date-range-input`).
 *
 * Kelta Next suite, real shell and OIDC sign-in, no intercepted API replies. Every describe takes
 * `forSlice('p2/43')`: tagged `@p2-43`, skipped until the stack has built the slice. Written with the
 * spec, before the slice is built.
 *
 * Fixture (this file's own): a collection (title STRING, status STRING, happenedAt DATETIME) with five
 * rows relative to now: three in the last 24 hours (two `open`, one `closed`) and two 30 and 40 hours
 * ago (`open`). Environment: ../support/runtime.ts's (UI_BASE_URL, UI_TENANT_SLUG, API_TOKEN,
 * UI_USERNAME, UI_PASSWORD).
 */
import type { Page } from '@playwright/test';
import { forSlice } from '../support/slices';
import { createView, definition, dropView, expect, heading, signIn, path, test, type Json } from '../support/runtime';
import { createCollection, createRecord, dropCollection, type OwnedCollection } from '../support/config';
import { axeFindings } from '../support/reports';

const HOUR = 3_600_000;
const access = { canRead: true, canCreate: true, canEdit: true, canDelete: true };
const fields: Json[] = [
  { name: 'title', type: 'STRING' },
  { name: 'status', type: 'STRING' },
  { name: 'happenedAt', type: 'DATETIME' },
];

const node = (id: string, type: string, props: Json, events: Json = {}): Json => ({
  kind: 'component', id, type, componentVersion: '1.0.0', props, slots: {}, events,
});
const rangeState = { schema: { type: ['string', 'null'], maxLength: 40 }, default: null };
const state = { rangeFrom: rangeState, rangeTo: rangeState, prevFrom: rangeState, prevTo: rangeState };
const range = (from: string, to: string): Json => ({ happenedAt: { gte: { $state: from }, lt: { $state: to } } });
const dateRange = (presets: string[] = ['24h', '7d']): Json => node('range', 'kn.date-range-input', {
  fromState: 'rangeFrom', toState: 'rangeTo', previousFromState: 'prevFrom', previousToState: 'prevTo',
  presets, defaultPreset: '24h',
});

/** `_aggregate` reads the page makes, by path and query. */
/** The view's aggregate reads of `collection`: the shell's own (the approvals badge) are not the view's. */
function aggregateReads(page: Page, collection: string): string[] {
  const reads: string[] = [];
  page.on('request', (request) => {
    const url = new URL(request.url());
    if (request.method() === 'GET' && url.pathname.endsWith(`/${collection}/_aggregate`)) reads.push(`${url.pathname}?${url.search}`);
  });
  return reads;
}

test.describe('P2.43 charts, stats and date ranges', forSlice('p2/43'), () => {
  let events: OwnedCollection | null = null;
  const owned: string[] = [];

  test.beforeAll(async ({ playwright }) => {
    test.setTimeout(180_000);
    const request = await playwright.request.newContext();
    try {
      events = await createCollection(request, fields, access);
      const now = Date.now();
      const rows: ReadonlyArray<readonly [string, string, number]> = [
        ['Recent open one', 'open', 1], ['Recent open two', 'open', 2], ['Recent closed', 'closed', 3],
        ['Older open one', 'open', 30], ['Older open two', 'open', 40],
      ];
      for (const [title, status, hoursAgo] of rows) {
        await createRecord(request, events.name, { title, status, happenedAt: new Date(now - hoursAgo * HOUR).toISOString() });
      }
    } finally {
      await request.dispose();
    }
  });

  test.afterAll(async ({ playwright }) => {
    const request = await playwright.request.newContext();
    try {
      for (const id of owned) await dropView(request, id);
      if (events !== null) await dropCollection(request, events);
    } finally {
      await request.dispose();
    }
  });

  function collection(): string {
    if (events === null) throw new Error('fixture not created');
    return events.name;
  }

  async function view(request: Parameters<typeof createView>[0], def: Json): Promise<string> {
    const made = await createView(request, def);
    owned.push(made.id);
    return made.name;
  }

  /** A view with the range, two tiles' sources, an hourly line chart and a status bar chart. */
  function dashboard(): Json {
    return {
      ...definition([
        heading('Events'),
        dateRange(),
        node('total', 'kn.stat', {
          label: 'Events',
          value: { $source: 'current', path: ['data', 'attributes', 'total'] },
          compare: { $source: 'previous', path: ['data', 'attributes', 'total'] },
          format: { kind: 'integer' },
        }),
        node('perHour', 'kn.chart', {
          title: 'Events per hour', kind: 'line', source: 'series', rows: ['data', 'attributes', 'groups'],
          x: ['key', 'happenedAt'], xLabel: ['label', 'happenedAt'], xType: 'time',
          measures: [{ value: ['count'], label: 'Events' }],
        }),
      ]),
      state,
      sources: {
        current: { kind: 'aggregate', collection: collection(), filter: range('rangeFrom', 'rangeTo') },
        previous: { kind: 'aggregate', collection: collection(), filter: range('prevFrom', 'prevTo') },
        series: { kind: 'aggregate', collection: collection(), groupBy: ['happenedAt'], timeBucket: 'hour', filter: range('rangeFrom', 'rangeTo') },
      },
    };
  }

  test('a bucketed line chart draws one path per series and an empty state with no rows', async ({ request, page }) => {
    const empty: Json = {
      ...definition([node('nothing', 'kn.chart', {
        title: 'Nothing', kind: 'bar', source: 'none', rows: ['data', 'attributes', 'groups'],
        x: ['key', 'status'], measures: [{ value: ['count'], label: 'Events' }],
      })]),
      sources: { none: { kind: 'aggregate', collection: collection(), groupBy: ['status'], filter: { status: { eq: 'nobody' } } } },
    };
    const full = await view(request, dashboard());
    const none = await view(request, empty);
    await signIn(page);
    await page.goto(path(full));
    const chart = page.getByTestId('view-node-perHour');
    await expect(chart.getByTestId('kn-chart')).toBeVisible();
    // One line series: one path, never a mark per point (spec R22).
    await expect(chart.getByTestId('kn-chart-series')).toHaveCount(1);
    await expect(chart.getByRole('img')).toHaveAccessibleName(/Events per hour/);
    // Every value is a text node (R21): no element of the chart carries an href.
    expect(await chart.locator('[href], [xlink\\:href]').count()).toBe(0);
    await page.goto(path(none));
    await expect(page.getByTestId('view-node-nothing').getByTestId('kn-chart-empty')).toBeVisible();
  });

  test('the chart has a data table, a name and keyboard reading', async ({ request, page }) => {
    const key = await view(request, dashboard());
    await signIn(page);
    await page.goto(path(key));
    const chart = page.getByTestId('view-node-perHour');
    const table = chart.getByTestId('kn-chart-table');
    // The table is always in the accessibility tree; the hourly buckets of the last 24 hours, filled
    // (spec R5, R18): 24, or 25 when the range does not start on the hour, plus the header row.
    await expect.poll(() => table.getByRole('row').count()).toBeGreaterThanOrEqual(25);
    expect(await table.getByRole('row').count()).toBeLessThanOrEqual(26);
    await expect(table.getByRole('columnheader', { name: 'Events' })).toHaveCount(1);
    const toggle = chart.getByTestId('kn-chart-table-toggle');
    await expect(toggle).toHaveAttribute('aria-expanded', 'false');
    await toggle.click();
    await expect(toggle).toHaveAttribute('aria-expanded', 'true');
    await expect(table).toBeVisible();
    // One tab stop; arrows move a cursor and a polite live region reads the values.
    await chart.getByRole('img').focus();
    await page.keyboard.press('End');
    await expect(chart.locator('[aria-live="polite"]')).toContainText('Events');
  });

  test('choosing a bar narrows a list on the same view', async ({ request, page }) => {
    const key = await view(request, {
      ...definition([
        node('byStatus', 'kn.chart', {
          title: 'By status', kind: 'bar', source: 'statuses', rows: ['data', 'attributes', 'groups'],
          x: ['key', 'status'], xLabel: ['label', 'status'], measures: [{ value: ['count'], label: 'Events' }],
          selectState: 'picked',
        }),
        node('list', 'kn.record-list', {
          collection: collection(), routes: { list: 'core.app.records', detail: 'core.app.record' },
          fixedFilters: [{ field: 'status', op: 'eq', value: { $state: 'picked' } }],
        }),
      ]),
      state: { picked: { schema: { type: ['string', 'null'], maxLength: 40 }, default: 'open' } },
      sources: { statuses: { kind: 'aggregate', collection: collection(), groupBy: ['status'] } },
    });
    await signIn(page);
    await page.goto(path(key));
    const list = page.getByTestId('view-node-list');
    await expect(list).toContainText('Older open one');
    // The bar writes the raw key, not its label (spec R20).
    await page.getByTestId('view-node-byStatus').locator('[data-testid="kn-chart-mark"][data-x="closed"]').click();
    await expect(list).toContainText('Recent closed');
    await expect(list).not.toContainText('Older open one');
  });

  test('a stat tile shows value and delta against the previous range', async ({ request, page }) => {
    const key = await view(request, dashboard());
    await signIn(page);
    await page.goto(path(key));
    const tile = page.getByTestId('view-node-total');
    // 24 h: three rows now, two in the 24 h before; +50.0 % (spec R24, R28).
    await expect(tile.getByTestId('kn-stat-value')).toHaveText('3');
    const delta = tile.getByTestId('kn-stat-delta');
    await expect(delta).toContainText('50.0');
    await expect(delta).toHaveAttribute('data-trend', 'up');
    await expect(delta).toHaveAttribute('data-tone', 'positive');
  });

  test('a preset reloads every bound source once; refresh refetches', async ({ request, page }) => {
    const key = await view(request, dashboard());
    await signIn(page);
    const reads = aggregateReads(page, collection());
    await page.goto(path(key));
    await expect(page.getByTestId('view-node-total').getByTestId('kn-stat-value')).toHaveText('3');
    // stateInit wrote the range before any source started: three sources, three reads (spec R31, R36).
    await expect.poll(() => reads.length).toBe(3);
    expect(new Set(reads).size).toBe(3);
    await page.getByTestId('kn-date-range-preset-7d').click();
    await expect(page.getByTestId('kn-date-range-preset-7d')).toHaveAttribute('aria-pressed', 'true');
    // Seven days hold all five rows; the previous seven days none (no delta ratio: compare is 0).
    await expect(page.getByTestId('view-node-total').getByTestId('kn-stat-value')).toHaveText('5');
    await expect.poll(() => reads.length).toBe(6);
    await page.getByTestId('kn-date-range-refresh').click();
    await expect.poll(() => reads.length).toBe(9);
  });
});

test.describe('P8.36 chart labels and order', forSlice('p8/36'), () => {
  // R37–R40: no label path is written; the options' labels show, in option order, on horizontal bars.
  test('bars show option labels and a choice still writes the key', async ({ page, request }) => {
    const values = [['new', 'New deal'], ['agreed', 'Agreed terms'], ['closed', 'Closed out']].map(([value, label]) => ({ value, label, active: true }));
    const own = await createCollection(request, [
      { name: 'title', type: 'STRING' }, { name: 'stage', type: 'PICKLIST', picklist: { values } },
    ], access);
    let made: { id: string; name: string } | null = null;
    try {
      for (const [title, stage] of [['First', 'closed'], ['Second', 'agreed'], ['Third', 'new'], ['Fourth', 'agreed']] as const) {
        await createRecord(request, own.name, { title, stage });
      }
      made = await createView(request, {
        ...definition([
          node('byStage', 'kn.chart', {
            title: 'By stage', kind: 'bar', orientation: 'horizontal', xOrder: 'options', source: 'stages',
            rows: ['data', 'attributes', 'groups'], x: ['key', 'stage'], measures: [{ value: ['count'], label: 'Deals' }], selectState: 'picked',
          }),
          node('list', 'kn.record-list', {
            collection: own.name, routes: { list: 'core.app.records', detail: 'core.app.record' },
            fixedFilters: [{ field: 'stage', op: 'eq', value: { $state: 'picked' } }],
          }),
        ]),
        state: { picked: { schema: { type: ['string', 'null'], maxLength: 40 }, default: 'new' } },
        sources: { stages: { kind: 'aggregate', collection: own.name, groupBy: ['stage'] } },
      });
      await signIn(page);
      await page.goto(path(made.name));
      const chart = page.getByTestId('view-node-byStage');
      await expect(chart.getByTestId('kn-chart-table').getByRole('rowheader')).toHaveText(['New deal', 'Agreed terms', 'Closed out']);
      const list = page.getByTestId('view-node-list');
      await expect(list).toContainText('Third');
      await chart.locator('[data-testid="kn-chart-mark"][data-x="agreed"]').click();
      await expect(list).toContainText('Second');
      await expect(list).toContainText('Fourth');
      await expect(list).not.toContainText('Third');
    } finally {
      if (made !== null) await dropView(request, made.id);
      await dropCollection(request, own);
    }
  });
});

test.describe('P11.04 chart kinds', forSlice('p11/04'), () => {
  // R26–R30: the kinds a published view draws from its own source; a report's are in report-builder-layout.spec.ts.
  test('share, scatter, stacked to 100% and a reference line', async ({ page, request }) => {
    const own = await createCollection(request, [
      { name: 'title', type: 'STRING' }, { name: 'region', type: 'STRING' }, { name: 'size', type: 'INTEGER' }, { name: 'days', type: 'INTEGER' },
    ], access);
    let made: { id: string; name: string } | null = null;
    const measures = (...names: Array<readonly [string, string]>): Json[] => names.map(([field, label]) => ({ value: ['sum', field], label }));
    const chart = (id: string, props: Json): Json => node(id, 'kn.chart', { source: 'regions', rows: ['data', 'attributes', 'groups'], x: ['key', 'region'], ...props });
    try {
      for (const [region, size, days] of [['North', 30, 10], ['South', 10, 30], ['West', 20, 20]] as const) {
        await createRecord(request, own.name, { title: region, region, size, days });
      }
      made = await createView(request, {
        ...definition([
          chart('ring', { title: 'Who has what', kind: 'share', measures: measures(['size', 'Size']) }),
          chart('dots', { title: 'Size and days', kind: 'scatter', measures: measures(['size', 'Size'], ['days', 'Days']) }),
          chart('parts', { title: 'Parts', kind: 'bar', stacked: 'percent', measures: measures(['size', 'Size'], ['days', 'Days']) }),
          chart('line', { title: 'Against a goal', kind: 'bar', measures: measures(['size', 'Size']), reference: 25, referenceLabel: 'Goal' }),
        ]),
        sources: { regions: { kind: 'aggregate', collection: own.name, groupBy: ['region'], sumOf: ['size', 'days'] } },
      });
      await signIn(page);
      await page.goto(path(made.name));
      const ring = page.getByTestId('view-node-ring');
      await expect(ring.getByTestId('kn-chart-part')).toHaveCount(3);
      await expect(ring.getByTestId('kn-chart-total')).toContainText('60');
      await expect(ring.getByTestId('kn-chart-part').first()).toContainText('50');
      await expect(page.getByTestId('view-node-dots').getByTestId('kn-chart-mark')).toHaveCount(3);
      await expect(page.getByTestId('view-node-dots').getByTestId('kn-chart-axes')).toContainText('Days');
      await expect(page.getByTestId('view-node-parts').getByRole('img')).toContainText('100');
      await expect(page.getByTestId('view-node-line').getByTestId('kn-chart-reference')).toBeVisible();
      await expect(page.getByTestId('view-node-line').getByTestId('kn-chart-table')).toContainText('Goal');
      for (const colorScheme of ['light', 'dark'] as const) {
        await page.emulateMedia({ colorScheme });
        expect(await axeFindings(page)).toEqual([]);
      }
      // Parts are told apart by pattern where colors are not the theme's.
      await page.emulateMedia({ forcedColors: 'active' });
      await expect(ring.locator('svg pattern').first()).toBeAttached();
    } finally {
      if (made !== null) await dropView(request, made.id);
      await dropCollection(request, own);
    }
  });
});
