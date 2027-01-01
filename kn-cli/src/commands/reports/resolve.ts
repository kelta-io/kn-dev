/**
 * Which report an argument names (kn-dev spec p11/07 R21): an id as it is; else the person's own
 * report of that name, the workspace's, or one shared with them, in this order. Two shared ones of
 * one name are a usage error that lists their ids.
 */
import type { Connection } from '../../auth/session.ts';
import type { Context } from '../../command.ts';
import { CliError } from '../../errors.ts';
import { getJson } from '../../http/api.ts';
import { DEFAULT_MAX, readList } from '../shared/lists.ts';
import { callOne, type Resource } from '../shared/request.ts';
import { segment, WIRE_ID } from '../shared/segments.ts';

/** A choice the report offers, as its page serves it (kn-protocol `report-page.v1`). */
export interface Parameter {
  key: string;
  type: string;
  required: boolean;
  multiple: boolean;
  default: unknown;
}

export interface Report {
  id: string;
  title: string;
  parameters: readonly Parameter[];
  datasets: ReadonlyArray<{ key: string; title: string }>;
}

/** The signed-in person's id. */
export async function myId(ctx: Context, connection: Connection): Promise<string> {
  const me = await getJson<{ data?: { id?: unknown } }>(ctx.rt, connection, ctx.verbose, '/api/me');
  if (typeof me.data?.id !== 'string') throw new CliError('INVALID_RESPONSE', 'GET /api/me holds no id');
  return me.data.id;
}

/** The id a relationship of `resource` names, or null. */
export function related(resource: Resource, name: string): string | null {
  const data = resource.relationships?.[name]?.data as { id?: unknown } | null | undefined;
  return typeof data?.id === 'string' ? data.id : null;
}

async function idOf(ctx: Context, connection: Connection, name: string): Promise<string> {
  segment(name, 'report name');
  const query = new URLSearchParams({ 'filter[name][eq]': name });
  const { data } = await readList(ctx, connection, '/api/reports', query, {
    all: true,
    max: DEFAULT_MAX,
    size: undefined,
  });
  const [first] = data;
  if (first === undefined) {
    throw new CliError('REPORT_NOT_FOUND', `you can open no report named '${name}'; kelta reports list shows them`);
  }
  if (data.length === 1) return first.id;
  const me = await myId(ctx, connection);
  const found =
    data.find((row) => related(row, 'ownerId') === me) ?? data.find((row) => related(row, 'ownerId') === null);
  if (found !== undefined) return found.id;
  throw new CliError(
    'INVALID_ARGUMENTS',
    `${data.length} reports named '${name}' are shared with you; name one by its id: ${data.map((row) => row.id).join(', ')}`,
  );
}

/** The report `raw` names, with what its page says of its parameters and data sets. */
export async function readReport(ctx: Context, connection: Connection, raw: string): Promise<Report> {
  const id = WIRE_ID.test(raw) ? raw : await idOf(ctx, connection, raw);
  const doc = await callOne(ctx, connection, { method: 'GET', path: `/api/reports/${segment(id, 'report id')}` });
  const page = doc.data.attributes?.page as Partial<Report> | null | undefined;
  if (!Array.isArray(page?.parameters) || !Array.isArray(page.datasets)) {
    throw new CliError('INVALID_RESPONSE', `the report ${id} has no page`);
  }
  return { id: doc.data.id, title: String(page.title ?? raw), parameters: page.parameters, datasets: page.datasets };
}

/** `--dataset`: a key of the report, else a usage error that names them. */
export function datasetOf(report: Report, key: string): string {
  const keys = report.datasets.map((dataset) => dataset.key);
  if (keys.includes(key)) return key;
  throw new CliError('INVALID_ARGUMENTS', `the report has no data set '${key}'; it has ${keys.join(', ')}`);
}
