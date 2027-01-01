/**
 * P5.18 kn-observability: metrics and dashboards (kn-dev specs/p5/18-metrics-dashboards.md §6).
 * Every case needs slice p5/18 and a Phase 5 test stack whose trace store derives span metrics into
 * the metrics store (spec p5/18 C2, C19).
 *
 * Tenant isolation is the point of the isolation case: tenant B's requests are never counted in
 * tenant A's numbers (C2–C5), and no filter value can add PromQL (C4, C10). Counts are compared,
 * never asserted exact (support/metrics.ts).
 *
 * Status (2026-11-18): written with the spec; not yet run. Tokens are never printed.
 */
import { expect } from '@playwright/test';

import { admin, call, expectError, member, need, raw, resourcesOf, show, until } from '../support/api';
import { signIn, test, uiPath } from '../support/browser';
import {
  METRICS,
  METRICS_WAIT_MS,
  endpoints,
  num,
  openSocket,
  series,
  since,
  summary,
  summaryOf,
  totalRequests,
  waitForEndpoint,
  waitForSummary,
} from '../support/metrics';
import {
  anonymous,
  browserConfigured,
  expectParameterError,
  platformAdmin,
  platformValue,
  removePlatformSetting,
  tenantB,
  traced,
  writePlatformSetting,
} from '../support/observability';
import { forSlice } from '../support/slices';

/** A path of tenant A's API every stack serves to its admin with `200`. */
const PROBE = '/api/collections';

/** PROBE's route id (core's record API). */
const PROBE_ROUTE = 'core.api';

/** The realtime socket's route id. The shell opens one in every browser case, so a case that needs a latency names its route. */
const SOCKET_ROUTE = 'realtime.socket';

const ISO = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d+)?Z$/;
const LATENCY_KEYS = ['avg', 'p50', 'p95', 'p99'];

function latencyOf(attributes: Record<string, unknown>): Record<string, unknown> {
  const latency = attributes.latencyMs;
  expect(typeof latency === 'object' && latency !== null, `latencyMs in ${JSON.stringify(attributes)}`).toBe(true);
  const record = latency as Record<string, unknown>;
  expect(Object.keys(record).sort()).toEqual([...LATENCY_KEYS].sort());
  for (const key of LATENCY_KEYS) expect(record[key] === null || typeof record[key] === 'number').toBe(true);
  return record;
}

test.describe('P5.18 metrics summary', forSlice('p5/18'), () => {
  test("a tenant's requests are counted in its summary", async ({ request }) => {
    const start = Date.now() - 60_000;
    for (let i = 0; i < 5; i++) {
      const { result } = await traced(request, admin, PROBE);
      expect(result.status, show(result)).toBe(200);
    }
    const counted = await waitForSummary(request, admin, () => ({ ...since(start), 'filter[route]': PROBE_ROUTE }), 'requests', 1);
    expect(counted.id).toBe('summary');
    for (const name of ['requests', 'clientErrors', 'serverErrors', 'authFailures', 'rateLimited']) {
      expect(Number.isInteger(num(counted, name)), name).toBe(true);
    }
    const rate = counted.attributes.errorRate;
    expect(typeof rate).toBe('number');
    expect(rate as number).toBeGreaterThanOrEqual(0);
    expect(rate as number).toBeLessThanOrEqual(1);
    expect(typeof latencyOf(counted.attributes).p95).toBe('number');
  });

  test('the summary is JSON:API', async ({ request }) => {
    const result = await summary(request, admin);
    summaryOf(result);
    expect(result.headers['content-type']).toContain('application/vnd.api+json');
    const meta = result.body.meta as Record<string, unknown> | undefined;
    expect(typeof meta?.sampleRatio).toBe('number');
    expect(String(meta?.from)).toMatch(ISO);
    expect(String(meta?.to)).toMatch(ISO);
  });

  test("the edge's refusals count as client errors and auth failures", async ({ request }) => {
    const start = Date.now() - 60_000;
    for (let i = 0; i < 3; i++) {
      const { result } = await traced(request, anonymous, PROBE);
      expect(result.status, show(result)).toBe(401);
    }
    const counted = await waitForSummary(request, admin, () => since(start), 'authFailures', 1);
    expect(num(counted, 'clientErrors')).toBeGreaterThanOrEqual(num(counted, 'authFailures'));
    expect(counted.attributes.errorRate as number).toBeGreaterThan(0);
  });

  test('the range must be ordered and within the maximum', async ({ request }) => {
    const now = Date.now();
    const reversed = await summary(request, admin, {
      'filter[from]': new Date(now).toISOString(),
      'filter[to]': new Date(now - 3_600_000).toISOString(),
    });
    expectError(reversed, 400, 'INVALID_RANGE');
    const long = await summary(request, admin, {
      'filter[from]': new Date(now - 400 * 86_400_000).toISOString(),
      'filter[to]': new Date(now).toISOString(),
    });
    const error = expectError(long, 400, 'RANGE_TOO_LONG');
    expect(typeof error.meta?.maxHours).toBe('number');
    const month = await summary(request, admin, {
      'filter[from]': new Date(now - 30 * 86_400_000).toISOString(),
      'filter[to]': new Date(now).toISOString(),
    });
    summaryOf(month);
  });

  test('a bad filter value is refused with its parameter', async ({ request }) => {
    const cases: [string, string][] = [
      ['filter[from]', 'yesterday'],
      ['filter[method]', 'FETCH'],
      ['filter[route]', 'Has Space'],
      ['filter[route]', 'x'.repeat(201)],
    ];
    for (const [parameter, value] of cases) {
      expectParameterError(await summary(request, admin, { [parameter]: value }), 400, 'INVALID_FILTER', parameter);
    }
  });

  test('an unknown parameter is refused', async ({ request }) => {
    for (const parameter of ['filter[tenant]', 'metric', 'step']) {
      expectParameterError(await summary(request, admin, { [parameter]: 'x' }), 400, 'INVALID_QUERY', parameter);
    }
  });
});

test.describe('P5.18 metric series', forSlice('p5/18'), () => {
  test('requests is one point per step across the range', async ({ request }) => {
    await traced(request, admin, PROBE);
    const to = Date.now();
    const from = to - 3_600_000;
    const result = await series(request, admin, {
      'filter[metric]': 'requests',
      'filter[from]': new Date(from).toISOString(),
      'filter[to]': new Date(to).toISOString(),
    });
    expect(result.status, show(result)).toBe(200);
    const rows = resourcesOf(result);
    expect(rows).toHaveLength(1);
    const [row] = rows;
    expect(row.type).toBe('metric-series');
    expect(row.id).toBe('requests');
    expect(row.attributes).toMatchObject({ metric: 'requests', quantile: null, unit: 'requests-per-second', stepSeconds: 60 });
    const points = row.attributes.points as { at: string; value: number | null }[];
    expect(points.length).toBeGreaterThanOrEqual(59);
    expect(points.length).toBeLessThanOrEqual(61);
    const times = points.map((point) => Date.parse(point.at));
    for (let i = 1; i < times.length; i++) expect(times[i] - times[i - 1]).toBe(60_000);
    for (const point of points) expect(typeof point.value).toBe('number');
  });

  test('latency has one series per quantile in milliseconds', async ({ request }) => {
    const all = await series(request, admin, { 'filter[metric]': 'latency' });
    expect(all.status, show(all)).toBe(200);
    expect(resourcesOf(all).map((row) => row.id).sort()).toEqual(['latency.p50', 'latency.p95', 'latency.p99']);
    for (const row of resourcesOf(all)) {
      expect(row.attributes.unit).toBe('ms');
      for (const point of row.attributes.points as { value: unknown }[]) {
        expect(point.value === null || typeof point.value === 'number').toBe(true);
      }
    }
    const one = await series(request, admin, { 'filter[metric]': 'latency', 'filter[quantile]': 'p95' });
    expect(one.status, show(one)).toBe(200);
    expect(resourcesOf(one).map((row) => row.attributes.quantile)).toEqual(['p95']);
    expectParameterError(
      await series(request, admin, { 'filter[metric]': 'latency', 'filter[quantile]': 'p90' }),
      400,
      'INVALID_FILTER',
      'filter[quantile]',
    );
  });

  test('filter[step] is bounded by the minimum step and the point cap', async ({ request }) => {
    const to = Date.now();
    const day = { 'filter[from]': new Date(to - 86_400_000).toISOString(), 'filter[to]': new Date(to).toISOString() };
    const tooSmall = await series(request, admin, { 'filter[metric]': 'requests', 'filter[step]': 1, ...day });
    expect(typeof expectError(tooSmall, 400, 'STEP_TOO_SMALL').meta?.minStepSeconds).toBe('number');
    // A day at 60 s is 1440 points: over the cap of 1000.
    expectError(await series(request, admin, { 'filter[metric]': 'requests', 'filter[step]': 60, ...day }), 400, 'STEP_TOO_SMALL');
    expectParameterError(
      await series(request, admin, { 'filter[metric]': 'requests', 'filter[step]': 86_401, ...day }),
      400,
      'INVALID_FILTER',
      'filter[step]',
    );
    const ok = await series(request, admin, { 'filter[metric]': 'requests', 'filter[step]': 300, ...day });
    expect(ok.status, show(ok)).toBe(200);
    expect(resourcesOf(ok)[0].attributes.stepSeconds).toBe(300);
  });

  test('an unknown metric is refused', async ({ request }) => {
    for (const value of ['active_requests', 'requests_by_route', 'up', '']) {
      expectParameterError(await series(request, admin, { 'filter[metric]': value }), 400, 'INVALID_FILTER', 'filter[metric]');
    }
    expectParameterError(await series(request, admin), 400, 'INVALID_FILTER', 'filter[metric]');
    for (const metric of METRICS) {
      const result = await series(request, admin, { 'filter[metric]': metric });
      expect(result.status, `${metric}: ${show(result)}`).toBe(200);
    }
  });

  test('a filter value cannot add PromQL', async ({ request }) => {
    const hostile: [string, string][] = [
      ['filter[route]', 'core.api"} or vector(1) #'],
      ['filter[route]', 'core.api",kn_tenant_id!="'],
      ['filter[method]', 'GET|POST'],
      ['filter[method]', 'GET"} or {'],
      ['filter[step]', '1m])) or sum(rate(x[1m'],
      ['filter[quantile]', '0.5) or vector(1'],
    ];
    for (const [parameter, value] of hostile) {
      const result = await series(request, admin, { 'filter[metric]': 'latency', [parameter]: value });
      expectParameterError(result, 400, 'INVALID_FILTER', parameter);
    }
  });
});

test.describe('P5.18 metric endpoints', forSlice('p5/18'), () => {
  test('an endpoint lists its counts and latency', async ({ request }) => {
    const start = Date.now() - 60_000;
    for (let i = 0; i < 3; i++) await traced(request, admin, PROBE);
    const params = () => ({ ...since(start), 'filter[route]': PROBE_ROUTE, 'filter[method]': 'GET', 'page[size]': 100 });
    const row = await waitForEndpoint(request, admin, params, (item) => Number(item.attributes.requests ?? 0) > 0);
    expect(row.type).toBe('metric-endpoints');
    expect(row.attributes.method).toBe('GET');
    expect(typeof row.attributes.route).toBe('string');
    expect(row.id).toBe(`GET ${String(row.attributes.route)}`);
    for (const name of ['requests', 'clientErrors', 'serverErrors']) expect(Number.isInteger(num(row, name)), name).toBe(true);
    expect(typeof row.attributes.statuses).toBe('object');
    expect(typeof latencyOf(row.attributes).p50).toBe('number');
  });

  test('a realtime socket is counted and has no latency', async ({ request }) => {
    const start = Date.now() - 60_000;
    for (let i = 0; i < 3; i++) expect(await openSocket(admin, 1_000)).toBe(101);
    const params = () => ({ ...since(start), 'filter[route]': SOCKET_ROUTE });
    const row = await waitForEndpoint(request, admin, params, (item) => Number(item.attributes.requests ?? 0) > 0);
    expect(row.attributes.route).toBe(SOCKET_ROUTE);
    expect(latencyOf(row.attributes)).toEqual({ avg: null, p50: null, p95: null, p99: null });
  });

  test('sort orders the rows and an unknown sort is refused', async ({ request }) => {
    await traced(request, admin, PROBE);
    for (const [sort, key] of [
      ['-requests', 'requests'],
      ['-p95', 'p95'],
    ] as const) {
      const result = await endpoints(request, admin, { sort, 'page[size]': 100 });
      expect(result.status, show(result)).toBe(200);
      const values = resourcesOf(result).map((row) =>
        key === 'requests' ? Number(row.attributes.requests) : Number(latencyOf(row.attributes).p95 ?? -1),
      );
      expect([...values].sort((a, b) => b - a)).toEqual(values);
    }
    for (const sort of ['tenant', '-startedAt', 'requests,p95']) {
      expectParameterError(await endpoints(request, admin, { sort }), 400, 'INVALID_QUERY', 'sort');
    }
  });

  test('page size is bounded', async ({ request }) => {
    for (const size of [0, 101]) {
      expectParameterError(await endpoints(request, admin, { 'page[size]': size }), 400, 'INVALID_FILTER', 'page[size]');
    }
    const one = await endpoints(request, admin, { 'page[size]': 1 });
    expect(one.status, show(one)).toBe(200);
    expect(resourcesOf(one).length).toBeLessThanOrEqual(1);
    expect(typeof (one.body.meta as Record<string, unknown> | undefined)?.total).toBe('number');
  });

  test('filter[hasErrors] lists failing endpoints with their statuses', async ({ request }) => {
    const start = Date.now() - 60_000;
    const { result } = await traced(request, anonymous, PROBE);
    expect(result.status, show(result)).toBe(401);
    const row = await waitForEndpoint(request, admin, () => ({ ...since(start), 'filter[hasErrors]': 'true', 'page[size]': 100 }), (item) => {
      const statuses = item.attributes.statuses as Record<string, unknown> | undefined;
      return Number(statuses?.['401'] ?? 0) > 0;
    });
    expect(num(row, 'clientErrors')).toBeGreaterThan(0);
    const failing = await endpoints(request, admin, { ...since(start), 'filter[hasErrors]': 'true', 'page[size]': 100 });
    for (const item of resourcesOf(failing)) {
      expect(num(item, 'clientErrors') + num(item, 'serverErrors')).toBeGreaterThan(0);
      for (const status of Object.keys(item.attributes.statuses as Record<string, unknown>)) {
        expect(Number(status)).toBeGreaterThanOrEqual(400);
      }
    }
    expectParameterError(await endpoints(request, admin, { 'filter[hasErrors]': 'yes' }), 400, 'INVALID_FILTER', 'filter[hasErrors]');
  });

  test('filter[route] restricts the rows', async ({ request }) => {
    await traced(request, admin, PROBE);
    const all = await endpoints(request, admin, { 'page[size]': 100 });
    expect(all.status, show(all)).toBe(200);
    const route = resourcesOf(all).find((row) => typeof row.attributes.route === 'string')?.attributes.route;
    test.skip(route === undefined, 'no endpoint with a route yet');
    const only = await endpoints(request, admin, { 'filter[route]': String(route), 'page[size]': 100 });
    expect(only.status, show(only)).toBe(200);
    expect(resourcesOf(only).length).toBeGreaterThan(0);
    for (const row of resourcesOf(only)) expect(row.attributes.route).toBe(route);
  });

  test("the module's own calls are left out", async ({ request }) => {
    for (let i = 0; i < 3; i++) await summary(request, admin);
    const result = await endpoints(request, admin, { 'page[size]': 100 });
    expect(result.status, show(result)).toBe(200);
    for (const row of resourcesOf(result)) expect(String(row.attributes.route)).not.toMatch(/^module\.kn-observability\./);
  });
});

test.describe('P5.18 metrics isolation', forSlice('p5/18'), () => {
  test("another tenant's requests are never counted", async ({ request }) => {
    const b = need(tenantB, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN');
    const start = Date.now() - 60_000;
    const params = () => ({ ...since(start), 'filter[method]': 'HEAD', 'page[size]': 100 });
    const aBefore = totalRequests(await endpoints(request, admin, params()));
    // Anonymous HEAD requests on tenant B's API: the edge answers 401 for B. Almost nothing else
    // sends HEAD to tenant A, so tenant A's HEAD count must not rise by B's burst.
    const burst = 40;
    for (let i = 0; i < burst; i++) {
      const result = await raw(request, 'HEAD', `${b.base}${PROBE}`);
      expect(result.status).toBe(401);
    }
    const bLast = await until(
      () => endpoints(request, b, params()),
      (result) => result.status === 200 && totalRequests(result) >= burst / 2,
      METRICS_WAIT_MS,
    );
    const bCount = totalRequests(bLast);
    expect(bCount, show(bLast)).toBeGreaterThanOrEqual(burst / 2);
    const aAfter = totalRequests(await endpoints(request, admin, params()));
    expect(aAfter - aBefore).toBeLessThan(burst / 2);
    const aSummary = summaryOf(await summary(request, admin, { ...since(start), 'filter[method]': 'HEAD' }));
    expect(num(aSummary, 'requests')).toBeLessThan(aBefore + burst / 2);
    const aSeries = await series(request, admin, { ...since(start), 'filter[metric]': 'requests', 'filter[method]': 'HEAD' });
    expect(aSeries.status, show(aSeries)).toBe(200);
    const step = Number(resourcesOf(aSeries)[0].attributes.stepSeconds);
    const points = resourcesOf(aSeries)[0].attributes.points as { value: number | null }[];
    const counted = points.reduce((sum, point) => sum + (point.value ?? 0) * step, 0);
    expect(counted).toBeLessThan(aBefore + burst / 2);
  });

  test('requests to no tenant are never counted', async ({ request }) => {
    const start = Date.now() - 60_000;
    const params = () => ({ ...since(start), 'filter[method]': 'HEAD', 'page[size]': 100 });
    const before = totalRequests(await endpoints(request, admin, params()));
    // A slug no tenant has: the edge resolves no tenant, so its entry spans carry none (spec p5/17 C2).
    const unknown = admin.base.replace(/\/[^/]+$/, `/kn-no-tenant-${Date.now().toString(36)}`);
    const burst = 40;
    for (let i = 0; i < burst; i++) await raw(request, 'HEAD', `${unknown}${PROBE}`);
    // Give the generator the time it takes to count tenant A's own requests in the cases above.
    const { result } = await traced(request, admin, PROBE);
    expect(result.status, show(result)).toBe(200);
    await waitForSummary(request, admin, () => since(start), 'requests', 1);
    const after = totalRequests(await endpoints(request, admin, params()));
    expect(after - before).toBeLessThan(burst / 2);
  });

  test('a member without the permission is refused', async ({ request }) => {
    const user = need(member, 'needs MEMBER_TOKEN');
    for (const result of [
      await summary(request, user),
      await series(request, user, { 'filter[metric]': 'requests' }),
      await endpoints(request, user),
    ]) {
      expect(result.status, show(result)).toBe(403);
    }
  });

  test('an anonymous caller is refused', async ({ request }) => {
    for (const result of [
      await summary(request, anonymous),
      await series(request, anonymous, { 'filter[metric]': 'requests' }),
      await endpoints(request, anonymous),
    ]) {
      expect(result.status, show(result)).toBe(401);
    }
  });
});

test.describe('P5.18 metrics backend', forSlice('p5/18'), () => {
  test('an unreachable metrics store answers 424, never zeros', async ({ request }) => {
    const operator = need(platformAdmin, 'needs PLATFORM_BASE_URL and PLATFORM_TOKEN');
    const key = 'observability.metrics.query-url';
    const before = await platformValue(request, operator, key);
    try {
      // Port 9 (discard) on the loopback: nothing answers there in any stack.
      await writePlatformSetting(request, operator, key, 'http://127.0.0.1:9');
      for (const read of [
        () => summary(request, admin),
        () => series(request, admin, { 'filter[metric]': 'requests' }),
        () => endpoints(request, admin),
      ]) {
        const result = await until(read, (answer) => answer.status === 424, 30_000);
        expect(expectError(result, 424, 'TELEMETRY_UNAVAILABLE').meta?.backend).toBe('metrics');
      }
    } finally {
      if (before === undefined) await removePlatformSetting(request, operator, key);
      else await writePlatformSetting(request, operator, key, before);
    }
    const restored = await until(() => summary(request, admin), (result) => result.status === 200, 30_000);
    expect(restored.status, show(restored)).toBe(200);
  });
});

test.describe('P5.18 metrics settings', forSlice('p5/18'), () => {
  test('the metrics settings are platform settings', async ({ request }) => {
    // A platform-exposure setting is not found for a tenant admin (spec p1/04 → Errors).
    const hidden = await call(request, admin, 'GET', '/api/admin/settings/observability.metrics.query-url');
    expect(hidden.status, show(hidden)).toBe(404);
    const operator = need(platformAdmin, 'needs PLATFORM_BASE_URL and PLATFORM_TOKEN');
    const listed = await call(request, operator, 'GET', '/api/admin/settings?filter%5Bcategory%5D%5Beq%5D=observability');
    expect(listed.status, show(listed)).toBe(200);
    const keys = resourcesOf(listed).map((row) => String(row.attributes.key ?? row.id));
    for (const key of [
      'observability.metrics.query-url',
      'observability.metrics.calls-metric',
      'observability.metrics.latency-metric',
      'observability.metrics.max-range-hours',
      'observability.metrics.min-step-seconds',
    ]) {
      expect(keys, key).toContain(key);
    }
  });

  test('the tenant observability settings route is gone', async ({ request }) => {
    const result = await call(request, admin, 'GET', '/api/admin/observability-settings');
    expect(result.status, show(result)).toBe(404);
  });
});

test.describe('P5.18 dashboards', forSlice('p5/18'), () => {
  test('(browser) the overview shows its tiles and charts', async ({ page, request }) => {
    test.skip(!browserConfigured(), 'needs UI_BASE_URL, UI_TENANT_SLUG, UI_USERNAME and UI_PASSWORD');
    await traced(request, admin, PROBE);
    await signIn(page);
    await page.goto(uiPath('/m/kn-observability/overview'));
    // The page is a catalog view (kn-dev spec p4/16 C10): kn.stat tiles and kn.chart parts, each
    // under its node's `view-node-<id>`.
    await expect(page.getByTestId('view-node-tile-requests').getByTestId('kn-stat-value')).toBeVisible({ timeout: 60_000 });
    for (const chart of ['chart-requests', 'chart-latency']) {
      await expect(page.getByTestId(`view-node-${chart}`).getByTestId('kn-chart')).toBeVisible({ timeout: 60_000 });
      await expect(page.getByTestId(`view-node-${chart}`).getByTestId('kn-chart-error')).toHaveCount(0);
    }
  });

  test("(browser) endpoint performance opens an endpoint's requests", async ({ page, request }) => {
    test.skip(!browserConfigured(), 'needs UI_BASE_URL, UI_TENANT_SLUG, UI_USERNAME and UI_PASSWORD');
    const start = Date.now() - 60_000;
    await traced(request, admin, PROBE);
    // The probe's endpoint, which has requests in the last minute: the table spans a day by p95,
    // but the requests page reads the last hour, so the first row may have none in it.
    const probed = await waitForEndpoint(request, admin, () => ({ ...since(start), 'filter[method]': 'GET', 'page[size]': 100 }), (item) =>
      Number(item.attributes.requests ?? 0) > 0,
    );
    const route = String(probed.attributes.route);
    await signIn(page);
    await page.goto(uiPath('/m/kn-observability/performance'));
    const row = page
      .getByTestId('view-node-endpoints-table-row')
      .filter({ has: page.getByRole('cell', { name: route, exact: true }) })
      .filter({ has: page.getByRole('cell', { name: 'GET', exact: true }) });
    await expect(row).toBeVisible({ timeout: 60_000 });
    await row.getByTestId('view-node-endpoints-table-action').first().click();
    await expect.poll(() => new URL(page.url()).pathname).toMatch(/\/m\/kn-observability\/endpoints\/[^/]+\/[^/]+\/requests$/);
    await expect(page.getByTestId('view-node-requests-table-row').first()).toBeVisible({ timeout: 60_000 });
  });

  test('(browser) the error dashboard lists failing endpoints', async ({ page, request }) => {
    test.skip(!browserConfigured(), 'needs UI_BASE_URL, UI_TENANT_SLUG, UI_USERNAME and UI_PASSWORD');
    const start = Date.now() - 60_000;
    await traced(request, anonymous, PROBE);
    await waitForEndpoint(request, admin, () => ({ ...since(start), 'filter[hasErrors]': 'true', 'page[size]': 100 }), () => true);
    await signIn(page);
    await page.goto(uiPath('/m/kn-observability/errors'));
    const row = page.getByTestId('view-node-endpoints-table-row').first();
    await expect(row).toBeVisible({ timeout: 60_000 });
    await expect(page.getByTestId('view-node-tile-errorRate')).toBeVisible();
    await row.getByTestId('view-node-endpoints-table-action').first().click();
    await expect.poll(() => new URL(page.url()).pathname).toMatch(/\/m\/kn-observability\/endpoints\/[^/]+\/[^/]+\/requests$/);
  });

  test('(browser) a range preset is the range of every part of the page', async ({ page }) => {
    // kn-dev spec p4/16 C10: the range is view state, not the URL; each source binds it.
    test.skip(!browserConfigured(), 'needs UI_BASE_URL, UI_TENANT_SLUG, UI_USERNAME and UI_PASSWORD');
    await signIn(page);
    await page.goto(uiPath('/m/kn-observability/overview'));
    const preset = page.getByTestId('view-node-range').getByTestId('kn-date-range-preset-6h');
    await preset.click();
    await expect(preset).toHaveAttribute('aria-pressed', 'true', { timeout: 60_000 });
    await expect(page.getByTestId('view-node-tile-requests').getByTestId('kn-stat-value')).toBeVisible({ timeout: 60_000 });
  });

  test('(browser) the dashboards are in the setup hub', async ({ page }) => {
    test.skip(!browserConfigured(), 'needs UI_BASE_URL, UI_TENANT_SLUG, UI_USERNAME and UI_PASSWORD');
    await signIn(page);
    await page.goto(uiPath('/setup'));
    for (const name of ['Overview', 'Endpoint performance', 'Errors']) {
      await expect(page.getByRole('link', { name }).first()).toBeVisible({ timeout: 60_000 });
    }
  });
});
