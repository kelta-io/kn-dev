/**
 * P2.43 — time buckets on `_aggregate` (kn-dev spec specs/p2/43-chart-stat-date-range.md §2 A,
 * R1–R8, C1–C4; inventory row `core.query.aggregate`).
 *
 * Kelta Next suite. `timeBucket` buckets the first `groupBy` field (a DATE or DATETIME) by a
 * calendar unit in `timeZone`; both bounds on that field are required; the answer holds every
 * bucket of the range, ordered by bucket; `auto` picks the unit and the answer echoes it.
 *
 * Every describe takes `forSlice('p2/43')` (../support/slices.ts): tagged `@p2-43`, skipped until the
 * stack has built the slice. Written with the spec, before the slice is built.
 *
 * Fixture (this file's own): `<p>_events` (status STRING, amount INTEGER, happenedAt DATETIME,
 * occurredOn DATE), seeded one at a time:
 *   e1  open    5  2026-03-01T10:00:00Z  2026-03-01   (Sunday)
 *   e2  open    3  2026-03-01T23:30:00Z  2026-03-02   (00:30 on 2 March in Europe/Berlin)
 *   e3  closed  4  2026-03-03T12:00:00Z  2026-03-03
 *   e4  open    1  2026-03-29T00:30:00Z  2026-03-29   (01:30 CET, before Berlin's DST switch at 01:00Z)
 *
 * Environment: ../support/records.ts's; MEMBER_TOKEN for the member case; ALLOW_MUTATION=1 and the
 * platform operator for the week-start case, which sets tenant A's `calendar.week-start` and removes
 * the value after. Tenant A must have the defaults `query.aggregate.max-groups` (1000) and
 * `query.aggregate.auto-max-buckets` (100).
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
  tenantA,
  uniqueName,
  type ApiResult,
  type Client,
  type UserCollection,
} from '../support/records';
import { forSlice, sliceBuilt } from '../support/slices';
import { admin, ALLOW_MUTATION, need, ownTenantId, platform, removeTenantSettingValue, WAITS, writeTenantSettingValue } from '../support/tenancy';

interface Group {
  readonly key: Record<string, unknown>;
  readonly count: number;
  readonly sum?: Record<string, unknown>;
}

function attributesOf(result: ApiResult): Record<string, unknown> {
  const data = result.body.data;
  expect(isRecord(data), `data in ${show(result)}`).toBe(true);
  const attributes = (data as Record<string, unknown>).attributes;
  expect(isRecord(attributes), show(result)).toBe(true);
  return attributes as Record<string, unknown>;
}

function groupsOf(result: ApiResult): Group[] {
  const groups = attributesOf(result).groups;
  expect(Array.isArray(groups), show(result)).toBe(true);
  return (groups as unknown[]).filter(isRecord) as unknown as Group[];
}

/** A DATETIME bucket key as epoch milliseconds, so the instant's rendering (fraction digits) does not matter. */
function instant(value: unknown): number {
  expect(typeof value, `bucket key ${String(value)}`).toBe('string');
  const ms = Date.parse(String(value));
  expect(Number.isNaN(ms), `bucket key ${String(value)} is RFC 3339`).toBe(false);
  return ms;
}

/** `[bucket start ms, count]` per group, in answer order, for a DATETIME first field. */
function bucketCounts(result: ApiResult, field = 'happenedAt'): Array<[number, number]> {
  return groupsOf(result).map((group) => [instant(group.key[field]), group.count]);
}

const at = (iso: string) => Date.parse(iso);

test.describe('P2.43 aggregate time buckets', forSlice('p2/43'), () => {
  gateOnRecordSlices();

  let events: UserCollection | null = null;

  test.beforeAll(async ({ playwright }) => {
    test.setTimeout(180_000);
    const context = await playwright.request.newContext();
    try {
      events = await createNamedCollection(context, tenantA, uniqueName('acc_p243_events'), [
        { name: 'status', type: 'STRING' },
        { name: 'amount', type: 'INTEGER' },
        { name: 'happenedAt', type: 'DATETIME' },
        { name: 'occurredOn', type: 'DATE' },
      ], true, { canRead: true, canCreate: true });
      const rows: ReadonlyArray<Record<string, unknown>> = [
        { status: 'open', amount: 5, happenedAt: '2026-03-01T10:00:00Z', occurredOn: '2026-03-01' },
        { status: 'open', amount: 3, happenedAt: '2026-03-01T23:30:00Z', occurredOn: '2026-03-02' },
        { status: 'closed', amount: 4, happenedAt: '2026-03-03T12:00:00Z', occurredOn: '2026-03-03' },
        { status: 'open', amount: 1, happenedAt: '2026-03-29T00:30:00Z', occurredOn: '2026-03-29' },
      ];
      for (const attributes of rows) {
        await createRecord(context, tenantA, events.name, attributes);
      }
    } finally {
      await context.dispose();
    }
  });

  test.afterAll(async ({ playwright }) => {
    const context = await playwright.request.newContext();
    try {
      if (events !== null) await deleteCollection(context, tenantA, events);
    } finally {
      await context.dispose();
    }
  });

  function name(): string {
    if (events === null) throw new Error('fixture not created');
    return events.name;
  }

  /** `filter[happenedAt][gte]=<from>&filter[happenedAt][lt]=<to>`, percent-encoded. */
  function bounds(from: string, to: string, field = 'happenedAt'): string {
    return `filter[${field}][gte]=${encodeURIComponent(from)}&filter[${field}][lt]=${encodeURIComponent(to)}`;
  }

  async function aggregate(request: APIRequestContext, query: string, client: Client = tenantA): Promise<ApiResult> {
    const path = `/api/${name()}/_aggregate?${query}`;
    const reply = await call(request, client, 'GET', path);
    expect(reply.status, `${path}: ${show(reply)}`).toBe(200);
    return reply;
  }

  test('timeBucket groups a date-time field by day', async ({ request }) => {
    const reply = await aggregate(request, `groupBy=happenedAt&timeBucket=day&${bounds('2026-03-01T00:00:00Z', '2026-03-05T00:00:00Z')}`);
    // R4, R5: every bucket of the range, empty ones with count 0, ordered by bucket.
    expect(bucketCounts(reply)).toEqual([
      [at('2026-03-01T00:00:00Z'), 2],
      [at('2026-03-02T00:00:00Z'), 0],
      [at('2026-03-03T00:00:00Z'), 1],
      [at('2026-03-04T00:00:00Z'), 0],
    ]);
    expect(attributesOf(reply).timeBucket).toBe('day');
    expect(attributesOf(reply).timeZone).toBe('UTC');
    expect(attributesOf(reply).total).toBe(3);
  });

  test('buckets follow the time zone, DST included', async ({ request }) => {
    // Days in Europe/Berlin (CET, UTC+1): e2 at 23:30Z falls on 2 March there.
    const berlin = await aggregate(request,
      `groupBy=happenedAt&timeBucket=day&timeZone=Europe%2FBerlin&${bounds('2026-02-28T23:00:00Z', '2026-03-04T23:00:00Z')}`);
    expect(bucketCounts(berlin)).toEqual([
      [at('2026-02-28T23:00:00Z'), 1],
      [at('2026-03-01T23:00:00Z'), 1],
      [at('2026-03-02T23:00:00Z'), 1],
      [at('2026-03-03T23:00:00Z'), 0],
    ]);
    expect(attributesOf(berlin).timeZone).toBe('Europe/Berlin');
    // 29 March 2026 has 23 local hours in Berlin (clocks go forward at 01:00Z).
    const hours = await aggregate(request,
      `groupBy=happenedAt&timeBucket=hour&timeZone=Europe%2FBerlin&${bounds('2026-03-28T23:00:00Z', '2026-03-29T22:00:00Z')}`);
    const counts = bucketCounts(hours);
    expect(counts).toHaveLength(23);
    expect(counts[1]).toEqual([at('2026-03-29T00:00:00Z'), 1]);
    // The day after the switch starts at 22:00Z (CEST, UTC+2).
    const days = await aggregate(request,
      `groupBy=happenedAt&timeBucket=day&timeZone=Europe%2FBerlin&${bounds('2026-03-28T23:00:00Z', '2026-03-30T22:00:00Z')}`);
    expect(bucketCounts(days)).toEqual([[at('2026-03-28T23:00:00Z'), 1], [at('2026-03-29T22:00:00Z'), 0]]);
  });

  test('a DATE field ignores the zone', async ({ request }) => {
    const reply = await aggregate(request,
      `groupBy=occurredOn&timeBucket=day&timeZone=Europe%2FBerlin&${bounds('2026-03-01', '2026-03-04', 'occurredOn')}`);
    expect(groupsOf(reply).map((group) => [group.key.occurredOn, group.count])).toEqual([
      ['2026-03-01', 1],
      ['2026-03-02', 1],
      ['2026-03-03', 1],
    ]);
    expect(attributesOf(reply).timeZone).toBeNull();
  });

  test('empty buckets are filled, ordered by bucket', async ({ request }) => {
    const reply = await aggregate(request, `groupBy=happenedAt&timeBucket=day&sumOf=amount&${bounds('2026-03-01T00:00:00Z', '2026-03-04T00:00:00Z')}`);
    // An empty bucket's measures are null, never 0 (spec R5).
    expect(groupsOf(reply).map((group) => [instant(group.key.happenedAt), group.count, group.sum?.amount])).toEqual([
      [at('2026-03-01T00:00:00Z'), 2, 8],
      [at('2026-03-02T00:00:00Z'), 0, null],
      [at('2026-03-03T00:00:00Z'), 1, 4],
    ]);
  });

  test('other groupBy keys are filled per bucket', async ({ request }) => {
    const reply = await aggregate(request, `groupBy=happenedAt,status&timeBucket=day&${bounds('2026-03-01T00:00:00Z', '2026-03-04T00:00:00Z')}`);
    // Every bucket × every status in the answer, by bucket then status (collation C).
    expect(groupsOf(reply).map((group) => [instant(group.key.happenedAt), group.key.status, group.count])).toEqual([
      [at('2026-03-01T00:00:00Z'), 'closed', 0],
      [at('2026-03-01T00:00:00Z'), 'open', 2],
      [at('2026-03-02T00:00:00Z'), 'closed', 0],
      [at('2026-03-02T00:00:00Z'), 'open', 0],
      [at('2026-03-03T00:00:00Z'), 'closed', 1],
      [at('2026-03-03T00:00:00Z'), 'open', 0],
    ]);
  });

  test('auto picks the unit from the bounds and echoes it', async ({ request }) => {
    // Two years: 730 days and 105 weeks exceed 100 buckets; 24 months fit.
    const reply = await aggregate(request, `groupBy=happenedAt&timeBucket=auto&${bounds('2025-01-01T00:00:00Z', '2027-01-01T00:00:00Z')}`);
    expect(attributesOf(reply).timeBucket).toBe('month');
    const counts = bucketCounts(reply);
    expect(counts).toHaveLength(24);
    expect(counts.find(([start]) => start === at('2026-03-01T00:00:00Z'))).toEqual([at('2026-03-01T00:00:00Z'), 4]);
    // Four days: hours fit (96 ≤ 100).
    const short = await aggregate(request, `groupBy=happenedAt&timeBucket=auto&${bounds('2026-03-01T00:00:00Z', '2026-03-05T00:00:00Z')}`);
    expect(attributesOf(short).timeBucket).toBe('hour');
  });

  test('timeBucket needs a date field first', async ({ request }) => {
    const cases: ReadonlyArray<readonly [string, string]> = [
      [`groupBy=status&timeBucket=day&${bounds('2026-03-01T00:00:00Z', '2026-03-04T00:00:00Z')}`, 'timeBucket'],
      [`groupBy=status,happenedAt&timeBucket=day&${bounds('2026-03-01T00:00:00Z', '2026-03-04T00:00:00Z')}`, 'timeBucket'],
      [`groupBy=occurredOn&timeBucket=hour&${bounds('2026-03-01', '2026-03-04', 'occurredOn')}`, 'timeBucket'],
      [`groupBy=happenedAt&timeBucket=fortnight&${bounds('2026-03-01T00:00:00Z', '2026-03-04T00:00:00Z')}`, 'timeBucket'],
      [`timeBucket=day&${bounds('2026-03-01T00:00:00Z', '2026-03-04T00:00:00Z')}`, 'timeBucket'],
    ];
    for (const [query, parameter] of cases) {
      const reply = await call(request, tenantA, 'GET', `/api/${name()}/_aggregate?${query}`);
      const error = expectError(reply, 400, 'INVALID_QUERY');
      expect(error.source?.parameter, `${query}: ${show(reply)}`).toBe(parameter);
    }
  });

  test('timeBucket needs both bounds', async ({ request }) => {
    const from = `filter[happenedAt][gte]=${encodeURIComponent('2026-03-01T00:00:00Z')}`;
    const to = `filter[happenedAt][lt]=${encodeURIComponent('2026-03-04T00:00:00Z')}`;
    for (const query of ['groupBy=happenedAt&timeBucket=day', `groupBy=happenedAt&timeBucket=day&${from}`, `groupBy=happenedAt&timeBucket=day&${to}`]) {
      const reply = await call(request, tenantA, 'GET', `/api/${name()}/_aggregate?${query}`);
      const error = expectError(reply, 400, 'INVALID_QUERY');
      expect(error.source?.parameter, `${query}: ${show(reply)}`).toBe('timeBucket');
    }
    // `gt` and `lte` are bounds too.
    const other = `filter[happenedAt][gt]=${encodeURIComponent('2026-03-01T00:00:00Z')}&filter[happenedAt][lte]=${encodeURIComponent('2026-03-03T23:59:59Z')}`;
    expect(bucketCounts(await aggregate(request, `groupBy=happenedAt&timeBucket=day&${other}`)).map(([, count]) => count)).toEqual([2, 0, 1]);
  });

  test('an unknown zone is refused', async ({ request }) => {
    const range = bounds('2026-03-01T00:00:00Z', '2026-03-04T00:00:00Z');
    for (const query of [`groupBy=happenedAt&timeBucket=day&timeZone=Mars%2FOlympus&${range}`, `groupBy=happenedAt&timeZone=UTC&${range}`]) {
      const reply = await call(request, tenantA, 'GET', `/api/${name()}/_aggregate?${query}`);
      const error = expectError(reply, 400, 'INVALID_QUERY');
      expect(error.source?.parameter, `${query}: ${show(reply)}`).toBe('timeZone');
    }
  });

  test('too many buckets is AGGREGATE_TOO_LARGE', async ({ request }) => {
    // A year of minutes is 525,600 buckets, far past max-groups (1000); refused before any read.
    const reply = await call(request, tenantA, 'GET',
      `/api/${name()}/_aggregate?groupBy=happenedAt&timeBucket=minute&${bounds('2026-01-01T00:00:00Z', '2027-01-01T00:00:00Z')}`);
    const error = expectError(reply, 400, 'AGGREGATE_TOO_LARGE');
    expect(error.source?.parameter).toBe('timeBucket');
    // 600 days × 2 statuses = 1200 filled groups: past the cap too.
    const filled = await call(request, tenantA, 'GET',
      `/api/${name()}/_aggregate?groupBy=happenedAt,status&timeBucket=day&${bounds('2025-06-01T00:00:00Z', '2027-01-22T00:00:00Z')}`);
    expect(expectError(filled, 400, 'AGGREGATE_TOO_LARGE').source?.parameter).toBe('timeBucket');
  });

  test('the canonical request holds the bucket and the zone', async ({ request }) => {
    const range = bounds('2026-03-01T00:00:00Z', '2026-03-04T00:00:00Z');
    const one = await aggregate(request, `groupBy=happenedAt&timeBucket=day&timeZone=UTC&${range}`);
    const data = one.body.data as Record<string, unknown>;
    const self = isRecord(data.links) ? String(data.links.self) : '';
    expect(self).toContain('timeBucket=day');
    expect(self).toContain('timeZone=UTC');
    const other = await aggregate(request, `groupBy=happenedAt&timeBucket=day&timeZone=Europe%2FBerlin&${range}`);
    expect((other.body.data as Record<string, unknown>).id).not.toBe(data.id);
  });

  test('a member reads as on the list', async ({ request }) => {
    if (sliceBuilt('p2/14')) expect(memberA, 'selected P2 fixture requires MEMBER_TOKEN').not.toBeNull();
    else test.skip(memberA === null, WAITS.member);
    const member = memberA as Client;
    const transport = (client: Client): FixtureCall => (method, path, body) =>
      call(request, client, method, path, body === undefined ? {} : { body });
    const grant = await grantOwnedRecordAccess(transport(tenantA), eventually, sliceBuilt('p2/14'), events!,
      { canRead: true }, transport(member));
    try {
      const query = `groupBy=happenedAt&timeBucket=day&${bounds('2026-03-01T00:00:00Z', '2026-03-04T00:00:00Z')}`;
      expect(bucketCounts(await aggregate(request, query, member))).toEqual(bucketCounts(await aggregate(request, query)));
      expectError(await call(request, member, 'GET', `/api/users/_aggregate?groupBy=createdAt&timeBucket=day&${bounds('2026-03-01T00:00:00Z', '2026-03-04T00:00:00Z', 'createdAt')}`), 403, 'FORBIDDEN');
    } finally {
      if (grant !== undefined) await releaseOwnedRecordAccess(transport(tenantA), eventually, grant);
    }
  });

  test('week buckets start on calendar.week-start', async ({ request }) => {
    const range = bounds('2026-02-23T00:00:00Z', '2026-03-09T00:00:00Z');
    // Default 1: ISO weeks from Monday 23 February; e1 and e2 are on Sunday 1 March (UTC).
    expect(bucketCounts(await aggregate(request, `groupBy=happenedAt&timeBucket=week&${range}`))).toEqual([
      [at('2026-02-23T00:00:00Z'), 2],
      [at('2026-03-02T00:00:00Z'), 1],
    ]);
    test.skip(!ALLOW_MUTATION, WAITS.mutation);
    const setting = 'calendar.week-start';
    const operator = need(platform, WAITS.platform);
    const tenantId = await ownTenantId(request, admin);
    const set = await writeTenantSettingValue(request, operator, tenantId, setting, 7);
    expect([200, 201], JSON.stringify(set.body)).toContain(set.status);
    try {
      const path = `/api/${name()}/_aggregate?groupBy=happenedAt&timeBucket=week&${range}`;
      await eventually(`${setting} = 7 is served`, async () => groupsOf(await call(request, tenantA, 'GET', path)).length === 3);
      // Sunday weeks: 22 February, 1 March (all three rows), 8 March.
      expect(bucketCounts(await aggregate(request, `groupBy=happenedAt&timeBucket=week&${range}`))).toEqual([
        [at('2026-02-22T00:00:00Z'), 0],
        [at('2026-03-01T00:00:00Z'), 3],
        [at('2026-03-08T00:00:00Z'), 0],
      ]);
    } finally {
      await removeTenantSettingValue(request, operator, tenantId, setting);
    }
  });
});
