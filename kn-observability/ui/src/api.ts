// The module's own routes (kn-dev spec p5/17 C13), called through `useApi().moduleRoute`
// (spec p4/14 C15). Every value read here is shown as text by the components: an anonymous
// caller writes `url.path` into any tenant's request log (C2, C26).
import type { ApiClient } from '@kn/sdk';

export const MODULE_ID = 'kn-observability';

/** A trace id: 32 hexadecimal digits (C13). */
const TRACE_ID = /^[0-9a-f]{32}$/;
/** A span id: 16 hexadecimal digits. */
const SPAN_ID = /^[0-9a-f]{16}$/;

/** `value` when it is a trace id (lower case), else undefined: the only ids a link is built from. */
export function traceId(value: unknown): string | undefined {
  if (typeof value !== 'string') {
    return undefined;
  }
  const lower = value.toLowerCase();
  return TRACE_ID.test(lower) && !/^0+$/.test(lower) ? lower : undefined;
}

/** `value` when it is a span id, else undefined. */
export function spanId(value: unknown): string | undefined {
  return typeof value === 'string' && SPAN_ID.test(value) ? value : undefined;
}

export interface RequestRow {
  readonly id: string;
  readonly traceId: string;
  readonly startedAt: string;
  readonly durationMs: number;
  readonly method: string;
  readonly path: string;
  readonly route: string;
  readonly status: number | null;
  readonly user: string | null;
  readonly requestId: string | null;
}

export interface SpanRow {
  readonly spanId: string;
  readonly parentSpanId: string | null;
  readonly name: string;
  readonly service: string;
  readonly kind: string;
  readonly startedAt: string;
  readonly durationMs: number;
  readonly status: string;
  readonly attributes: Readonly<Record<string, unknown>>;
}

export interface TraceDetail {
  readonly traceId: string;
  readonly entries: readonly RequestRow[];
  readonly spans: readonly SpanRow[];
}

export interface LogRow {
  readonly id: string;
  readonly timestamp: string;
  readonly level: string | null;
  readonly service: string | null;
  readonly message: string;
  readonly traceId: string | undefined;
  readonly attributes: Readonly<Record<string, unknown>>;
}

/** A list page: its rows, the next page's query (from `links.next`) and `meta.sampleRatio`. */
export interface Page<T> {
  readonly rows: readonly T[];
  readonly next: ReadonlyArray<readonly [string, string]> | undefined;
  readonly sampleRatio: number;
}

/** What a call answered: a value, or why there is none. */
export type Answer<T> =
  | { readonly kind: 'ok'; readonly value: T }
  | { readonly kind: 'not-found' }
  | { readonly kind: 'unavailable' }
  | {
      readonly kind: 'failed';
      readonly code: string | undefined;
      /** The answer's HTTP status (0 when the call threw). */
      readonly status?: number;
      /** `meta.maxHours` of a `400 RANGE_TOO_LONG` (spec p5/18 C8). */
      readonly maxHours?: number;
    };

export type Json = Readonly<Record<string, unknown>>;

export const isObject = (value: unknown): value is Json =>
  typeof value === 'object' && value !== null && !Array.isArray(value);
const text = (value: unknown): string => (typeof value === 'string' ? value : '');
const textOrNull = (value: unknown): string | null => (typeof value === 'string' ? value : null);
const num = (value: unknown): number => (typeof value === 'number' && Number.isFinite(value) ? value : 0);
export const record = (value: unknown): Json => (isObject(value) ? value : {});
export const list = (value: unknown): readonly unknown[] => (Array.isArray(value) ? value : []);

function requestRow(id: unknown, attributes: Json): RequestRow | undefined {
  const trace = traceId(attributes.traceId);
  if (trace === undefined) {
    return undefined;
  }
  return {
    id: text(id),
    traceId: trace,
    startedAt: text(attributes.startedAt),
    durationMs: num(attributes.durationMs),
    method: text(attributes.method),
    path: text(attributes.path),
    route: text(attributes.route),
    status: typeof attributes.status === 'number' ? attributes.status : null,
    user: textOrNull(attributes.user),
    requestId: textOrNull(attributes.requestId),
  };
}

function spanRow(value: unknown): SpanRow | undefined {
  const span = record(value);
  const id = spanId(span.spanId);
  if (id === undefined) {
    return undefined;
  }
  return {
    spanId: id,
    parentSpanId: spanId(span.parentSpanId) ?? null,
    name: text(span.name),
    service: text(span.service),
    kind: text(span.kind),
    startedAt: text(span.startedAt),
    durationMs: num(span.durationMs),
    status: text(span.status),
    attributes: record(span.attributes),
  };
}

function logRow(id: unknown, attributes: Json): LogRow {
  return {
    id: text(id),
    timestamp: text(attributes.timestamp),
    level: textOrNull(attributes.level),
    service: textOrNull(attributes.service),
    message: text(attributes.message),
    traceId: traceId(attributes.traceId),
    attributes: record(attributes.attributes),
  };
}

/** The query of a `links.next` link, which the module builds from its own route's path. */
export function nextQuery(document: Json): ReadonlyArray<readonly [string, string]> | undefined {
  const next = record(document.links).next;
  if (typeof next !== 'string') {
    return undefined;
  }
  const at = next.indexOf('?');
  return at < 0 ? [] : [...new URLSearchParams(next.slice(at + 1)).entries()];
}

function errorCode(document: Json): string | undefined {
  const first = list(document.errors)[0];
  return isObject(first) && typeof first.code === 'string' ? first.code : undefined;
}

/** `meta.maxHours` of the first error, when it is a positive integer. */
function errorMaxHours(document: Json): number | undefined {
  const value = record(record(list(document.errors)[0]).meta).maxHours;
  return typeof value === 'number' && Number.isInteger(value) && value > 0 ? value : undefined;
}

export async function call(
  api: ApiClient,
  path: string,
  query: ReadonlyArray<readonly [string, string]>,
  signal: AbortSignal | undefined,
): Promise<Answer<Json>> {
  const answer = await api.moduleRoute({
    method: 'GET',
    path: `/${api.slug}/modules/${MODULE_ID}${path}`,
    query,
    headers: { accept: 'application/vnd.api+json' },
    ...(signal === undefined ? {} : { signal }),
  });
  let document: Json = {};
  try {
    document = record(JSON.parse(new TextDecoder().decode(answer.body)));
  } catch {
    document = {};
  }
  if (answer.status >= 200 && answer.status < 300) {
    return { kind: 'ok', value: document };
  }
  const code = errorCode(document);
  if (answer.status === 404) {
    return { kind: 'not-found' };
  }
  if (answer.status === 424 && code === 'TELEMETRY_UNAVAILABLE') {
    return { kind: 'unavailable' };
  }
  const maxHours = errorMaxHours(document);
  return maxHours === undefined
    ? { kind: 'failed', code, status: answer.status }
    : { kind: 'failed', code, status: answer.status, maxHours };
}

function page<T>(document: Json, row: (id: unknown, attributes: Json) => T | undefined): Page<T> {
  const rows: T[] = [];
  for (const resource of list(document.data)) {
    const value = row(record(resource).id, record(record(resource).attributes));
    if (value !== undefined) {
      rows.push(value);
    }
  }
  const ratio = record(document.meta).sampleRatio;
  return { rows, next: nextQuery(document), sampleRatio: typeof ratio === 'number' ? ratio : 1 };
}

export async function listRequests(
  api: ApiClient,
  query: ReadonlyArray<readonly [string, string]>,
  signal?: AbortSignal,
): Promise<Answer<Page<RequestRow>>> {
  const answer = await call(api, '/requests', query, signal);
  return answer.kind === 'ok' ? { kind: 'ok', value: page(answer.value, requestRow) } : answer;
}

export async function listLogs(
  api: ApiClient,
  query: ReadonlyArray<readonly [string, string]>,
  signal?: AbortSignal,
): Promise<Answer<Page<LogRow>>> {
  const answer = await call(api, '/logs', query, signal);
  return answer.kind === 'ok' ? { kind: 'ok', value: page(answer.value, logRow) } : answer;
}

/** One trace; `trace` must be a validated trace id (`traceId`). */
export async function getTrace(api: ApiClient, trace: string, signal?: AbortSignal): Promise<Answer<TraceDetail>> {
  const answer = await call(api, `/requests/${trace}`, [], signal);
  if (answer.kind !== 'ok') {
    return answer;
  }
  const attributes = record(record(answer.value.data).attributes);
  const entries: RequestRow[] = [];
  for (const entry of list(attributes.entries)) {
    const row = requestRow(record(entry).id, record(entry));
    if (row !== undefined) {
      entries.push(row);
    }
  }
  const spans: SpanRow[] = [];
  for (const span of list(attributes.spans)) {
    const row = spanRow(span);
    if (row !== undefined) {
      spans.push(row);
    }
  }
  return { kind: 'ok', value: { traceId: trace, entries, spans } };
}

/** A value shown as text: a string as it is, anything else as JSON. Never markup (C26). */
export function shown(value: unknown): string {
  if (typeof value === 'string') {
    return value;
  }
  if (value === null || value === undefined) {
    return '';
  }
  return JSON.stringify(value);
}
