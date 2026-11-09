// What the flow blocks read and write (kn-dev spec p3/13): flows, their catalogs, runs and steps,
// and the server's refusals as problems. Resource names come from `api.ts` (B12).
import { type ApiClient, ApiError, fetchAllPages } from '@kn/sdk';
import { FLOW_TOOLS, FLOWS, TRIGGER_TYPES } from '../../api.ts';
import { isObject, type JsonObject } from './document.ts';
import type { FlowSummary, Tool } from './parameters.ts';
import type { ServerError } from './problems.ts';

/** A JSON:API resource as the blocks read it. */
export interface Row<A = JsonObject> {
  readonly id: string;
  readonly type?: string;
  readonly attributes: A;
  readonly relationships?: Readonly<
    Record<string, { readonly data?: { readonly id: string; readonly type: string } | null }>
  >;
}

/** A flow as loaded: its attributes and the ETag a save sends back (spec p1/03). */
export interface Loaded {
  readonly id: string;
  readonly attributes: JsonObject;
  readonly etag: string | null;
}

/** A `trigger-types` row (spec p3/02 C14; p3/13 C10). */
export interface TriggerType {
  readonly key: string;
  readonly displayName: string;
  readonly description?: string | null;
  readonly configSchema?: JsonObject | null;
  readonly requiresRunAs?: boolean | null;
  readonly runState?: JsonObject | null;
  /** False: the flow takes no `inputSchema` (C10, D6). Absent reads as true. */
  readonly inputSchemaAllowed?: boolean | null;
}

/** A flow's step logging levels (flows.v1 `stepLogging`). */
export const STEP_LOGGING = ['full', 'errors', 'none'] as const;

/** The final run statuses (spec p3/03): nothing changes after one. */
export const FINAL_RUN = new Set(['SUCCEEDED', 'FAILED', 'CANCELLED', 'TIMED_OUT']);
/** The final job run statuses (spec p3/01). */
export const FINAL_JOB_RUN = new Set(['SUCCEEDED', 'FAILED', 'SKIPPED', 'CANCELLED']);

const PAGE = { 'page[size]': '100' };

export const relatedId = (row: Row<unknown>, name: string): string | null =>
  row.relationships?.[name]?.data?.id ?? null;

export async function loadFlow(api: ApiClient, id: string, signal?: AbortSignal): Promise<Loaded> {
  const answer = await api.get<{ readonly data: Row }>(`/api/${FLOWS}/${encodeURIComponent(id)}`, {
    ...(signal === undefined ? {} : { signal }),
  });
  return { id: answer.data.data.id, attributes: answer.data.data.attributes, etag: answer.etag };
}

export async function loadTools(api: ApiClient, signal?: AbortSignal): Promise<readonly Tool[]> {
  const rows = await fetchAllPages<Row<Tool>>(
    api,
    `/api/${FLOW_TOOLS}`,
    { ...PAGE, sort: 'key' },
    signal === undefined ? {} : { signal },
  );
  return rows.map((row) => row.attributes);
}

export async function loadTriggerTypes(api: ApiClient, signal?: AbortSignal): Promise<readonly TriggerType[]> {
  const rows = await fetchAllPages<Row<TriggerType>>(
    api,
    `/api/${TRIGGER_TYPES}`,
    { ...PAGE, sort: 'key' },
    signal === undefined ? {} : { signal },
  );
  return rows.map((row) => row.attributes);
}

/** The tenant's flows as a subflow's form reads them (C8): name and schemas. */
export async function loadFlowSummaries(api: ApiClient, signal?: AbortSignal): Promise<readonly FlowSummary[]> {
  const rows = await fetchAllPages<Row<FlowSummary>>(
    api,
    `/api/${FLOWS}`,
    { ...PAGE, sort: 'name', [`fields[${FLOWS}]`]: 'name,inputSchema,outputSchema' },
    signal === undefined ? {} : { signal },
  );
  return rows.map((row) => row.attributes);
}

/** A refusal's JSON:API errors, or one banner error for anything else. */
export function errorsOf(error: unknown): readonly ServerError[] {
  if (error instanceof ApiError) {
    return error.errors.length > 0
      ? (error.errors as readonly ServerError[])
      : [{ status: error.status ?? undefined, code: error.code ?? undefined, detail: error.detail ?? undefined }];
  }
  return [{ detail: error instanceof Error ? error.message : String(error) }];
}

/** The first error's detail, for a refusal shown as one line. */
export function detailOf(error: unknown): string {
  const [first] = errorsOf(error);
  return first?.detail ?? first?.title ?? first?.code ?? '';
}

export const statusOf = (error: unknown): number | null => (error instanceof ApiError ? error.status : null);

/** A JSON value shown in a `<pre>`. */
export const pretty = (value: unknown): string => JSON.stringify(value, null, 2) ?? '';

/** A time as the user's locale shows it, or ''. */
export function when(value: unknown): string {
  return typeof value === 'string' && !Number.isNaN(Date.parse(value))
    ? new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'medium' }).format(new Date(value))
    : '';
}

/** A duration in ms as `1.2 s` or `340 ms`. */
export function duration(ms: unknown): string {
  if (typeof ms !== 'number' || !Number.isFinite(ms)) {
    return '';
  }
  return ms < 1000 ? `${Math.round(ms)} ms` : `${(ms / 1000).toFixed(1)} s`;
}

export const objectOr = (value: unknown, fallback: JsonObject = {}): JsonObject => (isObject(value) ? value : fallback);
