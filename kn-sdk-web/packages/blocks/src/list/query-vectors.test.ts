// @vitest-environment node
/**
 * The list query vectors (kn-dev spec p2/46 R47): kn-protocol `ui/conformance/query/list.json`
 * (the symlink `conformance`), run on today's TS (`@kn/sdk`'s `query`, `list/query.ts`,
 * `list/state.ts`, `list/fixed.ts`) until the Rust core owns them (§7 PR 3). The file is the
 * contract `kn-ui-core`'s `query::tests` run too. Its inputs are the `CASES` below; its outputs
 * are what TS computes, reviewed like code. `KN_WRITE_QUERY_VECTORS=1` rewrites the file.
 *
 * A refused input (`query` throws, a criteria or fixed list is null) is `{"refused": true}`: the
 * message is each implementation's own.
 */
import { readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { type CollectionQuery, type CollectionSchema, type CollectionSchemaField, query } from '@kn/sdk';
import { describe, expect, it } from 'vitest';
import { field } from '../testing/fixtures.ts';
import { type FixedFilter, fixedCriteria, routeFilters, userFilters } from './fixed.ts';
import { aggregatePairs, type Criteria, conditionCriteria } from './query.ts';
import {
  type Condition,
  type Defaults,
  effectiveState,
  type ListMode,
  nextSort,
  parseSort,
  parseUrl,
  type SortLevel,
  type UrlState,
  type ViewState,
  writeSort,
  writeUrl,
} from './state.ts';

type Json = null | boolean | number | string | Json[] | { [key: string]: Json };

const FILE = join(dirname(fileURLToPath(import.meta.url)), 'conformance', 'list.json');
const WRITE = process.env.KN_WRITE_QUERY_VECTORS === '1';

/** The members of a schema field the list's query reads: name, computed, operators. */
interface VectorField {
  readonly name: string;
  readonly computed?: boolean;
  readonly operators?: readonly { readonly name: string; readonly operand?: string }[];
}

const FIELDS: readonly VectorField[] = [
  { name: 'title' },
  { name: 'amount' },
  { name: 'stage', operators: [{ name: 'eq' }, { name: 'neq' }, { name: 'in' }, { name: 'isnull' }] },
  {
    name: 'tags',
    operators: [{ name: 'containsAny' }, { name: 'containsAll' }, { name: 'eq', operand: 'string-array' }],
  },
  { name: 'score', computed: true },
  { name: 'owner' },
];

function schemaFields(fields: readonly VectorField[]): CollectionSchemaField[] {
  return fields.map((entry) =>
    field(entry.name, 'STRING', {
      ...(entry.computed === undefined ? {} : { computed: entry.computed }),
      ...(entry.operators === undefined
        ? {}
        : { operators: entry.operators as NonNullable<CollectionSchemaField['operators']> }),
    }),
  );
}

function schemaOf(fields: readonly VectorField[]): CollectionSchema {
  return {
    name: 'deals',
    displayName: 'Deals',
    systemCollection: false,
    kind: 'data',
    tenancy: 'tenant',
    readOnly: false,
    displayField: 'title',
    fields: schemaFields(fields),
  } as CollectionSchema;
}

function refusable<T>(run: () => T | null): T | { refused: true } {
  try {
    const result = run();
    return result === null ? { refused: true } : result;
  } catch (error) {
    if (error instanceof TypeError) return { refused: true };
    throw error;
  }
}

/** Criteria with their pairs, so a port checks both the shape and the wire. */
function withPairs(criteria: Criteria | null): Json {
  return criteria === null
    ? { refused: true }
    : { criteria: criteria as Json, pairs: query({ filter: criteria }) as unknown as Json };
}

/**
 * Every object of the inputs with its members in key order: the Rust core reads a JSON object's
 * members in key order (kn-dev spec p2/46 R35), JavaScript in insertion order, so an input written
 * in key order means the same to both.
 */
function keyOrdered<T>(value: T): T {
  if (Array.isArray(value)) return value.map(keyOrdered) as T;
  if (value !== null && typeof value === 'object') {
    return Object.fromEntries(
      Object.keys(value)
        .sort()
        .map((name) => [name, keyOrdered((value as Record<string, unknown>)[name])]),
    ) as T;
  }
  return value;
}

/** Each case's members in place, each member's value key-ordered. */
function inputsKeyOrdered<T extends Record<string, readonly Record<string, unknown>[]>>(groups: T): T {
  return Object.fromEntries(
    Object.entries(groups).map(([group, cases]) => [
      group,
      cases.map((entry) => Object.fromEntries(Object.entries(entry).map(([name, value]) => [name, keyOrdered(value)]))),
    ]),
  ) as unknown as T;
}

const CASES = inputsKeyOrdered({
  query: [
    { name: 'empty', input: {} },
    {
      name: 'scalar filters',
      input: { filter: { title: { eq: 'A' }, amount: { gt: 5, lte: 10 }, done: { eq: true } } },
    },
    { name: 'in joins with commas', input: { filter: { stage: { in: ['open', 'won'] } } } },
    { name: 'in with a comma is refused', input: { filter: { stage: { in: ['a,b'] } } } },
    { name: 'empty in is refused', input: { filter: { stage: { in: [] } } } },
    { name: 'string arrays are JSON', input: { filter: { tags: { containsAny: ['a', 'b'], eq: ['x'] } } } },
    { name: 'a number in a string array is refused', input: { filter: { tags: { containsAll: [1] } } } },
    { name: 'an unknown operator is refused', input: { filter: { title: { like: 'A' } } } },
    { name: 'a bad field is refused', input: { filter: { 'ti tle': { eq: 'A' } } } },
    { name: 'an array for a scalar operator is refused', input: { filter: { title: { gt: ['A'] } } } },
    { name: 'sort levels and a relationship path', input: { sort: ['title', '-amount', 'owner.name'] } },
    { name: 'an empty sort is refused', input: { sort: [] } },
    { name: 'a repeated sort field is refused', input: { sort: ['title', '-title'] } },
    { name: 'a sort path two deep is refused', input: { sort: ['owner.team.name'] } },
    { name: 'page number only', input: { page: { number: 2 } } },
    { name: 'page number and size', input: { page: { number: 3, size: 50 } } },
    { name: 'page zero is refused', input: { page: { number: 0 } } },
    { name: 'a fractional page size is refused', input: { page: { number: 1, size: 2.5 } } },
    { name: 'fields per type', input: { fields: { deals: ['title', 'amount'], users: ['name'] } } },
    { name: 'an empty fieldset', input: { fields: { deals: [] } } },
    { name: 'a bad type is refused', input: { fields: { Deals: ['title'] } } },
    { name: 'include paths', input: { include: ['owner', 'owner.team'] } },
    { name: 'an empty include writes nothing', input: { include: [] } },
    { name: 'implementation params', input: { params: { groupBy: 'stage', 'filter-mode': 'x' } } },
    { name: 'a reserved param is refused', input: { params: { search: 'x' } } },
    {
      name: 'every member in order',
      input: {
        params: { groupBy: 'stage' },
        include: ['owner'],
        fields: { deals: ['title'] },
        page: { number: 1, size: 20 },
        sort: ['-amount'],
        filter: { title: { icontains: 'a' } },
      },
    },
  ] as { name: string; input: Json }[],
  conditions: [
    {
      name: 'ANDed conditions',
      conditions: [
        { field: 'stage', op: 'in', value: ['open', 'won'] },
        { field: 'amount', op: 'gt', value: 5 },
      ],
    },
    {
      name: 'two operators on one field',
      conditions: [
        { field: 'amount', op: 'gte', value: 1 },
        { field: 'amount', op: 'lt', value: 9 },
      ],
    },
    {
      name: 'a fixed filter wins on its field and operator',
      conditions: [{ field: 'title', op: 'eq', value: 'A' }],
      base: { title: { eq: 'B' } },
    },
    {
      name: "a fixed filter beside the user's",
      conditions: [{ field: 'title', op: 'eq', value: 'A' }],
      base: { title: { neq: 'C' }, stage: { eq: 'open' } },
    },
    { name: 'an unknown field reads nothing', conditions: [{ field: 'gone', op: 'eq', value: 'x' }] },
    { name: 'an unknown operator reads nothing', conditions: [{ field: 'title', op: 'nope', value: 'x' }] },
    { name: 'a computed field reads nothing', conditions: [{ field: 'score', op: 'eq', value: 1 }] },
    {
      name: 'an operator the type does not list reads nothing',
      conditions: [{ field: 'stage', op: 'contains', value: 'o' }],
    },
    { name: 'a scalar for a list operator reads nothing', conditions: [{ field: 'stage', op: 'in', value: 'open' }] },
    { name: 'a list for a scalar operator reads nothing', conditions: [{ field: 'stage', op: 'eq', value: ['open'] }] },
    { name: 'a string-array operand takes a list', conditions: [{ field: 'tags', op: 'eq', value: ['a'] }] },
    { name: 'an empty list reads nothing', conditions: [{ field: 'stage', op: 'in', value: [] }] },
    { name: 'a comma in an in value reads nothing', conditions: [{ field: 'stage', op: 'in', value: ['a,b'] }] },
    {
      name: 'a field and operator twice reads nothing',
      conditions: [
        { field: 'title', op: 'eq', value: 'a' },
        { field: 'title', op: 'eq', value: 'b' },
      ],
    },
  ] as { name: string; conditions: Condition[]; base?: Criteria }[],
  fixed: [
    {
      name: 'scalars and lists',
      filters: [
        { field: 'stage', op: 'in', value: ['open'] },
        { field: 'amount', op: 'gt', value: 3 },
      ],
    },
    {
      name: "a route token takes the route's parameter",
      filters: [{ field: 'owner', op: 'eq', value: { $route: 'owner' } }],
      params: { owner: 'u7' },
    },
    {
      name: 'a route token with no parameter reads nothing',
      filters: [{ field: 'owner', op: 'eq', value: { $route: 'owner' } }],
      params: {},
    },
    {
      name: 'an empty route parameter reads nothing',
      filters: [{ field: 'owner', op: 'eq', value: { $route: 'owner' } }],
      params: { owner: '' },
    },
    {
      name: 'a user token takes the signed-in user',
      filters: [{ field: 'owner', op: 'eq', value: { $user: 'id' } }],
      userId: 'u1',
    },
    {
      name: 'a user token with nobody signed in reads nothing',
      filters: [{ field: 'owner', op: 'eq', value: { $user: 'id' } }],
      userId: null,
    },
    {
      name: 'a token that is not exactly {"$user": "id"} cannot be sent',
      filters: [{ field: 'owner', op: 'eq', value: { $user: 'name' } }],
      userId: 'u1',
    },
    { name: 'an operator the field refuses reads nothing', filters: [{ field: 'stage', op: 'contains', value: 'o' }] },
    { name: 'a list for a scalar operator reads nothing', filters: [{ field: 'amount', op: 'eq', value: ['1'] }] },
  ] as { name: string; filters: FixedFilter[]; params?: Record<string, string>; userId?: string | null }[],
  aggregate: [
    { name: 'group only', filter: {}, groupBy: 'stage', sumOf: [] },
    {
      name: 'filters, group and sums',
      filter: { amount: { gt: 0 }, stage: { in: ['open', 'won'] } },
      groupBy: 'stage',
      sumOf: ['amount', 'score'],
    },
  ] as { name: string; filter: Criteria; groupBy: string; sumOf: string[] }[],
  url: [
    { name: 'clean', query: {} },
    {
      name: 'every member',
      query: {
        view: 'mine',
        filter: '[{"field":"stage","op":"eq","value":"open"}]',
        sort: 'title,-amount',
        page: '2',
        pageSize: '50',
        group: 'stage',
        mode: 'kanban',
        cols: 'title,amount',
      },
    },
    { name: 'explicit none', query: { view: '', group: '' } },
    { name: 'a filter that is not JSON is invalid', query: { filter: '[{' } },
    { name: 'a filter that is not conditions is invalid', query: { filter: '{"field":"a"}' } },
    {
      name: 'a condition with an object value is invalid',
      query: { filter: '[{"field":"a","op":"eq","value":{"x":1}}]' },
    },
    {
      name: 'bad numbers, group, mode and columns are dropped',
      query: { page: '0', pageSize: '01', group: '1bad', mode: 'grid', cols: 'a,,a,1b' },
    },
    { name: 'a sort keeps its good, first levels', query: { sort: 'a,-a,b c,-d' } },
  ] as { name: string; query: Record<string, string> }[],
  sort: [
    { name: 'a click sorts by a new field', current: [{ field: 'a', direction: 'asc' }], field: 'b', add: false },
    {
      name: 'a click on the first level flips it',
      current: [
        { field: 'a', direction: 'asc' },
        { field: 'b', direction: 'desc' },
      ],
      field: 'a',
      add: false,
    },
    {
      name: 'a click on a later level sorts by it alone',
      current: [
        { field: 'a', direction: 'asc' },
        { field: 'b', direction: 'desc' },
      ],
      field: 'b',
      add: false,
    },
    { name: 'shift adds a level', current: [{ field: 'a', direction: 'asc' }], field: 'b', add: true },
    {
      name: 'shift flips a level in place',
      current: [
        { field: 'a', direction: 'asc' },
        { field: 'b', direction: 'desc' },
      ],
      field: 'b',
      add: true,
    },
    {
      name: 'shift adds nothing past five levels',
      current: ['a', 'b', 'c', 'd', 'e'].map((name) => ({ field: name, direction: 'asc' })),
      field: 'f',
      add: true,
    },
  ] as { name: string; current: SortLevel[]; field: string; add: boolean }[],
  effective: [
    { name: 'nothing: the table, page 1', url: {}, view: null, defaults: {} },
    {
      name: "the block's defaults",
      url: {},
      view: null,
      defaults: { columns: ['title'], sort: [{ field: 'title', direction: 'asc' }] },
    },
    {
      name: 'the view over the defaults',
      url: {},
      view: {
        columns: ['amount'],
        filters: [{ field: 'stage', op: 'eq', value: 'open' }],
        sort: [{ field: 'amount', direction: 'desc' }],
        pageSize: 50,
        groupBy: 'stage',
        mode: 'kanban',
        modeConfig: { laneField: 'stage' },
      },
      defaults: { columns: ['title'], sort: [{ field: 'title', direction: 'asc' }] },
    },
    {
      name: 'a view with no columns or sort keeps the defaults',
      url: {},
      view: { columns: [], filters: [], sort: [] },
      defaults: { columns: ['title'], sort: [{ field: 'title', direction: 'asc' }] },
    },
    {
      name: 'the URL over the view',
      url: {
        filter: [],
        sort: [{ field: 'title', direction: 'asc' }],
        page: 3,
        pageSize: 10,
        group: null,
        mode: 'gallery',
        cols: ['owner'],
      },
      view: {
        columns: ['amount'],
        filters: [{ field: 'stage', op: 'eq', value: 'open' }],
        sort: [{ field: 'amount', direction: 'desc' }],
        pageSize: 50,
        groupBy: 'stage',
        mode: 'kanban',
      },
      defaults: {},
    },
    {
      name: "the user's mode choice over the view's",
      url: {},
      view: { columns: [], filters: [], sort: [], mode: 'kanban' },
      defaults: {},
      choice: 'calendar',
    },
    {
      name: 'an unknown view mode is the table',
      url: {},
      view: { columns: [], filters: [], sort: [], mode: 'grid' },
      defaults: {},
    },
    { name: 'an invalid URL filter stays invalid', url: { filter: 'invalid' }, view: null, defaults: {} },
  ] as { name: string; url: UrlState; view: ViewState | null; defaults: Defaults; choice?: ListMode }[],
});

function computed(): Json {
  const fields = schemaFields(FIELDS);
  const schema = schemaOf(FIELDS);
  return {
    description:
      "The list's query (kn-dev spec p2/46 R47; spec p1/08's grammar, p2/28's list state, p3/12 C11 and p4/09 C13's fixed filters): each case's input and the exact output. `fields` holds the members of the collection's fields the query reads. A refused input is `{\"refused\": true}`: the list reads nothing. `query`: a structured query to its pairs, in the order filter, sort, page, fields, include, params. `conditions`: a list's conditions merged with the fixed `base` (a fixed filter wins on its field and operator), with the pairs they send. `fixed`: route tokens filled from `params`, then user tokens from `userId`, then the criteria. `aggregate`: the pairs of an `_aggregate` read. `url`: a page's query read as list state (`parsed`) and written back (`written`). `sort`: a header click (`add`: Shift). `effective`: the URL over the saved view over the block's defaults, and the user's mode choice; a member absent from `expect` is unset (`columns`: the list's own choice, `pageSize`: the server's `query.page-size.default`).",
    fields: FIELDS as unknown as Json,
    query: CASES.query.map((entry) => ({
      ...entry,
      expect: refusable(() => query(entry.input as CollectionQuery)) as Json,
    })),
    conditions: CASES.conditions.map((entry) => ({
      ...entry,
      expect: withPairs(conditionCriteria(entry.conditions, fields, entry.base ?? {})),
    })) as unknown as Json,
    fixed: CASES.fixed.map((entry) => {
      const routed = routeFilters(entry.filters, entry.params);
      const filled = userFilters(routed, entry.userId ?? null);
      return { ...entry, expect: withPairs(filled === null ? null : fixedCriteria(filled, schema)) };
    }) as unknown as Json,
    aggregate: CASES.aggregate.map((entry) => ({
      ...entry,
      expect: aggregatePairs(entry.filter, entry.groupBy, entry.sumOf),
    })) as unknown as Json,
    url: CASES.url.map((entry) => {
      const parsed = parseUrl((name) => (Object.hasOwn(entry.query, name) ? (entry.query[name] as string) : null));
      return { ...entry, expect: { parsed, written: writeUrl(parsed) } };
    }) as unknown as Json,
    sort: CASES.sort.map((entry) => {
      const next = nextSort(entry.current, entry.field, entry.add);
      return { ...entry, expect: { next, written: writeSort(next), reparsed: parseSort(writeSort(next)) } };
    }) as unknown as Json,
    effective: CASES.effective.map((entry) => ({
      ...entry,
      expect: effectiveState(entry.url, entry.view, entry.defaults, entry.choice),
    })) as unknown as Json,
  };
}

/** JSON as written to the file: `undefined` members dropped. */
const plain = (value: Json): Json => JSON.parse(JSON.stringify(value)) as Json;

describe('list query vectors', () => {
  if (WRITE) {
    it('writes list.json', () => {
      writeFileSync(FILE, `${JSON.stringify(plain(computed()), null, 2)}\n`);
    });
  }

  it("today's TS reproduces list.json", () => {
    const file = JSON.parse(readFileSync(FILE, 'utf8')) as Json;
    expect(plain(computed())).toEqual(file);
  });

  it('covers every section R47 names', () => {
    const file = JSON.parse(readFileSync(FILE, 'utf8')) as Record<string, { expect: Json }[]>;
    for (const section of ['query', 'conditions', 'fixed', 'aggregate', 'url', 'sort', 'effective']) {
      expect(file[section]?.length, section).toBeGreaterThan(0);
    }
    expect(file.query?.some((entry) => JSON.stringify(entry.expect) === '{"refused":true}')).toBe(true);
  });
});
