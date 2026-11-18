/**
 * The list commands' shared rules (kn-dev spec p5/21 C5–C7).
 *
 * - C5: `--all` follows `links.next` until it is absent or null, whatever the paging. A link is
 *   followed only when it is under the connection's own `<origin>/<slug>/api/` and passes `api`'s
 *   path rules (spec p5/19 C18), read from the link as sent, before any URL normalization; anything
 *   else is `NEXT_LINK_REFUSED` and nothing is printed. The CLI never builds a page number.
 * - C6: `--max` (default 10 000, 1–100 000) stops `--all` with one warning; `--size` is sent as
 *   `page[size]` and the server clamps it.
 * - C7: JSON prints the server's page unchanged, or with `--all` one merged document; text prints a
 *   table, `no rows`, and "more rows: use `--all`" when a next page exists.
 */
import type { Connection } from '../../auth/session.ts';
import type { Context, OptionDefinition, Result } from '../../command.ts';
import { intOption, stringOption } from '../../command.ts';
import { CliError } from '../../errors.ts';
import { checkApiPath } from '../api.ts';
import { callList, type ListDocument, type Resource } from './request.ts';

export const DEFAULT_MAX = 10_000;
export const MAX_MAX = 100_000;

export const LIST_OPTIONS: readonly OptionDefinition[] = [
  { flags: '--all', description: 'read every page (links.next), up to --max rows' },
  { flags: '--max <n>', description: `stop --all after n rows (default ${DEFAULT_MAX}, at most ${MAX_MAX})` },
  { flags: '--size <n>', description: 'the page size (page[size]); the server clamps it' },
];

export interface Paging {
  all: boolean;
  max: number;
  size: number | undefined;
}

export function pagingOf(options: Readonly<Record<string, unknown>>): Paging {
  const size = stringOption(options, 'size');
  if (size !== undefined && !/^[1-9]\d{0,8}$/.test(size)) {
    throw new CliError('INVALID_ARGUMENTS', '--size is a whole number of at least 1');
  }
  return {
    all: options.all === true,
    max: intOption(options, 'max', '--max', 1, MAX_MAX, DEFAULT_MAX),
    size: size === undefined ? undefined : Number(size),
  };
}

/** `links.next` as a path and query under the tenant's API, or `NEXT_LINK_REFUSED`. */
export function nextRequest(connection: Connection, link: string): { path: string; query: string } {
  const { origin, slug } = connection.base;
  const refuse = (why: string): CliError => new CliError('NEXT_LINK_REFUSED', `links.next ${why}; nothing is printed`);
  let rest: string;
  if (link.startsWith(`${origin}/`)) rest = link.slice(origin.length);
  else if (link.startsWith('/') && !link.startsWith('//')) rest = link;
  else throw refuse("is not on the tenant's origin");
  const prefix = `/${slug}/api/`;
  if (!rest.startsWith(prefix)) throw refuse("leaves the tenant's API");
  try {
    return checkApiPath(rest.slice(slug.length + 1));
  } catch (error) {
    throw refuse(error instanceof CliError ? error.detail : 'is not a path');
  }
}

export interface ListOutcome {
  /** What JSON prints: the page unchanged, or the merged document of `--all`. */
  document: unknown;
  data: Resource[];
  /** A next page exists that was not read. */
  more: boolean;
  /** `--max` stopped `--all`. */
  truncated: boolean;
}

function nextOf(doc: ListDocument): string | null {
  const next = doc.links?.next;
  return typeof next === 'string' && next !== '' ? next : null;
}

/** Reads one page, or with `--all` every page up to `--max`. */
export async function readList(
  ctx: Context,
  connection: Connection,
  path: string,
  query: URLSearchParams,
  paging: Paging,
): Promise<ListOutcome> {
  if (paging.size !== undefined) query.set('page[size]', String(paging.size));
  const first = await callList(ctx, connection, { method: 'GET', path, query });
  if (!paging.all) return { document: first, data: first.data, more: nextOf(first) !== null, truncated: false };

  const data: Resource[] = [];
  const included = new Map<string, Resource>();
  const seen = new Set<string>();
  let pages = 0;
  let page: ListDocument | null = first;
  let truncated = false;
  while (page !== null) {
    pages += 1;
    data.push(...page.data);
    for (const resource of page.included ?? []) {
      const key = `${resource.type}\u0000${resource.id}`;
      if (!included.has(key)) included.set(key, resource);
    }
    const next = nextOf(page);
    if (data.length >= paging.max) {
      truncated = data.length > paging.max || next !== null;
      break;
    }
    if (next === null) break;
    const request = nextRequest(connection, next);
    const id = `${request.path}?${request.query}`;
    if (seen.has(id)) throw new CliError('INVALID_RESPONSE', 'links.next repeats a page');
    seen.add(id);
    page = await callList(ctx, connection, { method: 'GET', path: request.path, query: request.query });
  }
  const kept = data.slice(0, paging.max);
  if (truncated) ctx.rt.io.err(`warning: stopped at ${paging.max}: more rows exist (raise --max)\n`);
  return {
    document: { data: kept, included: [...included.values()], meta: { pages, truncated } },
    data: kept,
    more: false,
    truncated,
  };
}

export interface Column {
  header: string;
  value(resource: Resource): unknown;
}

/** A table cell: strings as sent, `-` for none, anything else as JSON; never a tab or a newline. */
export function cell(value: unknown): string {
  if (value === undefined || value === null) return '-';
  const text = typeof value === 'string' ? value : JSON.stringify(value);
  return text.replace(/[\t\r\n]+/g, ' ');
}

export function table(columns: readonly Column[], rows: readonly Resource[]): string {
  const lines = [columns.map((c) => c.header).join('\t')];
  for (const row of rows) lines.push(columns.map((c) => cell(c.value(row))).join('\t'));
  return lines.join('\n');
}

export function attribute(name: string): Column {
  return { header: name, value: (r) => r.attributes?.[name] };
}

export const ID: Column = { header: 'id', value: (r) => r.id };

/** C7's output of a list command. */
export function listResult(outcome: ListOutcome, columns: readonly Column[]): Result {
  if (outcome.data.length === 0) return { data: outcome.document, text: 'no rows' };
  let text = table(columns, outcome.data);
  if (outcome.more) text += '\nmore rows: use --all';
  return { data: outcome.document, text };
}

/** Reads and renders a list command. */
export async function runList(
  ctx: Context,
  connection: Connection,
  path: string,
  query: URLSearchParams,
  options: Readonly<Record<string, unknown>>,
  columns: readonly Column[],
): Promise<Result> {
  return listResult(await readList(ctx, connection, path, query, pagingOf(options)), columns);
}
