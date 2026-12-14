/**
 * The tree's server reads (kn-dev spec p2/42 R16, R17, R20, R6, R7): one page of one child list
 * per level read, its child counts through `_aggregate`, and search with the hits' paths. Every
 * read is the caller's: a level the caller may not read (`403`) is empty, and only the fields
 * the caller may see are asked for.
 */
import {
  type ApiClient,
  fetchCollectionDefinition,
  fieldValue,
  filterParam,
  isApiError,
  type JsonApiListDocument,
  type PrincipalPermissions,
  type QueryPair,
  type RecordResource,
  recordPath,
} from '@kn/sdk';
import { fieldVisibility } from '../fields.ts';
import { bind, type FieldKind, fieldKind, idKind, isTagged, parse } from '../relative.ts';
import {
  idOfKey,
  isLeafLevel,
  type LevelRead,
  levelOfKey,
  listReads,
  type TreeLevel,
  type TreeLevelFilter,
} from './levels.ts';
import { nodeKey, ROOT, type TreeNode } from './model.ts';

export interface ReadContext {
  readonly client: ApiClient;
  readonly levels: readonly TreeLevel[];
  readonly permissions: PrincipalPermissions;
  readonly userId: string | null;
  /** The caller's binding node, which `{"$user": "orgNode"}` binds to (kn-dev spec p9/13 R5). */
  readonly orgNodeId?: string | null | undefined;
  /**
   * The instant a load binds its relative values at (RFC 3339; kn-dev spec p8/18 R16): a list
   * page and its child counts share one. Default: when the read starts.
   */
  readonly now?: string | undefined;
  /** The user's IANA zone `$today` is read in (R15). Default: the runtime's. */
  readonly timeZone?: string | undefined;
  /** The kind of each `<collection>.<field>` a `$today` token stands on (`levelFieldKinds`). */
  readonly kinds?: ReadonlyMap<string, FieldKind> | undefined;
  readonly signal?: AbortSignal | undefined;
}

/** The runtime's own zone: the standalone tree's stand-in for the user's. */
function runtimeZone(): string {
  return new Intl.DateTimeFormat().resolvedOptions().timeZone;
}

/**
 * The `<collection>.<field>` pairs whose kind the levels' relative values need: a `$today`
 * token binds to a date on a DATE field and to an instant on a DATETIME one (R15). `$user` and
 * `$now` need no definition: the hierarchy's save check put them on a user lookup and a
 * DATETIME field (R13).
 */
export function kindsWanted(levels: readonly TreeLevel[]): readonly { collection: string; field: string }[] {
  const wanted = new Map<string, { collection: string; field: string }>();
  for (const level of levels) {
    for (const filter of level.filter ?? []) {
      if (parse(filter.value)?.kind === 'today') {
        wanted.set(`${level.collection}.${filter.field}`, { collection: level.collection, field: filter.field });
      }
    }
  }
  return [...wanted.values()];
}

/** The kinds `kindsWanted` names, from each collection's definition. */
export async function levelFieldKinds(
  client: ApiClient,
  levels: readonly TreeLevel[],
  signal?: AbortSignal,
): Promise<ReadonlyMap<string, FieldKind>> {
  const wanted = kindsWanted(levels);
  const kinds = new Map<string, FieldKind>();
  const collections = [...new Set(wanted.map((pair) => pair.collection))];
  await Promise.all(
    collections.map(async (collection) => {
      const schema = await fetchCollectionDefinition(client, collection, signal === undefined ? {} : { signal });
      for (const pair of wanted.filter((each) => each.collection === collection)) {
        const field = schema.fields.find((each) => each.name === pair.field);
        kinds.set(`${collection}.${pair.field}`, fieldKind(field?.type, field?.reference?.target));
      }
    }),
  );
  return kinds;
}

/**
 * A level filter's operand (ui-hierarchy-levels.v1): a literal as written (a `$` string too, R13),
 * or a relative value bound for the user (R15). Null: the level reads nothing (a token that needs
 * a user with no one signed in, or one that cannot be bound).
 */
function boundValue(level: TreeLevel, filter: TreeLevelFilter, context: ReadContext): string | null {
  const value = filter.value;
  if (!isTagged(value)) {
    return value === undefined ? 'true' : String(value);
  }
  const token = parse(value);
  const kind: FieldKind =
    token?.kind === 'user'
      ? 'user'
      : token?.kind === 'orgNode'
        ? filter.field === 'id'
          ? idKind(level.collection)
          : 'orgNode'
        : token?.kind === 'now'
          ? 'datetime'
          : (context.kinds?.get(`${level.collection}.${filter.field}`) ?? 'other');
  const bound = bind(
    value,
    kind,
    context.now ?? new Date().toISOString(),
    context.timeZone ?? runtimeZone(),
    context.userId,
    context.orgNodeId,
  );
  return 'value' in bound ? bound.value : null;
}

/** The fields one level asks for: the label and what the tree needs, never a hidden one (R7). */
export function levelFields(level: TreeLevel, permissions: PrincipalPermissions): string[] {
  const wanted = [level.label, level.badge, level.status, level.parent?.field, level.recursive];
  const fields = wanted.filter(
    (name): name is string => name !== undefined && fieldVisibility(permissions, level.collection, name) !== 'HIDDEN',
  );
  return [...new Set(fields)];
}

function baseQuery(level: TreeLevel, context: ReadContext): QueryPair[] | null {
  const pairs: QueryPair[] = [[`fields[${level.collection}]`, levelFields(level, context.permissions).join(',')]];
  for (const filter of level.filter ?? []) {
    const value = boundValue(level, filter, context);
    if (value === null) {
      // A `$user` filter with no user matches nothing: read nothing (spec p3/12's rule).
      return null;
    }
    pairs.push([`filter[${filter.field}][${filter.op}]`, value]);
  }
  return pairs;
}

/** A record as a node of `level`. */
export function nodeOf(levels: readonly TreeLevel[], level: TreeLevel, record: RecordResource): TreeNode {
  const text = (name: string | undefined): string | undefined => {
    if (name === undefined) {
      return undefined;
    }
    const value = fieldValue(record, name);
    return typeof value === 'string' || typeof value === 'number' ? String(value) : undefined;
  };
  return {
    key: nodeKey(level.key, record.id),
    level: level.key,
    id: record.id,
    label: text(level.label) ?? record.id,
    badge: text(level.badge),
    status: text(level.status),
    leaf: isLeafLevel(levels, level.key),
  };
}

export interface ListPage {
  readonly nodes: readonly TreeNode[];
  readonly more: boolean;
  readonly total: number;
}

function readQuery(read: LevelRead, context: ReadContext, page: number, size: number): QueryPair[] | null {
  const pairs = baseQuery(read.level, context);
  if (pairs === null) {
    return null;
  }
  if (read.field !== null && read.value !== null) {
    pairs.push(filterParam(read.field, 'eq', read.value));
  }
  if (read.rootsOf !== null && read.rootsOf !== read.field) {
    pairs.push(filterParam(read.rootsOf, 'isnull', true));
  }
  pairs.push(['sort', read.level.sort ?? read.level.label]);
  pairs.push(['page[number]', String(page)], ['page[size]', String(size)]);
  return pairs;
}

async function listOf(context: ReadContext, collection: string, query: readonly QueryPair[]) {
  try {
    const answer = await context.client.get<JsonApiListDocument>(recordPath(collection), {
      query: [...query],
      ...(context.signal === undefined ? {} : { signal: context.signal }),
    });
    return answer.data;
  } catch (error) {
    // R6: a level the caller may not read is empty, and the tree still renders.
    if (isApiError(error) && error.status === 403) {
      return null;
    }
    throw error;
  }
}

/**
 * One page of the list under `parent`: page `pages[i]` of each level read `i` (R17). A list that
 * holds two levels (a recursive level's own children and the next level's) reads both.
 */
export async function readListPage(
  context: ReadContext,
  parent: string,
  pages: readonly number[],
  size: number,
): Promise<{ readonly page: ListPage; readonly reads: readonly boolean[] }> {
  const reads = listReads(context.levels, parent);
  const parts = await Promise.all(
    reads.map(async (read, index) => {
      const number = pages[index] ?? 1;
      // 0: this read has no further page; the list's other read still pages.
      const query = number === 0 ? null : readQuery(read, context, number, size);
      const document = query === null ? null : await listOf(context, read.level.collection, query);
      const rows = document?.data ?? [];
      const meta = document?.meta as
        | { readonly page?: { readonly total?: number; readonly totalPages?: number } }
        | undefined;
      const totalPages = meta?.page?.totalPages ?? number;
      return {
        nodes: rows.map((record) => nodeOf(context.levels, read.level, record)),
        more: number > 0 && number < totalPages,
        total: meta?.page?.total ?? rows.length,
      };
    }),
  );
  return {
    page: {
      nodes: parts.flatMap((part) => part.nodes),
      more: parts.some((part) => part.more),
      total: parts.reduce((sum, part) => sum + part.total, 0),
    },
    reads: parts.map((part) => part.more),
  };
}

/**
 * Child counts of `nodes` (R16, C7): one `_aggregate` per child level, grouped by the tie, under
 * the caller's read scope. A node of a leaf level counts 0; a count the server would not give
 * stays unknown.
 */
export async function readCounts(context: ReadContext, nodes: readonly TreeNode[]): Promise<Map<string, number>> {
  const counts = new Map<string, number>();
  const open = nodes.filter((node) => !node.leaf);
  for (const node of nodes) {
    if (node.leaf) {
      counts.set(node.key, 0);
    }
  }
  const byLevel = new Map<string, TreeNode[]>();
  for (const node of open) {
    byLevel.set(node.level, [...(byLevel.get(node.level) ?? []), node]);
  }
  const jobs: Promise<void>[] = [];
  for (const [levelKey, group] of byLevel) {
    const reads = listReads(context.levels, nodeKey(levelKey, '_'));
    const found = new Map(group.map((node) => [node.id, 0]));
    let known = true;
    jobs.push(
      Promise.all(
        reads.map(async (read) => {
          if (read.field === null) {
            return;
          }
          const pairs = baseQuery(read.level, context);
          if (pairs === null) {
            return;
          }
          pairs.shift();
          pairs.push(
            ['groupBy', read.field],
            filterParam(
              read.field,
              'in',
              group.map((node) => node.id),
            ),
          );
          if (read.rootsOf !== null && read.rootsOf !== read.field) {
            pairs.push(filterParam(read.rootsOf, 'isnull', true));
          }
          try {
            const answer = await context.client.get<{
              readonly data: {
                readonly attributes: { readonly groups: readonly { key: Record<string, unknown>; count: number }[] };
              };
            }>(`${recordPath(read.level.collection)}/_aggregate`, {
              query: pairs,
              ...(context.signal === undefined ? {} : { signal: context.signal }),
            });
            for (const group of answer.data.data.attributes.groups) {
              const id = group.key[read.field];
              if (typeof id === 'string' && found.has(id)) {
                found.set(id, (found.get(id) ?? 0) + group.count);
              }
            }
          } catch (error) {
            if (!(isApiError(error) && error.status === 403)) {
              known = false;
            }
          }
        }),
      ).then(() => {
        if (known) {
          for (const node of group) {
            counts.set(node.key, found.get(node.id) ?? 0);
          }
        }
      }),
    );
  }
  await Promise.all(jobs);
  return counts;
}

type Found = Map<string, { readonly level: TreeLevel; readonly record: RecordResource }>;

function linkOf(record: RecordResource, field: string): string | null {
  const value = fieldValue(record, field);
  return typeof value === 'string' && value !== '' ? value : null;
}

function want(wanted: Map<string, Set<string>>, level: string, id: string): void {
  const set = wanted.get(level) ?? new Set<string>();
  set.add(id);
  wanted.set(level, set);
}

/**
 * A recursive level's path (R11): `ancestorsOf` answers root first, each step under the caller's
 * read scope. The topmost ancestor ties to the parent level, unless the walk stopped at a step
 * the caller cannot read (its own lookup is still set): then the path starts there.
 */
async function ancestorsOf(
  context: ReadContext,
  level: TreeLevel,
  recursive: string,
  key: string,
  record: RecordResource,
  records: Found,
  parentOf: Map<string, string>,
  wanted: Map<string, Set<string>>,
): Promise<void> {
  const pairs = baseQuery(level, context) ?? [];
  pairs.push(filterParam(recursive, 'ancestorsOf', record.id));
  const chain = (await listOf(context, level.collection, pairs))?.data ?? [];
  let parent: string = ROOT;
  for (const ancestor of chain) {
    const ancestorKey = nodeKey(level.key, ancestor.id);
    if (!records.has(ancestorKey)) {
      records.set(ancestorKey, { level, record: ancestor });
    }
    parentOf.set(ancestorKey, parent);
    parent = ancestorKey;
  }
  parentOf.set(key, parent);
  const top = chain[0];
  if (top === undefined || linkOf(top, recursive) !== null || level.parent === undefined) {
    return;
  }
  const tie = linkOf(top, level.parent.field);
  if (tie !== null) {
    parentOf.set(nodeKey(level.key, top.id), nodeKey(level.parent.level, tie));
    want(wanted, level.parent.level, tie);
  }
}

export interface SearchHit {
  readonly node: TreeNode;
  readonly path: readonly TreeNode[];
}

export interface SearchResult {
  readonly hits: readonly SearchHit[];
  /** Some level had more matches than `limit` (R20: "Showing the first N matches"). */
  readonly truncated: boolean;
}

export interface SearchCriteria {
  readonly term: string;
  /** A preset (R8): this level's `status` must be one of these. */
  readonly preset?: { readonly level: string; readonly statuses: readonly string[] } | undefined;
}

/**
 * Server search (R20): per level, `icontains` on the label (or each search field), at most
 * `limit` rows; then each hit's path, through `ancestorsOf` on a recursive level and the parent
 * lookups across levels, a batch of `filter[id][in]` per level step.
 */
export async function searchTree(context: ReadContext, criteria: SearchCriteria, limit: number): Promise<SearchResult> {
  const term = criteria.term.trim();
  const records: Found = new Map();
  const hitKeys: string[] = [];
  let truncated = false;
  await Promise.all(
    context.levels.map(async (level) => {
      if (criteria.preset !== undefined && criteria.preset.level !== level.key) {
        return;
      }
      const fields = term === '' ? [null] : (level.searchFields ?? [level.label]);
      await Promise.all(
        fields.map(async (field) => {
          if (field !== null && fieldVisibility(context.permissions, level.collection, field) === 'HIDDEN') {
            return;
          }
          const pairs = baseQuery(level, context);
          if (pairs === null) {
            return;
          }
          if (field !== null) {
            pairs.push(filterParam(field, 'icontains', term));
          }
          if (criteria.preset !== undefined && level.status !== undefined) {
            pairs.push(filterParam(level.status, 'in', criteria.preset.statuses));
          }
          pairs.push(['sort', level.sort ?? level.label], ['page[size]', String(limit)]);
          const document = await listOf(context, level.collection, pairs);
          const meta = document?.meta as { readonly page?: { readonly total?: number } } | undefined;
          if ((meta?.page?.total ?? 0) > limit) {
            truncated = true;
          }
          for (const record of document?.data ?? []) {
            const key = nodeKey(level.key, record.id);
            if (!records.has(key)) {
              records.set(key, { level, record });
              hitKeys.push(key);
            }
          }
        }),
      );
    }),
  );
  const parentOf = new Map<string, string>();
  const pending = [...hitKeys];
  // Walk up a level step at a time until every node's parent is known or the root.
  for (let step = 0; step < 64 && pending.length > 0; step += 1) {
    const wanted = new Map<string, Set<string>>();
    const ancestors: Promise<void>[] = [];
    for (const key of pending.splice(0)) {
      const entry = records.get(key);
      if (entry === undefined || parentOf.has(key)) {
        continue;
      }
      const { level, record } = entry;
      const self = level.recursive === undefined ? null : linkOf(record, level.recursive);
      if (self !== null && level.recursive !== undefined) {
        ancestors.push(ancestorsOf(context, level, level.recursive, key, record, records, parentOf, wanted));
        continue;
      }
      if (level.parent !== undefined) {
        const tie = linkOf(record, level.parent.field);
        if (tie === null) {
          parentOf.set(key, ROOT);
          continue;
        }
        parentOf.set(key, nodeKey(level.parent.level, tie));
        want(wanted, level.parent.level, tie);
      } else {
        parentOf.set(key, ROOT);
      }
    }
    await Promise.all(ancestors);
    for (const [levelKey, ids] of wanted) {
      const level = context.levels.find((each) => each.key === levelKey);
      const missing = [...ids].filter((id) => !records.has(nodeKey(levelKey, id)));
      if (level === undefined || missing.length === 0) {
        continue;
      }
      const pairs = baseQuery(level, context) ?? [];
      pairs.push(filterParam('id', 'in', missing), ['page[size]', String(missing.length)]);
      const document = await listOf(context, level.collection, pairs);
      for (const record of document?.data ?? []) {
        const key = nodeKey(level.key, record.id);
        records.set(key, { level, record });
        pending.push(key);
      }
    }
  }
  const nodeFor = (key: string): TreeNode | undefined => {
    const entry = records.get(key);
    return entry === undefined ? undefined : nodeOf(context.levels, entry.level, entry.record);
  };
  const hits: SearchHit[] = [];
  for (const key of hitKeys) {
    const node = nodeFor(key);
    if (node === undefined) {
      continue;
    }
    const path: TreeNode[] = [];
    const seen = new Set([key]);
    let parent = parentOf.get(key);
    while (parent !== undefined && parent !== ROOT && !seen.has(parent)) {
      seen.add(parent);
      const step = nodeFor(parent);
      if (step === undefined) {
        // An unreadable ancestor: the hit shows under the last readable one, or as a root.
        break;
      }
      path.unshift(step);
      parent = parentOf.get(parent);
    }
    hits.push({ node, path });
  }
  return { hits, truncated };
}

/** The level and id a node key names. */
export function splitKey(key: string): { readonly level: string; readonly id: string } {
  return { level: levelOfKey(key) ?? '', id: idOfKey(key) };
}
