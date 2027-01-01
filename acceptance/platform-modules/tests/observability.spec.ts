/**
 * P5.17 kn-observability: the tenant's request log, request detail and logs (kn-dev
 * specs/p5/17-observability.md §6). Every case needs slice p5/17 and a Phase 5 test stack whose
 * services export to the LGTM backends (spec p5/17 C32).
 *
 * Tenant isolation is the point of most cases: tenant B's requests and log lines never reach tenant
 * A's admin, and no filter value can widen a query (C14–C16). A case finds its own request by the
 * request id the edge answered with, and waits for its telemetry to land (support/observability.ts).
 *
 * Status (2026-11-14): written with the spec and revised after the reviewer bot (spec §9); not yet
 * run. Tokens are never printed.
 */
import { expect } from '@playwright/test';

import { admin, call, errorsOf, expectError, member, need, resourceOf, resourcesOf, show, until } from '../support/api';
import { signIn, test, uiPath } from '../support/browser';
import {
  DEFAULT_EXPOSED_SPAN_ATTRIBUTES,
  anonymous,
  browserConfigured,
  platformAdmin,
  tenantB,
  TELEMETRY_WAIT_MS,
  TRACE_ID,
  expectParameterError,
  listLogs,
  listRequests,
  platformValue,
  randomTraceId,
  removePlatformSetting,
  requestDetail,
  spansOf,
  traced,
  waitForLogs,
  waitForRequest,
  writePlatformSetting,
} from '../support/observability';
import { registerSecret } from '../support/run-secrets';
import { forSlice } from '../support/slices';

const ISO = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d+)?Z$/;
const SPAN_ID = /^[0-9a-f]{16}$/;
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;

/** A path of tenant A's API every stack serves to its admin with `200`. */
const PROBE = '/api/collections';

test.describe('P5.17 request log', forSlice('p5/17'), () => {
  test('a request through the edge is listed by its request id', async ({ request }) => {
    const { result, requestId } = await traced(request, admin, `${PROBE}?page%5Bsize%5D=1`);
    expect(result.status, show(result)).toBe(200);
    const row = await waitForRequest(request, admin, requestId);
    expect(row.type).toBe('requests');
    expect(row.id).toMatch(SPAN_ID);
    expect(String(row.attributes.traceId)).toMatch(TRACE_ID);
    expect(row.attributes).toMatchObject({ spanId: row.id, requestId, method: 'GET', status: 200 });
    expect(String(row.attributes.path)).toMatch(/\/api\/collections$/);
    expect(String(row.attributes.path)).not.toContain('?');
    expect(typeof row.attributes.route).toBe('string');
    expect(String(row.attributes.startedAt)).toMatch(ISO);
    expect(typeof row.attributes.durationMs).toBe('number');
    expect(row.attributes.durationMs as number).toBeGreaterThanOrEqual(0);
    expect(String(row.attributes.user)).toMatch(UUID);
  });

  test('the list is JSON:API', async ({ request }) => {
    const result = await listRequests(request, admin);
    expect(result.status, show(result)).toBe(200);
    expect(result.headers['content-type']).toContain('application/vnd.api+json');
    expect(Array.isArray(result.body.data), show(result)).toBe(true);
    expect(typeof (result.body.meta as Record<string, unknown> | undefined)?.sampleRatio).toBe('number');
  });

  test('a request the edge refuses for the tenant is listed with its status', async ({ request }) => {
    const { result, requestId } = await traced(request, anonymous, PROBE);
    expect(result.status, show(result)).toBe(401);
    const row = await waitForRequest(request, admin, requestId);
    expect(row.attributes).toMatchObject({ requestId, status: 401, user: null });
  });

  test('rows are newest first', async ({ request }) => {
    for (let i = 0; i < 3; i++) await traced(request, admin, PROBE);
    const { requestId } = await traced(request, admin, PROBE);
    await waitForRequest(request, admin, requestId);
    const result = await listRequests(request, admin, { 'page[size]': 20 });
    expect(result.status, show(result)).toBe(200);
    const started = resourcesOf(result).map((row) => Date.parse(String(row.attributes.startedAt)));
    expect(started.length).toBeGreaterThan(1);
    expect([...started].sort((a, b) => b - a)).toEqual(started);
  });

  test('filter[status] takes a class or an exact status', async ({ request }) => {
    const { requestId } = await traced(request, anonymous, PROBE);
    await waitForRequest(request, admin, requestId);
    const byClass = await listRequests(request, admin, { 'filter[status]': '4xx' });
    expect(byClass.status, show(byClass)).toBe(200);
    expect(resourcesOf(byClass).length).toBeGreaterThan(0);
    for (const row of resourcesOf(byClass)) expect(row.attributes.status as number).toBeGreaterThanOrEqual(400);
    for (const row of resourcesOf(byClass)) expect(row.attributes.status as number).toBeLessThan(500);
    const exact = await listRequests(request, admin, { 'filter[status]': 401 });
    expect(exact.status, show(exact)).toBe(200);
    expect(resourcesOf(exact).length).toBeGreaterThan(0);
    for (const row of resourcesOf(exact)) expect(row.attributes.status).toBe(401);
  });

  test('filter[method] lists only that method', async ({ request }) => {
    const { requestId } = await traced(request, admin, PROBE);
    await waitForRequest(request, admin, requestId);
    const result = await listRequests(request, admin, { 'filter[method]': 'GET' });
    expect(result.status, show(result)).toBe(200);
    expect(resourcesOf(result).length).toBeGreaterThan(0);
    for (const row of resourcesOf(result)) expect(row.attributes.method).toBe('GET');
  });

  test('a bad filter value is refused with its parameter', async ({ request }) => {
    const cases: [string, string][] = [
      ['filter[method]', 'FETCH'],
      ['filter[status]', '6xx'],
      ['filter[status]', '99'],
      ['filter[user]', 'not-a-uuid'],
      ['filter[requestId]', 'has space'],
      ['filter[minDurationMs]', '-1'],
      ['filter[path]', 'x'.repeat(201)],
      ['filter[from]', 'yesterday'],
      ['page[cursor]', 'not-a-cursor'],
    ];
    for (const [parameter, value] of cases) {
      expectParameterError(await listRequests(request, admin, { [parameter]: value }), 400, 'INVALID_FILTER', parameter);
    }
  });

  test('an unknown parameter is refused', async ({ request }) => {
    const unknown = await listRequests(request, admin, { 'filter[tenant]': 'x' });
    expectParameterError(unknown, 400, 'INVALID_QUERY', 'filter[tenant]');
    const sort = await listRequests(request, admin, { sort: 'startedAt' });
    expect(sort.status, show(sort)).toBe(400);
  });

  test('a status filter cannot add an alternative', async ({ request }) => {
    for (const value of ['200 || true', '200) || (true', '200 && span.kn.tenant.id != ""']) {
      expectParameterError(await listRequests(request, admin, { 'filter[status]': value }), 400, 'INVALID_FILTER', 'filter[status]');
    }
  });

  test('filter[path] is a literal, not a pattern', async ({ request }) => {
    const { requestId } = await traced(request, admin, PROBE);
    await waitForRequest(request, admin, requestId);
    for (const value of ['.*', '.+', 'api/col.ections', '[a-z]']) {
      const result = await listRequests(request, admin, { 'filter[path]': value });
      expect(result.status, show(result)).toBe(200);
      for (const row of resourcesOf(result)) expect(String(row.attributes.path)).toContain(value);
    }
    const literal = await listRequests(request, admin, { 'filter[path]': '/api/collections' });
    expect(literal.status, show(literal)).toBe(200);
    expect(resourcesOf(literal).length).toBeGreaterThan(0);
  });

  test('a quoted path filter cannot cancel the tenant matcher', async ({ request }) => {
    const b = need(tenantB, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN');
    const { requestId } = await traced(request, b, PROBE);
    await waitForRequest(request, b, requestId);
    for (const value of ['" || span.kn.tenant.id != "', '"} | {', '\\" || true || \\"', 'collections" || true || "']) {
      const result = await listRequests(request, admin, { 'filter[path]': value, 'page[size]': 100 });
      expect(result.status, show(result)).toBe(200);
      expect(resourcesOf(result).map((row) => row.attributes.requestId)).not.toContain(requestId);
      for (const row of resourcesOf(result)) expect(String(row.attributes.path)).toContain(value);
    }
  });

  test('page size is bounded and links.next pages back in time', async ({ request }) => {
    for (const size of [0, 101]) {
      expectParameterError(await listRequests(request, admin, { 'page[size]': size }), 400, 'INVALID_FILTER', 'page[size]');
    }
    await traced(request, admin, PROBE);
    const { requestId } = await traced(request, admin, PROBE);
    await waitForRequest(request, admin, requestId);
    const first = await listRequests(request, admin, { 'page[size]': 1 });
    expect(first.status, show(first)).toBe(200);
    expect(resourcesOf(first)).toHaveLength(1);
    const next = (first.body.links as Record<string, unknown> | undefined)?.next;
    expect(typeof next, show(first)).toBe('string');
    const nextUrl = new URL(String(next), 'http://base.invalid');
    const second = await call(request, admin, 'GET', `/modules/kn-observability/requests${nextUrl.search}`);
    expect(second.status, show(second)).toBe(200);
    expect(resourcesOf(second)).toHaveLength(1);
    const [a] = resourcesOf(first);
    const [b] = resourcesOf(second);
    expect(b.id).not.toBe(a.id);
    expect(Date.parse(String(b.attributes.startedAt))).toBeLessThanOrEqual(Date.parse(String(a.attributes.startedAt)));
  });

  test('a cursor is bound to its filters', async ({ request }) => {
    await traced(request, admin, PROBE);
    const { requestId } = await traced(request, admin, PROBE);
    await waitForRequest(request, admin, requestId);
    const first = await listRequests(request, admin, { 'filter[method]': 'GET', 'page[size]': 1 });
    expect(first.status, show(first)).toBe(200);
    const next = (first.body.links as Record<string, unknown> | undefined)?.next;
    expect(typeof next, show(first)).toBe('string');
    const cursor = new URL(String(next), 'http://base.invalid').searchParams.get('page[cursor]');
    expect(cursor, String(next)).not.toBeNull();
    const other = await listRequests(request, admin, { 'filter[method]': 'POST', 'page[size]': 1, 'page[cursor]': String(cursor) });
    expectParameterError(other, 400, 'INVALID_FILTER', 'page[cursor]');
  });

  test("the module's own calls are left out", async ({ request }) => {
    const { result, requestId } = await traced(request, admin, '/modules/kn-observability/requests?page%5Bsize%5D=1');
    expect(result.status, show(result)).toBe(200);
    const route = 'module.kn-observability.requests';
    const named = await until(
      () => listRequests(request, admin, { 'filter[requestId]': requestId, 'filter[route]': route }),
      (reply) => reply.status === 200 && resourcesOf(reply).length > 0,
      TELEMETRY_WAIT_MS,
    );
    expect(resourcesOf(named), show(named)).toHaveLength(1);
    const unnamed = await listRequests(request, admin, { 'filter[requestId]': requestId });
    expect(unnamed.status, show(unnamed)).toBe(200);
    expect(resourcesOf(unnamed)).toEqual([]);
  });

  test('the range must be ordered and within the maximum', async ({ request }) => {
    const now = Date.now();
    const at = (ms: number) => new Date(ms).toISOString();
    const reversed = await listRequests(request, admin, { 'filter[from]': at(now), 'filter[to]': at(now - 60_000) });
    expect(reversed.status, show(reversed)).toBe(400);
    expect(errorsOf(reversed).map((error) => error.code)).toContain('INVALID_RANGE');
    const tooLong = await listRequests(request, admin, { 'filter[from]': at(now - 721 * 3_600_000), 'filter[to]': at(now) });
    expect(tooLong.status, show(tooLong)).toBe(400);
    const error = errorsOf(tooLong).find((item) => item.code === 'RANGE_TOO_LONG');
    expect(error, show(tooLong)).toBeDefined();
    expect(typeof error?.meta?.maxHours).toBe('number');
    const day = await listRequests(request, admin, { 'filter[from]': at(now - 24 * 3_600_000), 'filter[to]': at(now) });
    expect(day.status, show(day)).toBe(200);
  });

  test("another tenant's request is never listed", async ({ request }) => {
    const b = need(tenantB, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN');
    const { requestId } = await traced(request, b, PROBE);
    const row = await waitForRequest(request, b, requestId);
    const byId = await listRequests(request, admin, { 'filter[requestId]': requestId });
    expect(byId.status, show(byId)).toBe(200);
    expect(resourcesOf(byId)).toEqual([]);
    const recent = await listRequests(request, admin, { 'page[size]': 100 });
    expect(recent.status, show(recent)).toBe(200);
    expect(resourcesOf(recent).map((item) => item.id)).not.toContain(row.id);
  });
});

test.describe('P5.17 request detail', forSlice('p5/17'), () => {
  test("the detail holds the request's spans as one tree", async ({ request }) => {
    const { requestId } = await traced(request, admin, PROBE);
    const row = await waitForRequest(request, admin, requestId);
    // The core span is exported after the edge's, and a span only when it ends, so after its
    // children: until its parent is exported a child is listed with `parentSpanId` null (spec p5/17
    // C13). Wait until the trace holds more than the entry span and every span hangs from it.
    const detail = await until(
      () => requestDetail(request, admin, String(row.attributes.traceId)),
      (result) => {
        if (result.status !== 200) return false;
        const listed = spansOf(resourceOf(result));
        const roots = listed.filter((span) => span.parentSpanId === null);
        return listed.length > 1 && roots.length === 1 && roots[0].spanId === row.id;
      },
      TELEMETRY_WAIT_MS,
    );
    expect(detail.status, show(detail)).toBe(200);
    const resource = resourceOf(detail);
    expect(resource).toMatchObject({ type: 'traces', id: row.attributes.traceId });
    const spans = spansOf(resource);
    expect(spans.length).toBeGreaterThan(1);
    const ids = new Set(spans.map((span) => String(span.spanId)));
    const roots = spans.filter((span) => span.parentSpanId === null);
    expect(roots.map((span) => span.spanId)).toEqual([row.id]);
    for (const span of spans) {
      if (span.parentSpanId !== null) expect(ids.has(String(span.parentSpanId)), JSON.stringify(span)).toBe(true);
      expect(String(span.startedAt)).toMatch(ISO);
      expect(typeof span.durationMs).toBe('number');
      expect(['ok', 'error', 'unset']).toContain(span.status);
      expect(typeof span.service).toBe('string');
    }
    const started = spans.map((span) => Date.parse(String(span.startedAt)));
    expect([...started].sort((a, b) => a - b)).toEqual(started);
  });

  test("another tenant's trace answers as an unknown one", async ({ request }) => {
    const b = need(tenantB, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN');
    const { requestId } = await traced(request, b, PROBE);
    const row = await waitForRequest(request, b, requestId);
    const theirs = await requestDetail(request, admin, String(row.attributes.traceId));
    const unknown = await requestDetail(request, admin, randomTraceId());
    expectError(theirs, 404, 'REQUEST_NOT_FOUND');
    expectError(unknown, 404, 'REQUEST_NOT_FOUND');
    const shape = (result: typeof theirs) =>
      errorsOf(result).map((error) => {
        const { status, code, title, detail } = error as Record<string, unknown>;
        return { status, code, title, detail };
      });
    expect(shape(theirs)).toEqual(shape(unknown));
    const own = await requestDetail(request, b, String(row.attributes.traceId));
    expect(own.status, show(own)).toBe(200);
  });

  test("the detail lists the trace's entry spans", async ({ request }) => {
    const { requestId } = await traced(request, admin, PROBE);
    const row = await waitForRequest(request, admin, requestId);
    const detail = await requestDetail(request, admin, String(row.attributes.traceId));
    expect(detail.status, show(detail)).toBe(200);
    const entries = resourceOf(detail).attributes.entries;
    expect(Array.isArray(entries), show(detail)).toBe(true);
    const list = (entries as Record<string, unknown>[]).filter((entry) => typeof entry === 'object' && entry !== null);
    expect(list.map((entry) => entry.id)).toContain(row.id);
    for (const entry of list) {
      expect(String(entry.id)).toMatch(SPAN_ID);
      expect(entry.traceId).toBe(row.attributes.traceId);
    }
    expect(list.find((entry) => entry.id === row.id)).toMatchObject({ requestId, method: 'GET', status: 200 });
  });

  test('a malformed trace id is refused', async ({ request }) => {
    for (const id of ['xyz', 'a'.repeat(31), 'a'.repeat(33), '0'.repeat(32), `${'g'.repeat(32)}`]) {
      expectError(await requestDetail(request, admin, id), 400, 'INVALID_TRACE_ID');
    }
    const { requestId } = await traced(request, admin, PROBE);
    const row = await waitForRequest(request, admin, requestId);
    const traceId = String(row.attributes.traceId);
    const upper = await requestDetail(request, admin, traceId.toUpperCase());
    expect(upper.status, show(upper)).toBe(200);
    expect(resourceOf(upper).id).toBe(traceId);
  });

  test('no query string or token reaches the detail or the logs', async ({ request }) => {
    const canary = registerSecret(`kn-obs-canary-${randomTraceId()}`);
    const { result, requestId } = await traced(request, admin, `${PROBE}?filter%5Bname%5D=${canary}`);
    expect(result.status, show(result)).not.toBe(500);
    const row = await waitForRequest(request, admin, requestId);
    const detail = await requestDetail(request, admin, String(row.attributes.traceId));
    expect(detail.status, show(detail)).toBe(200);
    const logs = await waitForLogs(request, admin, String(row.attributes.traceId));
    for (const text of [JSON.stringify(row), JSON.stringify(detail.body), JSON.stringify(logs)]) {
      expect(text).not.toContain(canary);
      expect(text).not.toMatch(/Bearer /i);
      expect(text).not.toContain(String(admin.token));
    }
  });

  test('span attributes are the exposed list only', async ({ request }) => {
    const { requestId } = await traced(request, admin, PROBE);
    const row = await waitForRequest(request, admin, requestId);
    const detail = await requestDetail(request, admin, String(row.attributes.traceId));
    expect(detail.status, show(detail)).toBe(200);
    for (const span of spansOf(resourceOf(detail))) {
      const attributes = span.attributes as Record<string, unknown>;
      for (const key of Object.keys(attributes)) expect(DEFAULT_EXPOSED_SPAN_ATTRIBUTES, `${key} on ${span.name}`).toContain(key);
      expect(attributes).not.toHaveProperty('kn.tenant.id');
      expect(attributes).not.toHaveProperty('url.query');
    }
  });
});

test.describe('P5.17 logs', forSlice('p5/17'), () => {
  test("a request's log lines are listed by its trace id", async ({ request }) => {
    const { requestId } = await traced(request, admin, PROBE);
    const row = await waitForRequest(request, admin, requestId);
    const lines = await waitForLogs(request, admin, String(row.attributes.traceId));
    for (const line of lines) {
      expect(line.type).toBe('logs');
      expect(line.attributes.traceId).toBe(row.attributes.traceId);
      expect(String(line.attributes.timestamp)).toMatch(ISO);
      expect(['trace', 'debug', 'info', 'warn', 'error']).toContain(line.attributes.level);
      // A name `filter[service]` takes, never Loki's `unknown_service`.
      expect(line.attributes.service).toMatch(/^[a-z0-9][a-z0-9-]{0,63}$/);
      expect(typeof line.attributes.message).toBe('string');
    }
    const service = String(lines[0].attributes.service);
    const ofService = await listLogs(request, admin, {
      'filter[traceId]': String(row.attributes.traceId),
      'filter[service]': service,
    });
    expect(ofService.status, show(ofService)).toBe(200);
    expect(resourcesOf(ofService).length).toBeGreaterThan(0);
    for (const line of resourcesOf(ofService)) expect(line.attributes.service).toBe(service);
    const result = await listLogs(request, admin, { 'filter[traceId]': String(row.attributes.traceId) });
    expect(result.headers['content-type']).toContain('application/vnd.api+json');
    const stamps = resourcesOf(result).map((line) => String(line.attributes.timestamp));
    expect([...stamps].sort().reverse()).toEqual(stamps);
  });

  test("another tenant's log lines are never listed", async ({ request }) => {
    const b = need(tenantB, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN');
    const { requestId } = await traced(request, b, PROBE);
    const row = await waitForRequest(request, b, requestId);
    await waitForLogs(request, b, String(row.attributes.traceId));
    const theirs = await listLogs(request, admin, { 'filter[traceId]': String(row.attributes.traceId) });
    expect(theirs.status, show(theirs)).toBe(200);
    expect(resourcesOf(theirs)).toEqual([]);
  });

  test('filter[q] is a literal', async ({ request }) => {
    for (const value of ['" or 1=1 |= "', '\\', '"} | json | {', '.*', '|~ ".*"']) {
      const result = await listLogs(request, admin, { 'filter[q]': value });
      expect(result.status, `${value}: ${show(result)}`).toBe(200);
      for (const line of resourcesOf(result)) expect(String(line.attributes.message)).toContain(value);
    }
    expectParameterError(await listLogs(request, admin, { 'filter[q]': 'x'.repeat(201) }), 400, 'INVALID_FILTER', 'filter[q]');
  });

  test('a value a caller sent never appears in a log line', async ({ request }) => {
    const canary = registerSecret(`kn-obs-value-${randomTraceId()}`);
    const result = await call(request, admin, 'POST', PROBE, {
      data: { type: 'collections', attributes: { name: `${canary} !not a valid name!`, label: canary } },
    });
    expect(result.status, show(result)).toBeGreaterThanOrEqual(400);
    const requestId = result.headers['x-request-id'];
    const row = await waitForRequest(request, admin, requestId);
    const lines = await waitForLogs(request, admin, String(row.attributes.traceId));
    expect(JSON.stringify(lines)).not.toContain(canary);
    const detail = await requestDetail(request, admin, String(row.attributes.traceId));
    expect(JSON.stringify(detail.body)).not.toContain(canary);
  });

  test('filter[level] means that level and above', async ({ request }) => {
    expectParameterError(await listLogs(request, admin, { 'filter[level]': 'fatal' }), 400, 'INVALID_FILTER', 'filter[level]');
    const warn = await listLogs(request, admin, { 'filter[level]': 'warn', 'page[size]': 500 });
    expect(warn.status, show(warn)).toBe(200);
    for (const line of resourcesOf(warn)) expect(['warn', 'error']).toContain(line.attributes.level);
    const { requestId } = await traced(request, admin, PROBE);
    const row = await waitForRequest(request, admin, requestId);
    await waitForLogs(request, admin, String(row.attributes.traceId));
    const info = await listLogs(request, admin, { 'filter[level]': 'info', 'filter[traceId]': String(row.attributes.traceId) });
    expect(info.status, show(info)).toBe(200);
    expect(resourcesOf(info).length).toBeGreaterThan(0);
    for (const line of resourcesOf(info)) expect(['info', 'warn', 'error']).toContain(line.attributes.level);
  });

  test('page size is bounded', async ({ request }) => {
    for (const size of [0, 501]) {
      expectParameterError(await listLogs(request, admin, { 'page[size]': size }), 400, 'INVALID_FILTER', 'page[size]');
    }
    expectParameterError(await listLogs(request, admin, { 'filter[service]': 'Not A Service' }), 400, 'INVALID_FILTER', 'filter[service]');
    const ok = await listLogs(request, admin, { 'page[size]': 500 });
    expect(ok.status, show(ok)).toBe(200);
    expect(resourcesOf(ok).length).toBeLessThanOrEqual(500);
  });
});

test.describe('P5.17 access', forSlice('p5/17'), () => {
  test('a member without the permission is refused', async ({ request }) => {
    const user = need(member, 'needs MEMBER_TOKEN');
    for (const result of [await listRequests(request, user), await listLogs(request, user), await requestDetail(request, user, randomTraceId())]) {
      expect(result.status, show(result)).toBe(403);
    }
  });

  test('an anonymous caller is refused', async ({ request }) => {
    for (const result of [await listRequests(request, anonymous), await listLogs(request, anonymous)]) {
      expect(result.status, show(result)).toBe(401);
    }
  });
});

test.describe('P5.17 backends', forSlice('p5/17'), () => {
  test('an unreachable backend answers 424, never an empty list', async ({ request }) => {
    const operator = need(platformAdmin, 'needs PLATFORM_BASE_URL and PLATFORM_TOKEN');
    const keys = ['observability.traces.query-url', 'observability.logs.query-url'] as const;
    const before = new Map<string, unknown>();
    for (const key of keys) before.set(key, await platformValue(request, operator, key));
    try {
      // Port 9 (discard) on the loopback: nothing answers there in any stack.
      for (const key of keys) await writePlatformSetting(request, operator, key, 'http://127.0.0.1:9');
      const requests = await until(() => listRequests(request, admin), (result) => result.status === 424, 30_000);
      const traces = expectError(requests, 424, 'TELEMETRY_UNAVAILABLE');
      expect(traces.meta?.backend).toBe('traces');
      const logs = await until(() => listLogs(request, admin), (result) => result.status === 424, 30_000);
      expect(expectError(logs, 424, 'TELEMETRY_UNAVAILABLE').meta?.backend).toBe('logs');
    } finally {
      for (const key of keys) {
        const value = before.get(key);
        if (value === undefined) await removePlatformSetting(request, operator, key);
        else await writePlatformSetting(request, operator, key, value);
      }
    }
    const restored = await until(() => listRequests(request, admin), (result) => result.status === 200, 30_000);
    expect(restored.status, show(restored)).toBe(200);
  });
});

test.describe('P5.17 pages', forSlice('p5/17'), () => {
  test("(browser) the request log lists requests and opens a request's spans", async ({ page, request }) => {
    test.skip(!browserConfigured(), 'needs UI_BASE_URL, UI_TENANT_SLUG, UI_USERNAME and UI_PASSWORD');
    const { requestId } = await traced(request, admin, PROBE);
    await waitForRequest(request, admin, requestId);
    await signIn(page);
    await page.goto(uiPath('/m/kn-observability/requests'));
    await page.getByTestId('view-node-filter-requestId-field-control').fill(requestId);
    const row = page.getByTestId('view-node-requests-table-row').first();
    await expect(row).toBeVisible({ timeout: 60_000 });
    await row.getByTestId('view-node-requests-table-action').first().click();
    await expect.poll(() => new URL(page.url()).pathname).toMatch(/\/m\/kn-observability\/requests\/[0-9a-f]{32}$/);
    await expect(page.getByTestId('view-node-spans-tree-row').first()).toBeVisible({ timeout: 60_000 });
  });

  test("(browser) the log viewer opens a line's request", async ({ page, request }) => {
    test.skip(!browserConfigured(), 'needs UI_BASE_URL, UI_TENANT_SLUG, UI_USERNAME and UI_PASSWORD');
    const { requestId } = await traced(request, admin, PROBE);
    const entry = await waitForRequest(request, admin, requestId);
    const traceId = String(entry.attributes.traceId);
    await waitForLogs(request, admin, traceId);
    await signIn(page);
    await page.goto(uiPath('/m/kn-observability/logs'));
    await page.getByTestId('view-node-filter-traceId-field-control').fill(traceId);
    const row = page.getByTestId('view-node-logs-table-row').first();
    await expect(row).toBeVisible({ timeout: 60_000 });
    await row.getByTestId('view-node-logs-table-action').first().click();
    await expect.poll(() => new URL(page.url()).pathname).toMatch(new RegExp(`/m/kn-observability/requests/${traceId}$`));
    await expect(page.getByTestId('view-node-spans-tree-row').first()).toBeVisible({ timeout: 60_000 });
  });

  test('(browser) the monitoring pages are in the setup hub', async ({ page }) => {
    test.skip(!browserConfigured(), 'needs UI_BASE_URL, UI_TENANT_SLUG, UI_USERNAME and UI_PASSWORD');
    await signIn(page);
    await page.goto(uiPath('/setup'));
    await expect(page.getByRole('link', { name: 'Requests' }).first()).toBeVisible({ timeout: 60_000 });
    await expect(page.getByRole('link', { name: 'Logs' }).first()).toBeVisible();
  });


  test('(browser) a hostile path is shown as text', async ({ page, request }) => {
    test.skip(!browserConfigured(), 'needs UI_BASE_URL, UI_TENANT_SLUG, UI_USERNAME and UI_PASSWORD');
    const hostile = '<img src=x onerror="window.__knObsXss=1">';
    const { requestId } = await traced(request, anonymous, `/api/collections/${hostile}`);
    await waitForRequest(request, admin, requestId);
    await signIn(page);
    await page.goto(uiPath('/m/kn-observability/requests'));
    await page.getByTestId('view-node-filter-requestId-field-control').fill(requestId);
    const row = page.getByTestId('view-node-requests-table-row').first();
    await expect(row).toBeVisible({ timeout: 60_000 });
    await expect(row.locator('img')).toHaveCount(0);
    expect(await page.evaluate(() => (globalThis as unknown as { __knObsXss?: number }).__knObsXss)).toBeUndefined();
  });

});
