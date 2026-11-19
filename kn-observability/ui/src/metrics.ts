// The module's metrics routes (kn-dev spec p5/18 C8) and what the dashboard components share:
// the URL keys, the props they accept, and the request-log link of an endpoint row (C15). Every
// label value (route id, method, status) comes from the backend, so it is checked again here
// before it is shown or put in a link, and rendered as text only.
import type { ApiClient } from '@kn/sdk';
import { type Answer, call, isObject, type Json, list, record } from './api.ts';
import { METRIC_DEFAULT_RANGE, METRIC_PRESETS, type MetricPreset, rangeQuery } from './state.ts';

/** The URL keys every dashboard component reads (C15). */
export const METRIC_KEYS = ['range', 'from', 'to', 'route', 'method'] as const;
export type MetricUrlState = Readonly<Record<(typeof METRIC_KEYS)[number], string>>;

/** The request log's page, opened by an endpoint row (17 C25). */
export const REQUESTS_ROUTE = 'kn-observability.requests';

/** An edge route id (17 C2's syntax). */
const ROUTE_ID = /^[a-z0-9][a-z0-9._-]{0,199}$/;
/** The entry span's methods (C1): the seven standard ones and `_OTHER`. */
export const METHODS = ['GET', 'HEAD', 'POST', 'PUT', 'PATCH', 'DELETE', 'OPTIONS', '_OTHER'] as const;
export type Method = (typeof METHODS)[number];

/** The request log's own range cap for a link (17's, shorter than the dashboards'). */
const LINK_MAX_MS = 24 * 3_600_000;

export function routeId(value: unknown): string | undefined {
  return typeof value === 'string' && ROUTE_ID.test(value) ? value : undefined;
}

export function method(value: unknown): Method | undefined {
  return typeof value === 'string' && (METHODS as readonly string[]).includes(value) ? (value as Method) : undefined;
}

/** One of `allowed`, else undefined: how a prop or URL value is read. */
export function oneOf<T extends string>(allowed: readonly T[], value: unknown): T | undefined {
  return typeof value === 'string' && (allowed as readonly string[]).includes(value) ? (value as T) : undefined;
}

/** The members of `value` that are in `allowed`, in their order, without repeats; else `fallback`. */
export function someOf<T extends string>(allowed: readonly T[], value: unknown, fallback: readonly T[]): readonly T[] {
  if (!Array.isArray(value)) {
    return fallback;
  }
  const out: T[] = [];
  for (const item of value) {
    const known = oneOf(allowed, item);
    if (known !== undefined && !out.includes(known)) {
      out.push(known);
    }
  }
  return out.length === 0 ? fallback : out;
}

/** The common filters of the URL state (C8): the range, `filter[route]` and `filter[method]`. */
export function metricFilters(state: MetricUrlState, now: () => number = Date.now): Array<readonly [string, string]> {
  const range = state.range === '' ? METRIC_DEFAULT_RANGE : state.range;
  const out = rangeQuery(range, state.from, state.to, now, METRIC_PRESETS, METRIC_DEFAULT_RANGE);
  const route = routeId(state.route);
  if (route !== undefined) {
    out.push(['filter[route]', route]);
  }
  const verb = method(state.method);
  if (verb !== undefined) {
    out.push(['filter[method]', verb]);
  }
  return out;
}

export interface Latency {
  readonly avg: number | null;
  readonly p50: number | null;
  readonly p95: number | null;
  readonly p99: number | null;
}

/** `meta` of every metrics answer. */
export interface MetricMeta {
  readonly sampleRatio: number;
  readonly from: string | undefined;
  readonly to: string | undefined;
}

export interface Summary {
  readonly requests: number;
  readonly clientErrors: number;
  readonly serverErrors: number;
  readonly errorRate: number | null;
  readonly authFailures: number;
  readonly rateLimited: number;
  readonly latencyMs: Latency;
  readonly meta: MetricMeta;
}

export const SERIES_METRICS = [
  'requests',
  'client-errors',
  'server-errors',
  'auth-failures',
  'rate-limited',
  'latency',
] as const;
export type SeriesMetric = (typeof SERIES_METRICS)[number];
export const QUANTILES = ['p50', 'p95', 'p99'] as const;
export type Quantile = (typeof QUANTILES)[number];
export const UNITS = ['requests-per-second', 'count', 'ms'] as const;
export type Unit = (typeof UNITS)[number];

export interface Point {
  readonly at: number;
  readonly value: number | null;
}

export interface Series {
  readonly metric: SeriesMetric;
  readonly quantile: Quantile | null;
  readonly unit: Unit;
  readonly stepSeconds: number;
  readonly points: readonly Point[];
}

export interface EndpointRow {
  readonly id: string;
  /** null when the entry span had no route. */
  readonly route: string | null;
  readonly method: Method;
  readonly requests: number;
  readonly clientErrors: number;
  readonly serverErrors: number;
  readonly errorRate: number | null;
  /** Each `4xx`/`5xx` status with its count, by status. */
  readonly statuses: ReadonlyArray<readonly [number, number]>;
  readonly latencyMs: Latency;
}

export interface Endpoints {
  readonly rows: readonly EndpointRow[];
  readonly total: number;
  readonly meta: MetricMeta;
}

const count = (value: unknown): number =>
  typeof value === 'number' && Number.isFinite(value) && value >= 0 ? Math.round(value) : 0;
const numberOrNull = (value: unknown): number | null =>
  typeof value === 'number' && Number.isFinite(value) ? value : null;
const instant = (value: unknown): string | undefined =>
  typeof value === 'string' && Number.isFinite(Date.parse(value))
    ? new Date(Date.parse(value)).toISOString()
    : undefined;

function latency(value: unknown): Latency {
  const at = record(value);
  return {
    avg: numberOrNull(at.avg),
    p50: numberOrNull(at.p50),
    p95: numberOrNull(at.p95),
    p99: numberOrNull(at.p99),
  };
}

function meta(document: Json): MetricMeta {
  const at = record(document.meta);
  const ratio = at.sampleRatio;
  return {
    sampleRatio: typeof ratio === 'number' && ratio >= 0 && ratio <= 1 ? ratio : 1,
    from: instant(at.from),
    to: instant(at.to),
  };
}

/** Any `424` is the backend's (C6): shown as unavailable, never as empty. */
function metricAnswer<T>(answer: Answer<Json>, parse: (document: Json) => T): Answer<T> {
  if (answer.kind === 'ok') {
    return { kind: 'ok', value: parse(answer.value) };
  }
  if (answer.kind === 'failed' && answer.status === 424) {
    return { kind: 'unavailable' };
  }
  return answer;
}

export async function getSummary(
  api: ApiClient,
  query: ReadonlyArray<readonly [string, string]>,
  signal?: AbortSignal,
): Promise<Answer<Summary>> {
  const answer = await call(api, '/metrics/summary', query, signal);
  return metricAnswer(answer, (document) => {
    const attributes = record(record(document.data).attributes);
    return {
      requests: count(attributes.requests),
      clientErrors: count(attributes.clientErrors),
      serverErrors: count(attributes.serverErrors),
      errorRate: numberOrNull(attributes.errorRate),
      authFailures: count(attributes.authFailures),
      rateLimited: count(attributes.rateLimited),
      latencyMs: latency(attributes.latencyMs),
      meta: meta(document),
    };
  });
}

function series(value: unknown): Series | undefined {
  const attributes = record(record(value).attributes);
  const metric = oneOf(SERIES_METRICS, attributes.metric);
  const unit = oneOf(UNITS, attributes.unit);
  if (metric === undefined || unit === undefined) {
    return undefined;
  }
  const points: Point[] = [];
  for (const point of list(attributes.points)) {
    if (!isObject(point)) {
      continue;
    }
    const at = Date.parse(typeof point.at === 'string' ? point.at : '');
    if (Number.isFinite(at)) {
      points.push({ at, value: numberOrNull(point.value) });
    }
  }
  points.sort((a, b) => a.at - b.at);
  return {
    metric,
    quantile: oneOf(QUANTILES, attributes.quantile) ?? null,
    unit,
    stepSeconds: count(attributes.stepSeconds),
    points,
  };
}

export async function listSeries(
  api: ApiClient,
  query: ReadonlyArray<readonly [string, string]>,
  signal?: AbortSignal,
): Promise<Answer<readonly Series[]>> {
  const answer = await call(api, '/metrics/series', query, signal);
  return metricAnswer(answer, (document) => {
    const out: Series[] = [];
    for (const resource of list(document.data)) {
      const row = series(resource);
      if (row !== undefined) {
        out.push(row);
      }
    }
    return out;
  });
}

function statuses(value: unknown): ReadonlyArray<readonly [number, number]> {
  const out: Array<readonly [number, number]> = [];
  for (const [key, n] of Object.entries(record(value))) {
    const status = /^[45][0-9]{2}$/.test(key) ? Number(key) : undefined;
    if (status !== undefined && count(n) > 0) {
      out.push([status, count(n)]);
    }
  }
  return out.sort((a, b) => a[0] - b[0]);
}

/** One endpoint row, or undefined when its method or route fails the checks of C5 again. */
function endpointRow(value: unknown): EndpointRow | undefined {
  const resource = record(value);
  const attributes = record(resource.attributes);
  const verb = method(attributes.method);
  const route = attributes.route === null ? null : routeId(attributes.route);
  if (verb === undefined || route === undefined) {
    return undefined;
  }
  return {
    id: `${verb} ${route ?? '-'}`,
    route,
    method: verb,
    requests: count(attributes.requests),
    clientErrors: count(attributes.clientErrors),
    serverErrors: count(attributes.serverErrors),
    errorRate: numberOrNull(attributes.errorRate),
    statuses: statuses(attributes.statuses),
    latencyMs: latency(attributes.latencyMs),
  };
}

export async function listEndpoints(
  api: ApiClient,
  query: ReadonlyArray<readonly [string, string]>,
  signal?: AbortSignal,
): Promise<Answer<Endpoints>> {
  const answer = await call(api, '/metrics/endpoints', query, signal);
  return metricAnswer(answer, (document) => {
    const rows: EndpointRow[] = [];
    for (const resource of list(document.data)) {
      const row = endpointRow(resource);
      if (row !== undefined) {
        rows.push(row);
      }
    }
    const total = record(document.meta).total;
    return { rows, total: typeof total === 'number' ? count(total) : rows.length, meta: meta(document) };
  });
}

/**
 * The request log's URL query for an endpoint row (C15, C16): `route` and `method` checked again,
 * the range as a custom range of the request log (`range=custom`, `from`, `to`) with `from` at most
 * 24 h before `to`, and, for a failing-endpoints table, `status` the class with more errors (`5xx`
 * on a tie). Built as URLSearchParams by the router, never by concatenation.
 */
export function requestsQuery(
  row: EndpointRow,
  range: { readonly from: string | undefined; readonly to: string | undefined },
  withStatus: boolean,
  now: () => number = Date.now,
): Readonly<Record<string, string>> | undefined {
  const verb = method(row.method);
  const route = row.route === null ? null : routeId(row.route);
  if (verb === undefined || route === undefined) {
    return undefined;
  }
  const toMs = range.to === undefined ? now() : Date.parse(range.to);
  const fromParsed = range.from === undefined ? Number.NaN : Date.parse(range.from);
  const fromMs = Number.isFinite(fromParsed) ? Math.max(fromParsed, toMs - LINK_MAX_MS) : toMs - LINK_MAX_MS;
  const params = new URLSearchParams();
  params.set('range', 'custom');
  params.set('from', new Date(fromMs).toISOString());
  params.set('to', new Date(toMs).toISOString());
  if (route !== null) {
    params.set('route', route);
  }
  params.set('method', verb);
  if (withStatus) {
    params.set('status', row.clientErrors > row.serverErrors ? '4xx' : '5xx');
  }
  return Object.fromEntries(params.entries());
}

/** The range keys a `metric-range` may offer. */
export const RANGE_KEYS: readonly MetricPreset[] = METRIC_PRESETS;
