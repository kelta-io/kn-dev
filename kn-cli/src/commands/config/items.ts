/**
 * The items of one type (kn-dev spec p5/20 C18): every page of
 * `GET /api/admin/config/types/{type}/items`, following `links.next` only while it stays under the
 * profile's `<origin>/<slug>/api/`, so the token stays on the tenant's API (spec p5/19 C18).
 */
import type { Connection } from '../../auth/session.ts';
import type { Context } from '../../command.ts';
import { CliError } from '../../errors.ts';
import { getJson } from '../../http/api.ts';
import { type ConfigType, typePath } from './types.ts';

export interface Item {
  key: string;
  provenance: string | null;
  modified: boolean;
  personal: boolean;
  inTree: boolean;
  content: Record<string, unknown>;
}

interface Page {
  data?: unknown;
  links?: { next?: unknown };
}

export const PAGE_SIZE = 1000;

function itemOf(resource: unknown): Item | null {
  const a = (resource as { attributes?: Record<string, unknown> } | null)?.attributes;
  if (a === undefined || a === null || typeof a.key !== 'string') return null;
  // A package row the tenant deleted is listed for the setup pages; it is not an item.
  if (a.deleted === true) return null;
  const content = a.content;
  if (typeof content !== 'object' || content === null || Array.isArray(content)) return null;
  return {
    key: a.key,
    provenance: typeof a.provenance === 'string' ? a.provenance : null,
    modified: a.modified === true,
    personal: a.personal === true,
    inTree: a.inTree === true,
    content: content as Record<string, unknown>,
  };
}

/** `links.next` as a path and query under the tenant's API, or `INVALID_RESPONSE`. */
export function nextOf(connection: Connection, link: string): { path: string; query: string } {
  const { origin, slug } = connection.base;
  let url: URL;
  try {
    url = new URL(link, origin);
  } catch {
    throw new CliError('INVALID_RESPONSE', 'links.next is not a URL');
  }
  const prefix = `/${slug}/api/`;
  if (url.origin !== origin || !url.pathname.startsWith(prefix) || url.username !== '' || url.password !== '') {
    throw new CliError('INVALID_RESPONSE', "links.next leaves the tenant's API");
  }
  return { path: url.pathname.slice(slug.length + 1), query: url.search.replace(/^\?/, '') };
}

export async function listItems(
  ctx: Context,
  connection: Connection,
  type: ConfigType,
  filters: Readonly<Record<string, string>> = {},
): Promise<Item[]> {
  const query = new URLSearchParams({ 'page[size]': String(PAGE_SIZE) });
  for (const [name, value] of Object.entries(filters)) query.set(`filter[${name}]`, value);
  let request: { path: string; query: string } | null = {
    path: `${typePath(type.name)}/items`,
    query: query.toString(),
  };
  const seen = new Set<string>();
  const items: Item[] = [];
  while (request !== null) {
    const page: Page = await getJson<Page>(ctx.rt, connection, ctx.verbose, request.path, request.query);
    if (!Array.isArray(page.data)) throw new CliError('INVALID_RESPONSE', `GET ${request.path} holds no list`);
    for (const resource of page.data) {
      const item = itemOf(resource);
      if (item !== null) items.push(item);
    }
    const next = page.links?.next;
    if (typeof next !== 'string' || next === '') break;
    request = nextOf(connection, next);
    const id = `${request.path}?${request.query}`;
    if (seen.has(id)) throw new CliError('INVALID_RESPONSE', 'links.next repeats a page');
    seen.add(id);
  }
  return items;
}

/** The live item of `key`, or null (`filter[key]`). */
export async function findItem(
  ctx: Context,
  connection: Connection,
  type: ConfigType,
  key: string,
): Promise<Item | null> {
  const found = await listItems(ctx, connection, type, { key });
  return found.find((item) => item.key === key) ?? null;
}

export async function itemOrFail(ctx: Context, connection: Connection, type: ConfigType, key: string): Promise<Item> {
  const item = await findItem(ctx, connection, type, key);
  if (item === null) throw new CliError('CONFIG_ITEM_NOT_FOUND', `${type.name} has no item '${key}'`);
  return item;
}
