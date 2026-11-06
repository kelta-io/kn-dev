/**
 * P2.03 — aggregates and the latest value (kn-dev spec specs/p2/03-query-breadth.md → Aggregate
 * contract, Access contract, C14–C22; inventory row `core.query.aggregate`).
 *
 * Kelta Next suite. `GET /api/{collection}/_aggregate` answers one `record-aggregates` resource:
 * `groupBy` (several fields), `sumOf`, `avgOf`, `minOf`, `maxOf`, the list's `filter[…]`, and the
 * list's read scope. Today's `/latest` is a list query (spec C20), checked here too.
 *
 * Every describe takes `forSlice('p2/03')` (../support/slices.ts): tagged `@p2-03`, skipped until the
 * stack has built the slice.
 *
 * Fixture (this file's own): `<p>_regions` (name) and `<p>_tickets` (status, priority STRING;
 * rating INTEGER; score DOUBLE; opened DATE; region LOOKUP → regions), seeded one at a time:
 *   t1  open    high  rating 5     score 1.5   opened 2026-01-01  r1
 *   t2  open    low   rating 3     score 2.5   opened 2026-02-01  r1
 *   t3  closed  high  rating 4     score null  opened 2026-03-01  r2
 *   t4  open    high  rating null  score 4     opened null        no region
 *   t5  null    low   rating 1     score null  opened null        no region
 *
 * Environment: ../support/records.ts's; MEMBER_TOKEN for the member case; ALLOW_MUTATION=1 for the
 * limit case, which lowers tenant A's `query.aggregate.max-groups` and removes the value after.
 * The rounding case needs tenant A at the default `query.aggregate.avg-scale` (6).
 */
import { expect, test, type APIRequestContext } from '@playwright/test';
import { grantOwnedRecordAccess, releaseOwnedRecordAccess, type FixtureCall } from '../../support/owned-record-access';
import { eventually } from '../support/collections';
import {
  call,
  createNamedCollection,
  createRecord,
  deleteCollection,
  expectError,
  gateOnRecordSlices,
  isRecord,
  memberA,
  show,
  targetOf,
  tenantA,
  uniqueName,
  type ApiResult,
  type Client,
  type Resource,
  type UserCollection,
} from '../support/records';
import { forSlice, sliceBuilt } from '../support/slices';
import { admin, ALLOW_MUTATION, need, ownTenantId, platform, removeTenantSettingValue, WAITS, writeTenantSettingValue } from '../support/tenancy';

interface Group {
  readonly key: Record<string, unknown>;
  readonly count: number;
  readonly sum?: Record<string, unknown>;
  readonly avg?: Record<string, unknown>;
  readonly min?: Record<string, unknown>;
  readonly max?: Record<string, unknown>;
}

/** The `record-aggregates` resource of an answer. */
function aggregateOf(result: ApiResult): Record<string, unknown> {
  const data = result.body.data;
  expect(isRecord(data), `data in ${show(result)}`).toBe(true);
  return data as Record<string, unknown>;
}

function attributesOf(result: ApiResult): Record<string, unknown> {
  const attributes = aggregateOf(result).attributes;
  expect(isRecord(attributes), show(result)).toBe(true);
  return attributes as Record<string, unknown>;
}

function groupsOf(result: ApiResult): Group[] {
  const groups = attributesOf(result).groups;
  expect(Array.isArray(groups), show(result)).toBe(true);
  return (groups as unknown[]).filter(isRecord) as unknown as Group[];
}

/** `[key values joined by '|', count]` per group, in answer order. */
function countsOf(result: ApiResult): Array<[string, number]> {
  return groupsOf(result).map((group) => [Object.values(group.key).map((value) => String(value)).join('|'), group.count]);
}

/** A list's total: `meta.page.total` (spec p2/40 D5). */
function listTotal(result: ApiResult): number {
  const meta = isRecord(result.body.meta) ? result.body.meta : {};
  const page = isRecord(meta.page) ? meta.page : {};
  return Number(page.total);
}

test.describe('P2.03 aggregates', forSlice('p2/03'), () => {
  gateOnRecordSlices();

  let regions: UserCollection | null = null;
  let tickets: UserCollection | null = null;
  const seed: Record<string, Resource> = {};

  test.beforeAll(async ({ playwright }) => {
    test.setTimeout(180_000);
    const context = await playwright.request.newContext();
    try {
      const prefix = uniqueName('acc_p203a');
      regions = await createNamedCollection(context, tenantA, `${prefix}_regions`, [{ name: 'name', type: 'STRING' }], true, {canRead: true, canCreate: true});
      tickets = await createNamedCollection(context, tenantA, `${prefix}_tickets`, [
        { name: 'status', type: 'STRING' },
        { name: 'priority', type: 'STRING' },
        { name: 'rating', type: 'INTEGER' },
        { name: 'score', type: 'DOUBLE' },
        { name: 'opened', type: 'DATE' },
        { name: 'region', type: 'LOOKUP', relationshipName: 'Region', relationships: targetOf(regions.id) },
      ], true, {canRead: true, canCreate: true});
      seed.r1 = await createRecord(context, tenantA, regions.name, { name: 'North' });
      seed.r2 = await createRecord(context, tenantA, regions.name, { name: 'South' });
      const region = (label: string) => ({ region: { data: { type: regions?.name, id: seed[label].id } } });
      const rows: ReadonlyArray<readonly [string, Record<string, unknown>, string | null]> = [
        ['t1', { status: 'open', priority: 'high', rating: 5, score: 1.5, opened: '2026-01-01' }, 'r1'],
        ['t2', { status: 'open', priority: 'low', rating: 3, score: 2.5, opened: '2026-02-01' }, 'r1'],
        ['t3', { status: 'closed', priority: 'high', rating: 4, opened: '2026-03-01' }, 'r2'],
        ['t4', { status: 'open', priority: 'high', score: 4 }, null],
        ['t5', { priority: 'low', rating: 1 }, null],
      ];
      for (const [label, attributes, regionLabel] of rows) {
        seed[label] = await createRecord(context, tenantA, tickets.name, attributes,
          regionLabel === null ? undefined : region(regionLabel));
      }
    } finally {
      await context.dispose();
    }
  });

  test.afterAll(async ({ playwright }) => {
    const context = await playwright.request.newContext();
    try {
      for (const collection of [tickets, regions]) {
        if (collection !== null) {
          await deleteCollection(context, tenantA, collection);
        }
      }
    } finally {
      await context.dispose();
    }
  });

  function name(): string {
    if (tickets === null) {
      throw new Error('fixture not created');
    }
    return tickets.name;
  }

  async function aggregate(request: APIRequestContext, query: string, client: Client = tenantA): Promise<ApiResult> {
    const path = `/api/${name()}/_aggregate${query === '' ? '' : `?${query}`}`;
    const reply = await call(request, client, 'GET', path);
    expect(reply.status, `${path}: ${show(reply)}`).toBe(200);
    return reply;
  }

  test('group by one field', async ({ request }) => {
    const reply = await aggregate(request, 'groupBy=status');
    // Count descending, then key ascending with null last (spec C17, C19).
    expect(countsOf(reply)).toEqual([['open', 3], ['closed', 1], ['null', 1]]);
    expect(groupsOf(reply)[2].key).toEqual({ status: null });
    expect(attributesOf(reply).total).toBe(5);
    expect(attributesOf(reply).groupBy).toEqual(['status']);
  });

  test('measures per group', async ({ request }) => {
    const reply = await aggregate(request, 'groupBy=status&sumOf=rating&avgOf=rating,score&minOf=opened&maxOf=opened');
    const open = groupsOf(reply)[0];
    expect(open.key).toEqual({ status: 'open' });
    expect(open.sum).toEqual({ rating: 8 });
    // Nulls are ignored; avg is exact, rounded half-even to 6 digits (spec C18).
    expect(open.avg).toEqual({ rating: 4, score: 2.666667 });
    expect(open.min).toEqual({ opened: '2026-01-01' });
    expect(open.max).toEqual({ opened: '2026-02-01' });
    const closed = groupsOf(reply)[1];
    expect(closed.avg).toEqual({ rating: 4, score: null });
    // Only the requested members.
    const plain = groupsOf(await aggregate(request, 'groupBy=status'))[0];
    expect(Object.keys(plain).sort()).toEqual(['count', 'key']);
  });

  test('group by two fields', async ({ request }) => {
    const reply = await aggregate(request, 'groupBy=status,priority');
    expect(countsOf(reply)).toEqual([['open|high', 2], ['closed|high', 1], ['open|low', 1], ['null|low', 1]]);
    expect(groupsOf(reply)[0].key).toEqual({ status: 'open', priority: 'high' });
  });

  test('a reference key is the id', async ({ request }) => {
    const reply = await aggregate(request, 'groupBy=region');
    expect(countsOf(reply)).toEqual([[seed.r1.id, 2], ['null', 2], [seed.r2.id, 1]]);
  });

  test('without groupBy one group', async ({ request }) => {
    const all = await aggregate(request, 'avgOf=rating');
    expect(groupsOf(all)).toEqual([{ key: {}, count: 5, avg: { rating: 3.25 } }]);
    expect(attributesOf(all).groupBy).toEqual([]);
    const none = await aggregate(request, 'filter[status][eq]=nobody&sumOf=rating');
    expect(groupsOf(none)).toEqual([{ key: {}, count: 0, sum: { rating: null } }]);
    expect(attributesOf(none).total).toBe(0);
  });

  test('filters as on the list', async ({ request }) => {
    const reply = await aggregate(request, 'groupBy=status&filter[rating][gte]=4');
    expect(countsOf(reply)).toEqual([['closed', 1], ['open', 1]]);
    const isnull = await aggregate(request, 'filter[status][isnull]=true');
    expect(countsOf(isnull)).toEqual([['', 1]]);
  });

  test('the answer is a record-aggregates resource', async ({ request }) => {
    const reply = await aggregate(request, 'groupBy=status&avgOf=rating');
    expect(reply.headers['content-type']).toBe('application/vnd.api+json');
    expect(reply.body.jsonapi).toEqual({ version: '1.1' });
    const data = aggregateOf(reply);
    expect(data.type).toBe('record-aggregates');
    expect(String(data.id)).toMatch(/^[0-9a-f]{32}$/);
    const relationships = isRecord(data.relationships) ? data.relationships : {};
    const collection = isRecord(relationships.collection) ? relationships.collection.data : undefined;
    expect(collection).toEqual({ type: 'collections', id: tickets?.id });
    const self = isRecord(data.links) ? String(data.links.self) : '';
    expect(self).toContain(`/api/${name()}/_aggregate?`);
    expect(isRecord(reply.body.links) ? reply.body.links.self : undefined).toBe(self);
    expect(reply.body.included, 'no included').toBeUndefined();
    // One id per distinct question, whatever the parameter order.
    expect(aggregateOf(await aggregate(request, 'avgOf=rating&groupBy=status')).id).toBe(data.id);
    expect(aggregateOf(await aggregate(request, 'groupBy=priority&avgOf=rating')).id).not.toBe(data.id);
  });

  test('parameter errors', async ({ request }) => {
    const cases: ReadonlyArray<readonly [string, string]> = [
      ['groupBy=nope', 'groupBy'],
      ['groupBy=', 'groupBy'],
      ['groupBy=status,priority,rating,score', 'groupBy'],
      ['avgOf=status', 'avgOf'],
      ['sumOf=opened', 'sumOf'],
      ['minOf=nope', 'minOf'],
      ['avg=rating', 'avg'],
      ['groupBy=status&include=region', 'include'],
      ['groupBy=status&sort=status', 'sort'],
      ['groupBy=status&page[size]=1', 'page[size]'],
      ['filter[nope][eq]=1', 'filter[nope][eq]'],
    ];
    for (const [query, parameter] of cases) {
      const reply = await call(request, tenantA, 'GET', `/api/${name()}/_aggregate?${query}`);
      const error = expectError(reply, 400, 'INVALID_QUERY');
      expect(error.source?.parameter, `${query}: ${show(reply)}`).toBe(parameter);
    }
    const unknown = `/api/${uniqueName('acc_p203a_nope')}/_aggregate`;
    expectError(await call(request, tenantA, 'GET', unknown), 404, 'NOT_FOUND');
    expect((await call(request, tenantA, 'POST', `/api/${name()}/_aggregate`, { body: { data: {} } })).status).toBe(405);
  });

  test('counts match the list', async ({ request }) => {
    for (const group of groupsOf(await aggregate(request, 'groupBy=status'))) {
      const status = group.key.status;
      const filter = status === null ? 'filter[status][isnull]=true' : `filter[status][eq]=${String(status)}`;
      const list = await call(request, tenantA, 'GET', `/api/${name()}?${filter}`);
      expect(listTotal(list), `${filter}: ${show(list)}`).toBe(group.count);
    }
  });

  test('a member reads as on the list', async ({ request }) => {
    // The read scope is the list's (spec Access contract; Q1): a user collection with no
    // readPermission answers the member as the admin; `users` refuses the member as its list does.
    if (sliceBuilt('p2/14')) expect(memberA, 'selected P2 fixture requires MEMBER_TOKEN').not.toBeNull();
    else test.skip(memberA === null, WAITS.member);
    const member = memberA as Client;
    const transport = (client: Client): FixtureCall => (method, path, body) =>
      call(request, client, method, path, body === undefined ? {} : {body});
    const grants: string[] = [];
    try {
      // Only the positive user-collection read is granted; users/setup denials stay intact.
      for (const collection of [tickets!]) {
        const grant = await grantOwnedRecordAccess(transport(tenantA), eventually, sliceBuilt('p2/14'), collection,
          {canRead: true}, transport(member));
        if (grant !== undefined) grants.push(grant);
      }
      const asMember = await aggregate(request, 'groupBy=status', member);
      expect(countsOf(asMember)).toEqual(countsOf(await aggregate(request, 'groupBy=status')));
      const users = await call(request, member, 'GET', '/api/users/_aggregate');
      expectError(users, 403, 'FORBIDDEN');
      expect((await call(request, member, 'GET', '/api/users')).status).toBe(403);
    } finally {
      for (const grant of grants.reverse()) await releaseOwnedRecordAccess(transport(tenantA), eventually, grant);
    }
  });

  test('past max-groups the aggregate is refused', async ({ request }) => {
    test.skip(!ALLOW_MUTATION, WAITS.mutation);
    const setting = 'query.aggregate.max-groups';
    // A `platform`-exposure limit: the platform admin sets tenant A's value (spec p1/04).
    const operator = need(platform, WAITS.platform);
    const tenantId = await ownTenantId(request, admin);
    const set = await writeTenantSettingValue(request, operator, tenantId, setting, 2);
    expect([200, 201], JSON.stringify(set.body)).toContain(set.status);
    try {
      const path = `/api/${name()}/_aggregate?groupBy=status`;
      await eventually(`${setting} = 2 is served`, async () => (await call(request, tenantA, 'GET', path)).status === 400);
      const error = expectError(await call(request, tenantA, 'GET', path), 400, 'AGGREGATE_TOO_LARGE');
      expect(error.source?.parameter).toBe('groupBy');
      // Two groups fit; one group always does.
      expect(countsOf(await aggregate(request, 'groupBy=priority'))).toEqual([['high', 3], ['low', 2]]);
      expect(countsOf(await aggregate(request, ''))).toEqual([['', 5]]);
    } finally {
      await removeTenantSettingValue(request, operator, tenantId, setting);
    }
  });

  test('the latest value is a list query', async ({ request }) => {
    // Today's `/latest?fields=status` (spec C20): the newest matching record's fields.
    const list = await call(request, tenantA, 'GET',
      `/api/${name()}?filter[priority][eq]=high&sort=-createdAt&page[size]=1&fields[${name()}]=status,createdAt`);
    expect(list.status, show(list)).toBe(200);
    const data = Array.isArray(list.body.data) ? list.body.data.filter(isRecord) : [];
    expect(data.map((resource) => String(resource.id))).toEqual([seed.t4.id]);
    expect(isRecord(data[0].attributes) ? Object.keys(data[0].attributes).sort() : []).toEqual(['createdAt', 'status']);
    // The latest route itself is gone: `latest` is a record id that matches nothing (no display field).
    expectError(await call(request, tenantA, 'GET', `/api/${name()}/latest`), 404, 'NOT_FOUND');
  });
});
