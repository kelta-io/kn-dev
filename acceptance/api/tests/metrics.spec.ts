/**
 * P8.09 — metrics: named measures read by name (kn-dev spec specs/p8/09-metrics.md §6; inventory
 * row `core.query.metrics`).
 *
 * Kelta Next suite, written from the spec before the slice is built. Metrics are config rows of the
 * system collection `metrics` (`POST /api/metrics`, JSON:API, as the admin); members read only
 * `GET /api/metric-definitions` and its `/{name}`, `/{name}/results` and `/{name}/drivers`. Where the
 * spec leaves an answer's shape open, a case asserts only what the spec states.
 *
 * Every describe takes `forSlice('p8/09')` (../support/slices.ts): tagged `@p8-09`, skipped until the
 * stack has built the slice. The cases of R1 and R12 that need kn-mcp (`list_records` on `metrics`,
 * the delegated token's meet, R7's delegated caller) are in
 * acceptance/platform-modules/tests/mcp-operations.spec.ts; R5's plan case is in
 * acceptance/platform-modules/tests/mcp-config.spec.ts.
 *
 * Fixture (this file's own, prefix `<p>`):
 *   `<p>_teams`   name (display field)              A "Platform", B "Apps"           member reads
 *   `<p>_regions` name (display field)              N "North"                        member: no grant
 *   `<p>_squads`  name (display field), owner-scoped (createdBy, ALL), rows by the admin; member reads
 *   `<p>_sites`   label (display field, HIDDEN from the member's profile) S "Main"   member reads
 *   `<p>_tickets` title STRING, status PICKLIST (open "Open", closed "Closed"), priority STRING,
 *                 points INTEGER, secret INTEGER (HIDDEN from the member), sealed STRING (encrypted),
 *                 doubled FORMULA (points * 2), urgent BOOLEAN, happenedAt DATETIME, and the LOOKUPs
 *                 team, region, squad, site; member reads. Seeded one at a time:
 *     k1  2026-03-02T10Z  open    high  5  urgent true   team A  region N  squad Q  site S
 *     k2  2026-03-03T10Z  open    low   3  urgent false  team A
 *     k3  2026-03-04T10Z  closed  high  4  urgent true   team B
 *     k4  2026-02-23T10Z  open    high  2  urgent false  team B
 *     k5  2026-02-24T10Z  closed  low   1  urgent null   no team
 *     k6  2025-03-02T10Z  closed  high  1
 *     k7  2025-03-03T10Z  closed  low   1
 *     r1  now − 1 h       open    low   1  urgent false  team A
 *   `<p>_private` stage STRING; member: no grant.
 *   `<p>_owned`   stage STRING, owner-scoped (createdBy, ALL); two rows by the admin, one by the member.
 * The week WEEK = [2026-03-01, 2026-03-08) holds k1–k3; its previous range [2026-02-22, 2026-03-01)
 * holds k4 and k5.
 *
 * Environment: ../support/records.ts's; MEMBER_TOKEN (a Standard User) for the member cases;
 * ALLOW_MUTATION=1 and the platform operator (PLATFORM_TOKEN) for the cases that lower a
 * `platform`-exposure limit of tenant A and remove the value after (`query.metrics.max-dimensions`,
 * `query.metrics.drivers-top`, `query.aggregate.max-groups`), and for the locale case, which adds a
 * `ui-messages` row and sets the member's `users.locale`, and restores both.
 */
import { expect, test, type APIRequestContext } from '@playwright/test';
import { grantOwnedRecordAccess, releaseOwnedRecordAccess, type FixtureCall } from '../../support/owned-record-access';
import { eventually } from '../support/collections';
import {
  call,
  createNamedCollection,
  createRecord,
  deleteCollection,
  errorsOf,
  expectError,
  gateOnRecordSlices,
  isRecord,
  memberA,
  resourceOf,
  resourcesOf,
  setDisplayField,
  show,
  targetOf,
  tenantA,
  uniqueName,
  type ApiError,
  type ApiResult,
  type Client,
  type Resource,
  type UserCollection,
} from '../support/records';
import { registerRunSecret } from '../support/run-secrets';
import { forSlice, sliceBuilt } from '../support/slices';
import {
  admin,
  ALLOW_MUTATION,
  identityOf,
  need,
  ownTenantId,
  platform,
  removeTenantSettingValue,
  WAITS,
  writeTenantSettingValue,
} from '../support/tenancy';

type Json = Record<string, unknown>;

const OPTIONS = [{ value: 'open', label: 'Open', active: true }, { value: 'closed', label: 'Closed', active: true }];
const WEEK = { rangeFrom: '2026-03-01T00:00:00Z', rangeTo: '2026-03-08T00:00:00Z' };
const DAY_MS = 86_400_000;
/** The edge's `api` header profile (spec p1/10, Security headers) replaces the upstream's value. */
const NOT_STORED = 'no-store';

// ---------------------------------------------------------------------------------------------
// Answers
// ---------------------------------------------------------------------------------------------

function dataOf(result: ApiResult): Json {
  const data = result.body.data;
  expect(isRecord(data), `data in ${show(result)}`).toBe(true);
  return data as Json;
}

function attributesOf(result: ApiResult): Json {
  const attributes = dataOf(result).attributes;
  expect(isRecord(attributes), show(result)).toBe(true);
  return attributes as Json;
}

/** A result's `total` (R13): `{value, previous?, delta?, deltaRatio?}`. */
function totalOf(result: ApiResult): Json {
  const total = attributesOf(result).total;
  expect(isRecord(total), `total in ${show(result)}`).toBe(true);
  return total as Json;
}

/** A result's `groups` (R13): `{key, label, value, previous?, delta?, deltaRatio?}` each. */
function groupsOf(result: ApiResult): Json[] {
  const groups = attributesOf(result).groups;
  expect(Array.isArray(groups), `groups in ${show(result)}`).toBe(true);
  return (groups as unknown[]).filter(isRecord);
}

function keyOf(group: Json, field: string): unknown {
  return isRecord(group.key) ? group.key[field] : undefined;
}

function labelOf(group: Json, field: string): unknown {
  return isRecord(group.label) ? group.label[field] : undefined;
}

/** The group whose `key[field]` is `value`; fails when absent. */
function groupWith(result: ApiResult, field: string, value: unknown): Json {
  const group = groupsOf(result).find((entry) => keyOf(entry, field) === value);
  expect(group, `a group with ${field} = ${String(value)} in ${show(result)}`).toBeDefined();
  return group as Json;
}

/** An instant as epoch milliseconds, so its rendering (fraction digits, offset) does not matter. */
function instant(value: unknown): number {
  expect(typeof value, `instant ${String(value)}`).toBe('string');
  const ms = Date.parse(String(value));
  expect(Number.isNaN(ms), `${String(value)} is RFC 3339`).toBe(false);
  return ms;
}

/** A decimal string or null (R13). */
function decimal(value: unknown): number | null {
  if (value === null) return null;
  expect(typeof value, `a decimal string, got ${JSON.stringify(value)}`).toBe('string');
  expect(String(value)).toMatch(/^-?[0-9]+(\.[0-9]+)?$/);
  return Number(value);
}

function errorWith(result: ApiResult, code: string): ApiError {
  const match = errorsOf(result).find((error) => error.code === code);
  expect(match, `${code} in ${show(result)}`).toBeDefined();
  return match as ApiError;
}

/** `422 METRIC_INVALID` with one error whose `source.pointer` starts with `/data/attributes/<member>`. */
function expectInvalid(result: ApiResult, member: string): void {
  expect(result.status, show(result)).toBe(422);
  const pointers = errorsOf(result).filter((error) => error.code === 'METRIC_INVALID').map((error) => error.source?.pointer ?? '');
  expect(pointers.length, `METRIC_INVALID in ${show(result)}`).toBeGreaterThan(0);
  expect(pointers.some((pointer) => pointer.startsWith(`/data/attributes/${member}`)), `a pointer into ${member}: ${show(result)}`).toBe(true);
}

/** `400 INVALID_QUERY` with `source.parameter` among `parameters`. */
function expectInvalidQuery(result: ApiResult, ...parameters: string[]): ApiError {
  const error = expectError(result, 400, 'INVALID_QUERY');
  expect(parameters, `source.parameter of ${show(result)}`).toContain(error.source?.parameter);
  return error;
}

function query(parameters: Record<string, string>): string {
  return Object.entries(parameters).map(([name, value]) => `${name}=${encodeURIComponent(value)}`).join('&');
}

// ---------------------------------------------------------------------------------------------
// The suite
// ---------------------------------------------------------------------------------------------

test.describe('P8.09 metrics', forSlice('p8/09'), () => {
  gateOnRecordSlices();

  const prefix = uniqueName('acc_p809');
  const made: UserCollection[] = [];
  const grants: string[] = [];
  const fieldGrants: string[] = [];
  /** Metric row ids by name, deleted before the collections. */
  const metrics = new Map<string, string>();
  const views: string[] = [];
  const users: string[] = [];
  const seed: Record<string, Resource> = {};
  let tickets: UserCollection | null = null;
  let privateRows: UserCollection | null = null;
  let owned: UserCollection | null = null;

  const transport = (request: APIRequestContext, client: Client): FixtureCall => (method, path, body) =>
    call(request, client, method, path, body === undefined ? {} : { body });

  async function collection(request: APIRequestContext, suffix: string, fields: Parameters<typeof createNamedCollection>[3]): Promise<UserCollection> {
    const created = await createNamedCollection(request, tenantA, `${prefix}_${suffix}`, fields, true, { canRead: true, canCreate: true });
    made.push(created);
    return created;
  }

  async function ownerScoped(request: APIRequestContext, target: UserCollection): Promise<void> {
    const patched = await call(request, tenantA, 'PATCH', `/api/collections/${target.id}`, {
      body: { data: { type: 'collections', id: target.id, attributes: { ownerField: 'createdBy', ownerScope: 'ALL', ownerScopeReads: true } } },
    });
    expect(patched.status, show(patched)).toBe(200);
  }

  async function grantMember(request: APIRequestContext, target: UserCollection, access: { canRead: boolean; canCreate?: boolean }): Promise<void> {
    const member = memberA as Client;
    const grant = await grantOwnedRecordAccess(transport(request, tenantA), eventually, sliceBuilt('p2/14'), target, access, transport(request, member));
    if (grant !== undefined) grants.push(grant);
  }

  async function hideFromMember(request: APIRequestContext, profile: string, fieldId: string): Promise<void> {
    const created = await call(request, tenantA, 'POST', '/api/profile-field-permissions', {
      body: { data: { type: 'profile-field-permissions', attributes: { visibility: 'HIDDEN' }, relationships: {
        profileId: { data: { type: 'profiles', id: profile } },
        fieldId: { data: { type: 'fields', id: fieldId } },
      } } },
    });
    expect(created.status, show(created)).toBe(201);
    fieldGrants.push(resourceOf(created).id);
  }

  test.beforeAll(async ({ playwright }) => {
    test.setTimeout(600_000);
    const request = await playwright.request.newContext();
    try {
      const teams = await collection(request, 'teams', [{ name: 'name', type: 'STRING' }]);
      const regions = await collection(request, 'regions', [{ name: 'name', type: 'STRING' }]);
      const squads = await collection(request, 'squads', [{ name: 'name', type: 'STRING' }]);
      const sites = await collection(request, 'sites', [{ name: 'label', type: 'STRING' }]);
      for (const [target, field] of [[teams, 'name'], [regions, 'name'], [squads, 'name'], [sites, 'label']] as const) {
        await setDisplayField(request, tenantA, target, field);
      }
      await ownerScoped(request, squads);
      tickets = await collection(request, 'tickets', [
        { name: 'title', type: 'STRING' },
        { name: 'status', type: 'PICKLIST', picklist: { values: OPTIONS } },
        { name: 'priority', type: 'STRING' },
        { name: 'points', type: 'INTEGER' },
        { name: 'secret', type: 'INTEGER' },
        { name: 'sealed', type: 'STRING', encrypted: true },
        { name: 'doubled', type: 'FORMULA', formula: { expression: 'points * 2', returnType: 'NUMBER' } },
        { name: 'urgent', type: 'BOOLEAN' },
        { name: 'happenedAt', type: 'DATETIME' },
        { name: 'team', type: 'LOOKUP', relationshipName: 'Team', relationships: targetOf(teams.id) },
        { name: 'region', type: 'LOOKUP', relationshipName: 'Region', relationships: targetOf(regions.id) },
        { name: 'squad', type: 'LOOKUP', relationshipName: 'Squad', relationships: targetOf(squads.id) },
        { name: 'site', type: 'LOOKUP', relationshipName: 'Site', relationships: targetOf(sites.id) },
      ]);
      privateRows = await collection(request, 'private', [{ name: 'stage', type: 'STRING' }]);
      owned = await collection(request, 'owned', [{ name: 'stage', type: 'STRING' }]);
      await ownerScoped(request, owned);

      seed.teamA = await createRecord(request, tenantA, teams.name, { name: 'Platform' });
      seed.teamB = await createRecord(request, tenantA, teams.name, { name: 'Apps' });
      seed.region = await createRecord(request, tenantA, regions.name, { name: 'North' });
      seed.squad = await createRecord(request, tenantA, squads.name, { name: 'Squad Q' });
      seed.site = await createRecord(request, tenantA, sites.name, { label: 'Main site' });
      const to = (target: UserCollection, label: string) => ({ data: { type: target.name, id: seed[label].id } });
      const rows: ReadonlyArray<readonly [string, Json, Json | undefined]> = [
        ['k1', { title: 'k1', status: 'open', priority: 'high', points: 5, secret: 1, urgent: true, happenedAt: '2026-03-02T10:00:00Z' },
          { team: to(teams, 'teamA'), region: to(regions, 'region'), squad: to(squads, 'squad'), site: to(sites, 'site') }],
        ['k2', { title: 'k2', status: 'open', priority: 'low', points: 3, urgent: false, happenedAt: '2026-03-03T10:00:00Z' }, { team: to(teams, 'teamA') }],
        ['k3', { title: 'k3', status: 'closed', priority: 'high', points: 4, urgent: true, happenedAt: '2026-03-04T10:00:00Z' }, { team: to(teams, 'teamB') }],
        ['k4', { title: 'k4', status: 'open', priority: 'high', points: 2, urgent: false, happenedAt: '2026-02-23T10:00:00Z' }, { team: to(teams, 'teamB') }],
        ['k5', { title: 'k5', status: 'closed', priority: 'low', points: 1, happenedAt: '2026-02-24T10:00:00Z' }, undefined],
        ['k6', { title: 'k6', status: 'closed', priority: 'high', points: 1, happenedAt: '2025-03-02T10:00:00Z' }, undefined],
        ['k7', { title: 'k7', status: 'closed', priority: 'low', points: 1, happenedAt: '2025-03-03T10:00:00Z' }, undefined],
        ['r1', { title: 'r1', status: 'open', priority: 'low', points: 1, urgent: false, happenedAt: new Date(Date.now() - 3_600_000).toISOString() },
          { team: to(teams, 'teamA') }],
      ];
      for (const [label, attributes, relationships] of rows) {
        seed[label] = await createRecord(request, tenantA, tickets.name, attributes, relationships);
      }
      await createRecord(request, tenantA, privateRows.name, { stage: 'one' });
      await createRecord(request, tenantA, owned.name, { stage: 'admin-one' });
      await createRecord(request, tenantA, owned.name, { stage: 'admin-two' });

      if (memberA !== null) {
        for (const target of [teams, squads, sites, tickets]) await grantMember(request, target, { canRead: true });
        await grantMember(request, owned, { canRead: true, canCreate: true });
        await createRecord(request, memberA, owned.name, { stage: 'member-one' });
        const profile = (await identityOf(request, memberA)).profileId;
        expect(profile, 'the member has a profile').not.toBeNull();
        await hideFromMember(request, profile as string, tickets.fieldIds.secret);
        await hideFromMember(request, profile as string, sites.fieldIds.label);
      }
    } finally {
      await request.dispose();
    }
  });

  test.afterAll(async ({ playwright }) => {
    const request = await playwright.request.newContext();
    try {
      for (const id of views) await call(request, tenantA, 'DELETE', `/api/ui-views/${id}`);
      for (const id of metrics.values()) await call(request, tenantA, 'DELETE', `/api/metrics/${id}`);
      for (const id of fieldGrants) await call(request, tenantA, 'DELETE', `/api/profile-field-permissions/${id}`);
      for (const grant of grants.reverse()) await releaseOwnedRecordAccess(transport(request, tenantA), eventually, grant);
      for (const id of users) {
        await call(request, tenantA, 'PATCH', `/api/users/${id}`, { body: { data: { type: 'users', id, attributes: { status: 'INACTIVE' } } } });
      }
      for (const target of made.reverse()) await deleteCollection(request, tenantA, target);
    } finally {
      await request.dispose();
    }
  });

  function ticketsName(): string {
    if (tickets === null) throw new Error('fixture not created');
    return tickets.name;
  }

  function member(): Client {
    if (sliceBuilt('p2/14')) expect(memberA, 'the P2 fixture requires MEMBER_TOKEN').not.toBeNull();
    else test.skip(memberA === null, WAITS.member);
    return memberA as Client;
  }

  /** `POST /api/metrics` as the admin; returns the reply, asserting nothing. */
  function postMetric(request: APIRequestContext, attributes: Json): Promise<ApiResult> {
    return call(request, tenantA, 'POST', '/api/metrics', { body: { data: { type: 'metrics', attributes } } });
  }

  /**
   * A valid metric over `<p>_tickets` (a count over `happenedAt`, dimensions status, priority, team,
   * urgent, region, squad and site), with `overrides`; returns its name once it is created.
   */
  async function metric(request: APIRequestContext, overrides: Json = {}): Promise<string> {
    const name = `${prefix}_m${metrics.size}`.replace(/_/g, '-');
    const created = await postMetric(request, {
      name,
      displayName: `Acc metric ${metrics.size}`,
      collection: ticketsName(),
      measure: { kind: 'count' },
      timeField: 'happenedAt',
      dimensions: ['status', 'priority', 'team', 'urgent', 'region', 'squad', 'site'].map((field) => ({ field })),
      ...overrides,
    });
    expect(created.status, `create metric ${name}: ${show(created)}`).toBe(201);
    metrics.set(name, resourceOf(created).id);
    return name;
  }

  function results(request: APIRequestContext, name: string, parameters: Record<string, string> = {}, client: Client = tenantA): Promise<ApiResult> {
    const q = query(parameters);
    return call(request, client, 'GET', `/api/metric-definitions/${name}/results${q === '' ? '' : `?${q}`}`);
  }

  async function ok(request: APIRequestContext, name: string, parameters: Record<string, string> = {}, client: Client = tenantA): Promise<ApiResult> {
    const reply = await results(request, name, parameters, client);
    expect(reply.status, `${name} ${JSON.stringify(parameters)}: ${show(reply)}`).toBe(200);
    return reply;
  }

  /** The names `GET /api/metric-definitions?filter[q]=<q>` lists to `client`. */
  async function listed(request: APIRequestContext, q: string, client: Client = tenantA): Promise<string[]> {
    const reply = await call(request, client, 'GET', `/api/metric-definitions?${query({ 'filter[q]': q, 'page[size]': '200' })}`);
    expect(reply.status, show(reply)).toBe(200);
    return resourcesOf(reply).map((resource) => resource.id);
  }

  /** Lowers a `platform`-exposure limit of tenant A for `body`, then removes the value. */
  async function withLimit(request: APIRequestContext, key: string, value: number, settled: () => Promise<boolean>, body: () => Promise<void>): Promise<void> {
    test.skip(!ALLOW_MUTATION, WAITS.mutation);
    const operator = need(platform, WAITS.platform);
    const tenantId = await ownTenantId(request, admin);
    const set = await writeTenantSettingValue(request, operator, tenantId, key, value);
    expect([200, 201], JSON.stringify(set.body)).toContain(set.status);
    try {
      await eventually(`${key} = ${value} is served`, settled);
      await body();
    } finally {
      await removeTenantSettingValue(request, operator, tenantId, key);
    }
  }

  // -------------------------------------------------------------------------------------------
  // The config type (R1, R1a)
  // -------------------------------------------------------------------------------------------

  test('metrics is a config type with its schema', async ({ request }) => {
    const type = await call(request, tenantA, 'GET', '/api/admin/config/types/metrics');
    expect(type.status, show(type)).toBe(200);
    const attributes = attributesOf(type);
    expect(attributes.name).toBe('metrics');
    const schema = attributes.schema;
    expect(isRecord(schema), show(type)).toBe(true);
    const properties = isRecord((schema as Json).properties) ? ((schema as Json).properties as Json) : {};
    for (const field of ['name', 'displayName', 'description', 'synonyms', 'collection', 'measure', 'filter', 'timeField',
      'dimensions', 'format', 'goodDirection', 'defaultRange', 'active']) {
      expect(Object.keys(properties), field).toContain(field);
    }
    const listed = await call(request, tenantA, 'GET', '/api/admin/config/types');
    expect(resourcesOf(listed).map((resource) => resource.id)).toContain('metrics');
  });

  test("a member's GET /api/metrics is 403", async ({ request }) => {
    const reader = member();
    await metric(request);
    expectError(await call(request, reader, 'GET', '/api/metrics'), 403, 'FORBIDDEN');
    const id = [...metrics.values()][0];
    expect((await call(request, reader, 'GET', `/api/metrics/${id}`)).status).toBe(403);
    // The admin reads the rows whole.
    expect((await call(request, tenantA, 'GET', `/api/metrics/${id}`)).status).toBe(200);
  });

  test('creating a user collection named like a system collection is refused', async ({ request }) => {
    const refused = await call(request, tenantA, 'POST', '/api/collections', {
      body: { data: { type: 'collections', attributes: { name: 'metrics', displayName: 'Metrics' } } },
    });
    expect(refused.status, show(refused)).toBe(400);
    const error = errorWith(refused, 'RESERVED_COLLECTION_NAME');
    expect(error.source?.pointer).toBe('/data/attributes/name');
  });

  // -------------------------------------------------------------------------------------------
  // The write check (R2–R5)
  // -------------------------------------------------------------------------------------------

  function invalid(overrides: Json): Json {
    return {
      name: `${prefix}-bad-${Math.random().toString(36).slice(2, 8)}`.replace(/_/g, '-'),
      displayName: 'Acc invalid metric',
      collection: ticketsName(),
      measure: { kind: 'count' },
      timeField: 'happenedAt',
      dimensions: [],
      ...overrides,
    };
  }

  test('sum of a text field is METRIC_INVALID', async ({ request }) => {
    expectInvalid(await postMetric(request, invalid({ measure: { kind: 'sum', field: 'title' } })), 'measure');
  });

  test('a nested ratio is METRIC_INVALID', async ({ request }) => {
    const nested = { kind: 'ratio', numerator: { kind: 'count' }, denominator: { kind: 'count' } };
    expectInvalid(await postMetric(request, invalid({ measure: { kind: 'ratio', numerator: nested, denominator: { kind: 'count' } } })), 'measure');
  });

  test('a formula field is METRIC_INVALID', async ({ request }) => {
    expectInvalid(await postMetric(request, invalid({ measure: { kind: 'sum', field: 'doubled' } })), 'measure');
    expectInvalid(await postMetric(request, invalid({ dimensions: [{ field: 'doubled' }] })), 'dimensions');
  });

  test('min of a date is allowed', async ({ request }) => {
    const name = await metric(request, { measure: { kind: 'min', field: 'happenedAt' }, dimensions: [] });
    expect((await ok(request, name, WEEK)).status).toBe(200);
  });

  test('a dimension that does not admit eq is METRIC_INVALID', async ({ request }) => {
    // An encrypted field cannot be filtered (spec p2/21), so it admits no `eq`.
    expectInvalid(await postMetric(request, invalid({ dimensions: [{ field: 'sealed' }] })), 'dimensions');
  });

  test('more than max-dimensions is METRIC_INVALID', async ({ request }) => {
    const two = [{ field: 'status' }, { field: 'priority' }];
    // The probe's metric is deleted at once when the old limit still admits it.
    const probe = async (): Promise<boolean> => {
      const reply = await postMetric(request, invalid({ dimensions: two }));
      if (reply.status === 201) await call(request, tenantA, 'DELETE', `/api/metrics/${resourceOf(reply).id}`);
      return reply.status === 422;
    };
    await withLimit(request, 'query.metrics.max-dimensions', 1, probe,
      async () => {
        expectInvalid(await postMetric(request, invalid({ dimensions: two })), 'dimensions');
        // One fits.
        await metric(request, { dimensions: [{ field: 'status' }] });
      });
  });

  test("a ratio's default format is percent", async ({ request }) => {
    const name = await metric(request, {
      measure: { kind: 'ratio', numerator: { kind: 'count', filter: { status: { eq: 'closed' } } }, denominator: { kind: 'count' } },
      dimensions: [],
    });
    const read = await call(request, tenantA, 'GET', `/api/metric-definitions/${name}`);
    expect(read.status, show(read)).toBe(200);
    expect(isRecord(attributesOf(read).format) ? (attributesOf(read).format as Json).kind : undefined).toBe('percent');
    // Any other measure defaults to a number.
    const plain = await call(request, tenantA, 'GET', `/api/metric-definitions/${await metric(request, { dimensions: [] })}`);
    expect(isRecord(attributesOf(plain).format) ? (attributesOf(plain).format as Json).kind : undefined).toBe('number');
  });

  test('a format with style is METRIC_INVALID', async ({ request }) => {
    expectInvalid(await postMetric(request, invalid({ format: { kind: 'number', style: 'currency' } })), 'format');
  });

  test('a binding in the filter is METRIC_INVALID', async ({ request }) => {
    expectInvalid(await postMetric(request, invalid({ filter: { status: { eq: { $state: 'picked' } } } })), 'filter');
    expectInvalid(await postMetric(request, invalid({ filter: { createdBy: { eq: '$me' } } })), 'filter');
  });

  test('a query filter narrows and cannot widen', async ({ request }) => {
    const name = await metric(request, { filter: { status: { eq: 'open' } } });
    // WEEK: k1 and k2 are open.
    expect(decimal(totalOf(await ok(request, name, WEEK)).value)).toBe(2);
    expect(decimal(totalOf(await ok(request, name, { ...WEEK, 'filter[priority][eq]': 'high' })).value)).toBe(1);
    // A query filter on the metric's own field cannot reach past the metric's filter.
    expect(decimal(totalOf(await ok(request, name, { ...WEEK, 'filter[status][eq]': 'closed' })).value)).toBe(0);
  });

  test('an unknown preset is METRIC_INVALID', async ({ request }) => {
    expectInvalid(await postMetric(request, invalid({ defaultRange: 'fortnight' })), 'defaultRange');
  });

  // -------------------------------------------------------------------------------------------
  // The graph (R6)
  // -------------------------------------------------------------------------------------------

  /** A collection of its own with numeric fields `num` and `den`, and a metric over it from `measure`. */
  async function scratchMetric(request: APIRequestContext, suffix: string, measure: Json): Promise<{ target: UserCollection; name: string }> {
    const target = await collection(request, suffix, [{ name: 'num', type: 'INTEGER' }, { name: 'den', type: 'INTEGER' }]);
    const name = `${prefix}-${suffix}`.replace(/_/g, '-');
    const created = await postMetric(request, { name, displayName: `Acc ${suffix}`, collection: target.name, measure, dimensions: [] });
    expect(created.status, show(created)).toBe(201);
    metrics.set(name, resourceOf(created).id);
    return { target, name };
  }

  async function expectFieldInUse(request: APIRequestContext, target: UserCollection, field: string, metricName: string): Promise<void> {
    const refused = await call(request, tenantA, 'DELETE', `/api/fields/${target.fieldIds[field]}?confirmDestructive=true`);
    const error = expectError(refused, 409, 'IN_USE');
    expect(error.meta?.dependants, show(refused)).toEqual(expect.arrayContaining([expect.objectContaining({ type: 'metrics', key: metricName })]));
    expect((await call(request, tenantA, 'GET', `/api/fields/${target.fieldIds[field]}`)).status).toBe(200);
  }

  test('deleting a field a metric uses is refused with the metric named', async ({ request }) => {
    const { target, name } = await scratchMetric(request, 'graph_sum', { kind: 'sum', field: 'num' });
    await expectFieldInUse(request, target, 'num', name);
  });

  test('deleting a field a ratio side names is refused', async ({ request }) => {
    const { target, name } = await scratchMetric(request, 'graph_ratio', {
      kind: 'ratio', numerator: { kind: 'sum', field: 'num' }, denominator: { kind: 'sum', field: 'den' },
    });
    await expectFieldInUse(request, target, 'den', name);
  });

  // -------------------------------------------------------------------------------------------
  // Reading metrics (R7, R8)
  // -------------------------------------------------------------------------------------------

  test('a member lists only metrics on readable collections', async ({ request }) => {
    const reader = member();
    const readable = await metric(request, { dimensions: [{ field: 'status' }] });
    const hidden = `${prefix}-private`.replace(/_/g, '-');
    const created = await postMetric(request, { name: hidden, displayName: 'Acc private metric', collection: privateRows?.name, measure: { kind: 'count' }, dimensions: [] });
    expect(created.status, show(created)).toBe(201);
    metrics.set(hidden, resourceOf(created).id);
    const q = prefix.replace(/_/g, '-');
    expect(await listed(request, q)).toEqual(expect.arrayContaining([readable, hidden]));
    const theirs = await listed(request, q, reader);
    expect(theirs).toContain(readable);
    expect(theirs).not.toContain(hidden);
    expectError(await call(request, reader, 'GET', `/api/metric-definitions/${hidden}`), 404, 'METRIC_NOT_FOUND');
  });

  test('a metric over a hidden field is not listed', async ({ request }) => {
    const reader = member();
    const overSecret = await metric(request, { measure: { kind: 'sum', field: 'secret' }, dimensions: [] });
    const filteredOnSecret = await metric(request, { filter: { secret: { eq: 1 } }, dimensions: [] });
    const q = prefix.replace(/_/g, '-');
    expect(await listed(request, q)).toEqual(expect.arrayContaining([overSecret, filteredOnSecret]));
    const theirs = await listed(request, q, reader);
    expect(theirs).not.toContain(overSecret);
    expect(theirs).not.toContain(filteredOnSecret);
    expectError(await call(request, reader, 'GET', `/api/metric-definitions/${overSecret}`), 404, 'METRIC_NOT_FOUND');
  });

  test('filter[q] matches synonyms', async ({ request }) => {
    const word = `zq${Math.random().toString(36).slice(2, 10)}`;
    const name = await metric(request, { synonyms: [`Backlog ${word}`], dimensions: [] });
    expect(await listed(request, word.toUpperCase())).toEqual([name]);
    const described = await metric(request, { description: `Counts the ${word}x queue`, dimensions: [] });
    expect(await listed(request, `${word}x`)).toEqual([described]);
  });

  test('an inactive metric is METRIC_NOT_FOUND', async ({ request }) => {
    const name = await metric(request, { active: false, dimensions: [] });
    expectError(await call(request, tenantA, 'GET', `/api/metric-definitions/${name}`), 404, 'METRIC_NOT_FOUND');
    expectError(await results(request, name, WEEK), 404, 'METRIC_NOT_FOUND');
    expect(await listed(request, prefix.replace(/_/g, '-'))).not.toContain(name);
    // An unknown name is the same answer.
    expectError(await call(request, tenantA, 'GET', `/api/metric-definitions/${prefix.replace(/_/g, '-')}-nope`), 404, 'METRIC_NOT_FOUND');
  });

  test('the base filter and ratio side filters are not returned', async ({ request }) => {
    const marker = `zq-${Math.random().toString(36).slice(2, 10)}`;
    const name = await metric(request, {
      filter: { priority: { neq: marker } },
      measure: {
        kind: 'ratio',
        numerator: { kind: 'count', filter: { title: { neq: `${marker}-n` } } },
        denominator: { kind: 'sum', field: 'points', filter: { title: { neq: `${marker}-d` } } },
      },
      dimensions: [],
    });
    const read = await call(request, tenantA, 'GET', `/api/metric-definitions/${name}`);
    expect(read.status, show(read)).toBe(200);
    const attributes = attributesOf(read);
    expect(attributes.filter).toBeUndefined();
    expect(attributes.measure).toEqual({ kind: 'ratio', numerator: { kind: 'count' }, denominator: { kind: 'sum', field: 'points' } });
    expect(read.text).not.toContain(marker);
    const list = await call(request, tenantA, 'GET', `/api/metric-definitions?${query({ 'filter[q]': name })}`);
    expect(list.text).not.toContain(marker);
  });

  test("a resource's id is its name with links.self", async ({ request }) => {
    const name = await metric(request, { synonyms: ['open cases'], description: 'Acceptance count', dimensions: [{ field: 'status', label: 'State' }] });
    const read = await call(request, tenantA, 'GET', `/api/metric-definitions/${name}`);
    expect(read.status, show(read)).toBe(200);
    expect(read.headers['content-type']).toBe('application/vnd.api+json');
    expect(read.headers['cache-control']).toBe(NOT_STORED);
    const data = dataOf(read);
    expect(data.type).toBe('metric-definitions');
    expect(data.id).toBe(name);
    expect(String(isRecord(data.links) ? data.links.self : '')).toMatch(new RegExp(`/api/metric-definitions/${name}$`));
    const attributes = attributesOf(read);
    expect(attributes).toMatchObject({
      displayName: expect.any(String), description: 'Acceptance count', synonyms: ['open cases'], collection: ticketsName(),
      measure: { kind: 'count' }, timeField: 'happenedAt', goodDirection: 'up', defaultRange: '30d',
    });
    expect(attributes.dimensions).toEqual([expect.objectContaining({ field: 'status', label: 'State' })]);
    // The list holds the same resource, sorted by displayName.
    const list = await call(request, tenantA, 'GET', `/api/metric-definitions?${query({ 'filter[q]': prefix.replace(/_/g, '-'), 'page[size]': '200' })}`);
    expect(list.headers['cache-control']).toBe(NOT_STORED);
    const names = resourcesOf(list).map((resource) => String(resource.attributes.displayName));
    expect(names).toEqual([...names].sort((a, b) => (a < b ? -1 : a > b ? 1 : 0)));
    expect(resourcesOf(list).map((resource) => resource.type)).toEqual(names.map(() => 'metric-definitions'));
  });

  test("an unreadable collection's metric results are METRIC_NOT_FOUND", async ({ request }) => {
    const reader = member();
    const name = `${prefix}-private-results`.replace(/_/g, '-');
    const created = await postMetric(request, { name, displayName: 'Acc private results', collection: privateRows?.name, measure: { kind: 'count' }, dimensions: [] });
    expect(created.status, show(created)).toBe(201);
    metrics.set(name, resourceOf(created).id);
    expect(decimal(totalOf(await ok(request, name)).value)).toBe(1);
    expectError(await results(request, name, {}, reader), 404, 'METRIC_NOT_FOUND');
    expectError(await call(request, reader, 'GET', `/api/metric-definitions/${name}/drivers`), 404, 'METRIC_NOT_FOUND');
  });

  // -------------------------------------------------------------------------------------------
  // Results: parameters, range and compare (R9–R11)
  // -------------------------------------------------------------------------------------------

  test('an undeclared groupBy is INVALID_QUERY', async ({ request }) => {
    const name = await metric(request, { dimensions: [{ field: 'status' }] });
    expectInvalidQuery(await results(request, name, { ...WEEK, groupBy: 'priority' }), 'groupBy');
    expectInvalidQuery(await results(request, name, { ...WEEK, groupBy: 'status,title' }), 'groupBy');
  });

  test('a filter on a non-dimension is INVALID_QUERY', async ({ request }) => {
    const name = await metric(request, { dimensions: [{ field: 'status' }] });
    expectInvalidQuery(await results(request, name, { ...WEEK, 'filter[title][eq]': 'k1' }), 'filter[title][eq]');
  });

  test('rangePreset and rangeFrom together is INVALID_QUERY', async ({ request }) => {
    const name = await metric(request, { dimensions: [] });
    expectInvalidQuery(await results(request, name, { rangePreset: '7d', rangeFrom: WEEK.rangeFrom, rangeTo: WEEK.rangeTo }), 'rangePreset', 'rangeFrom', 'rangeTo');
    // rangeFrom needs rangeTo.
    expectInvalidQuery(await results(request, name, { rangeFrom: WEEK.rangeFrom }), 'rangeFrom', 'rangeTo');
  });

  test('an unknown parameter is INVALID_QUERY', async ({ request }) => {
    const name = await metric(request, { dimensions: [] });
    expectInvalidQuery(await results(request, name, { ...WEEK, nope: '1' }), 'nope');
    expectInvalidQuery(await results(request, name, { ...WEEK, include: 'collection' }), 'include');
    expectInvalidQuery(await results(request, name, { ...WEEK, compareTo: 'yesterday' }), 'compareTo');
  });

  test('results are Cache-Control no-store', async ({ request }) => {
    const name = await metric(request, { dimensions: [{ field: 'priority' }] });
    const reply = await ok(request, name, { ...WEEK, groupBy: 'priority' });
    expect(reply.headers['cache-control']).toBe(NOT_STORED);
    expect(reply.headers['content-type']).toBe('application/vnd.api+json');
    const data = dataOf(reply);
    expect(data.type).toBe('metric-results');
    expect(typeof data.id).toBe('string');
    const self = String(isRecord(data.links) ? data.links.self : '');
    expect(self).toContain(`/api/metric-definitions/${name}/results`);
    // One id per distinct question, whatever the parameter order.
    const reordered = await ok(request, name, { groupBy: 'priority', rangeTo: WEEK.rangeTo, rangeFrom: WEEK.rangeFrom });
    expect(dataOf(reordered).id).toBe(data.id);
    expect(dataOf(await ok(request, name, WEEK)).id).not.toBe(data.id);
    const drivers = await call(request, tenantA, 'GET', `/api/metric-definitions/${name}/drivers?${query(WEEK)}`);
    expect(drivers.status, show(drivers)).toBe(200);
    expect(drivers.headers['cache-control']).toBe(NOT_STORED);
  });

  test('no range uses defaultRange', async ({ request }) => {
    const name = await metric(request, { defaultRange: '30d', dimensions: [] });
    const reply = await ok(request, name);
    const range = attributesOf(reply).range as Json;
    expect(range.preset).toBe('30d');
    const span = instant(range.to) - instant(range.from);
    expect(span).toBeGreaterThanOrEqual(30 * DAY_MS - 2 * 3_600_000);
    expect(span).toBeLessThanOrEqual(31 * DAY_MS + 2 * 3_600_000);
    expect(instant(range.from)).toBeLessThan(Date.now());
    // r1, an hour ago, is in the last 30 days.
    expect(decimal(totalOf(reply).value)).toBeGreaterThanOrEqual(1);
    expect(attributesOf(reply).timeZone).toBe('UTC');
  });

  test('a metric without timeField refuses range', async ({ request }) => {
    const name = await metric(request, { timeField: null, dimensions: [{ field: 'status' }] });
    const refused: Record<string, string>[] = [{ rangePreset: '7d' }, WEEK, { timeBucket: 'day' }, { compareTo: 'previous' }];
    for (const parameters of refused) {
      const error = expectInvalidQuery(await results(request, name, parameters), ...Object.keys(parameters));
      expect(error.detail).toContain('has no time field');
    }
    // It measures every row: the eight tickets.
    const list = await call(request, tenantA, 'GET', `/api/${ticketsName()}?page[size]=1`);
    const page = isRecord(list.body.meta) && isRecord(list.body.meta.page) ? list.body.meta.page : {};
    expect(decimal(totalOf(await ok(request, name)).value)).toBe(Number(page.total));
  });

  test('compareTo previous pairs buckets by position', async ({ request }) => {
    const name = await metric(request, { dimensions: [] });
    const reply = await ok(request, name, { ...WEEK, timeBucket: 'day', compareTo: 'previous' });
    const attributes = attributesOf(reply);
    expect(attributes.timeBucket).toBe('day');
    const previousRange = attributes.previousRange as Json;
    expect(instant(previousRange.from)).toBe(Date.parse('2026-02-22T00:00:00Z'));
    expect(instant(previousRange.to)).toBe(Date.parse('2026-03-01T00:00:00Z'));
    const groups = groupsOf(reply);
    // Seven days: Mar 2 pairs with Feb 23 (k1, k4), Mar 3 with Feb 24 (k2, k5), Mar 4 with Feb 25 (k3).
    expect(groups.map((group) => instant(keyOf(group, 'happenedAt')))).toEqual(
      Array.from({ length: 7 }, (_, i) => Date.parse('2026-03-01T00:00:00Z') + i * DAY_MS));
    expect(groups.map((group) => [decimal(group.value), decimal(group.previous)])).toEqual([
      [0, 0], [1, 1], [1, 1], [1, 0], [0, 0], [0, 0], [0, 0],
    ]);
    expect(decimal(totalOf(reply).value)).toBe(3);
    expect(decimal(totalOf(reply).previous)).toBe(2);
    expect(decimal(totalOf(reply).delta)).toBe(1);
    expect(Number(totalOf(reply).deltaRatio)).toBeCloseTo(0.5, 6);
  });

  test('a key in one range only has null on the other side', async ({ request }) => {
    const name = await metric(request, { dimensions: [{ field: 'team' }] });
    const reply = await ok(request, name, { ...WEEK, groupBy: 'team', compareTo: 'previous' });
    // Current: team A (k1, k2), team B (k3). Previous: team B (k4), no team (k5).
    const onlyNow = groupWith(reply, 'team', seed.teamA.id);
    expect([decimal(onlyNow.value), onlyNow.previous]).toEqual([2, null]);
    expect(onlyNow.deltaRatio ?? null).toBeNull();
    const both = groupWith(reply, 'team', seed.teamB.id);
    expect([decimal(both.value), decimal(both.previous)]).toEqual([1, 1]);
    const onlyBefore = groupWith(reply, 'team', null);
    expect([onlyBefore.value, decimal(onlyBefore.previous)]).toEqual([null, 1]);
    expect(groupsOf(reply)).toHaveLength(3);
  });

  // -------------------------------------------------------------------------------------------
  // Compilation (R12)
  // -------------------------------------------------------------------------------------------

  test("a metric's count equals _aggregate's under the same filter", async ({ request }) => {
    const name = await metric(request, { filter: { priority: { eq: 'high' } }, dimensions: [{ field: 'status' }] });
    const bounds = `filter[happenedAt][gte]=${encodeURIComponent(WEEK.rangeFrom)}&filter[happenedAt][lt]=${encodeURIComponent(WEEK.rangeTo)}`;
    const aggregate = await call(request, tenantA, 'GET', `/api/${ticketsName()}/_aggregate?filter[priority][eq]=high&${bounds}&groupBy=status`);
    expect(aggregate.status, show(aggregate)).toBe(200);
    const reply = await ok(request, name, { ...WEEK, groupBy: 'status' });
    expect(decimal(totalOf(reply).value)).toBe(Number(attributesOf(aggregate).total));
    const counts = (attributesOf(aggregate).groups as Json[]).map((group) => [isRecord(group.key) ? group.key.status : undefined, group.count]);
    expect(groupsOf(reply).map((group) => [keyOf(group, 'status'), decimal(group.value)])).toEqual(counts);
  });

  test('max-groups applies to the union of keys (AGGREGATE_TOO_LARGE)', async ({ request }) => {
    const name = await metric(request, { dimensions: [{ field: 'team' }] });
    const compared = { ...WEEK, groupBy: 'team', compareTo: 'previous' };
    // Each range has two team keys; their union has three.
    await withLimit(request, 'query.aggregate.max-groups', 2, async () => (await results(request, name, compared)).status === 400, async () => {
      expectError(await results(request, name, compared), 400, 'AGGREGATE_TOO_LARGE');
      expect(groupsOf(await ok(request, name, { ...WEEK, groupBy: 'team' }))).toHaveLength(2);
    });
  });

  test("a member's result counts only rows they may read", async ({ request }) => {
    const reader = member();
    const name = `${prefix}-owned`.replace(/_/g, '-');
    const created = await postMetric(request, { name, displayName: 'Acc owned', collection: owned?.name, measure: { kind: 'count' }, dimensions: [] });
    expect(created.status, show(created)).toBe(201);
    metrics.set(name, resourceOf(created).id);
    // The owner scope leaves the member their own row; the admin reads all three.
    expect(decimal(totalOf(await ok(request, name)).value)).toBe(3);
    expect(decimal(totalOf(await ok(request, name, {}, reader)).value)).toBe(1);
  });

  // -------------------------------------------------------------------------------------------
  // The result (R13)
  // -------------------------------------------------------------------------------------------

  test('a ratio with a zero denominator is null', async ({ request }) => {
    const name = await metric(request, {
      measure: { kind: 'ratio', numerator: { kind: 'count' }, denominator: { kind: 'count', filter: { priority: { eq: 'nobody' } } } },
      dimensions: [{ field: 'status' }],
    });
    const reply = await ok(request, name, { ...WEEK, groupBy: 'status' });
    expect(totalOf(reply).value).toBeNull();
    for (const group of groupsOf(reply)) expect(group.value).toBeNull();
    // A non-zero denominator gives the exact ratio: closed / all in WEEK is 1/3.
    const share = await metric(request, {
      measure: { kind: 'ratio', numerator: { kind: 'count', filter: { status: { eq: 'closed' } } }, denominator: { kind: 'count' } },
      dimensions: [],
    });
    expect(decimal(totalOf(await ok(request, share, WEEK)).value)).toBeCloseTo(1 / 3, 5);
  });

  test('deltaRatio is null when previous is 0', async ({ request }) => {
    const name = await metric(request, { dimensions: [] });
    // [Feb 23, Feb 25) holds k4 and k5; the two days before it hold nothing.
    const reply = await ok(request, name, { rangeFrom: '2026-02-23T00:00:00Z', rangeTo: '2026-02-25T00:00:00Z', compareTo: 'previous' });
    const total = totalOf(reply);
    expect([decimal(total.value), decimal(total.previous), decimal(total.delta)]).toEqual([2, 0, 2]);
    expect(total.deltaRatio).toBeNull();
  });

  test('values are decimal strings', async ({ request }) => {
    const name = await metric(request, { measure: { kind: 'sum', field: 'points' }, dimensions: [{ field: 'priority' }] });
    const reply = await ok(request, name, { ...WEEK, groupBy: 'priority', compareTo: 'previous' });
    const attributes = attributesOf(reply);
    expect(attributes).toMatchObject({ metric: name, goodDirection: 'up', groupBy: ['priority'], timeZone: 'UTC' });
    expect(isRecord(attributes.format)).toBe(true);
    expect(instant((attributes.range as Json).from)).toBe(Date.parse(WEEK.rangeFrom));
    expect(instant((attributes.range as Json).to)).toBe(Date.parse(WEEK.rangeTo));
    // WEEK: 5 + 3 + 4 = 12; the week before: 2 + 1 = 3.
    expect(totalOf(reply).value).toBe('12');
    expect(totalOf(reply).previous).toBe('3');
    expect(totalOf(reply).delta).toBe('9');
    for (const group of groupsOf(reply)) {
      for (const part of ['value', 'previous', 'delta']) decimal(group[part]);
    }
    expect([decimal(groupWith(reply, 'priority', 'high').value), decimal(groupWith(reply, 'priority', 'low').value)]).toEqual([9, 3]);
  });

  // -------------------------------------------------------------------------------------------
  // Labels (R14)
  // -------------------------------------------------------------------------------------------

  test('a picklist group is labelled with its option', async ({ request }) => {
    const name = await metric(request);
    const reply = await ok(request, name, { ...WEEK, groupBy: 'status' });
    expect(labelOf(groupWith(reply, 'status', 'open'), 'status')).toBe('Open');
    expect(labelOf(groupWith(reply, 'status', 'closed'), 'status')).toBe('Closed');
  });

  test('a reference group is labelled with its display value', async ({ request }) => {
    const name = await metric(request);
    const reply = await ok(request, name, { ...WEEK, groupBy: 'team' });
    expect(labelOf(groupWith(reply, 'team', seed.teamA.id), 'team')).toBe('Platform');
    expect(labelOf(groupWith(reply, 'team', seed.teamB.id), 'team')).toBe('Apps');
    // A null key is the empty-key text (`kn.chart.empty-key`).
    const empty = await ok(request, name, { rangeFrom: '2026-02-24T00:00:00Z', rangeTo: '2026-02-25T00:00:00Z', groupBy: 'team' });
    expect(labelOf(groupWith(empty, 'team', null), 'team')).toBe('(empty)');
  });

  test('an unreadable reference is labelled with its id', async ({ request }) => {
    const reader = member();
    const name = await metric(request);
    const asAdmin = await ok(request, name, { ...WEEK, groupBy: 'region' });
    expect(labelOf(groupWith(asAdmin, 'region', seed.region.id), 'region')).toBe('North');
    const asMember = await ok(request, name, { ...WEEK, groupBy: 'region' }, reader);
    expect(labelOf(groupWith(asMember, 'region', seed.region.id), 'region')).toBe(seed.region.id);
    expect(asMember.text).not.toContain('North');
  });

  test("a reference label respects the target collection's row rules", async ({ request }) => {
    const reader = member();
    const name = await metric(request);
    const asAdmin = await ok(request, name, { ...WEEK, groupBy: 'squad' });
    expect(labelOf(groupWith(asAdmin, 'squad', seed.squad.id), 'squad')).toBe('Squad Q');
    // The squad row is the admin's, outside the member's owner scope.
    const asMember = await ok(request, name, { ...WEEK, groupBy: 'squad' }, reader);
    expect(labelOf(groupWith(asMember, 'squad', seed.squad.id), 'squad')).toBe(seed.squad.id);
    expect(asMember.text).not.toContain('Squad Q');
  });

  test('a hidden display field is labelled with its id', async ({ request }) => {
    const reader = member();
    const name = await metric(request);
    const asAdmin = await ok(request, name, { ...WEEK, groupBy: 'site' });
    expect(labelOf(groupWith(asAdmin, 'site', seed.site.id), 'site')).toBe('Main site');
    const asMember = await ok(request, name, { ...WEEK, groupBy: 'site' }, reader);
    expect(labelOf(groupWith(asMember, 'site', seed.site.id), 'site')).toBe(seed.site.id);
    expect(asMember.text).not.toContain('Main site');
  });

  test('a boolean is labelled from ui-messages in users.locale', async ({ request }) => {
    const name = await metric(request);
    const asAdmin = await ok(request, name, { ...WEEK, groupBy: 'urgent' });
    expect(labelOf(groupWith(asAdmin, 'urgent', true), 'urgent')).toBe('Yes');
    expect(labelOf(groupWith(asAdmin, 'urgent', false), 'urgent')).toBe('No');
    test.skip(!ALLOW_MUTATION, WAITS.mutation);
    const reader = member();
    // A French text for the packaged key, and the member's locale set to fr_FR.
    const marker = `Vrai ${Math.random().toString(36).slice(2, 8)}`;
    const message = await call(request, tenantA, 'POST', '/api/ui-messages', {
      body: { data: { type: 'ui-messages', attributes: { key: 'kn.value.true', locale: 'fr', area: 'app', text: marker } } },
    });
    expect(message.status, show(message)).toBe(201);
    const me = await identityOf(request, reader);
    const before = me.attributes.locale ?? null;
    const setLocale = (locale: unknown) => call(request, tenantA, 'PATCH', `/api/users/${me.userId}`, {
      body: { data: { type: 'users', id: me.userId, attributes: { locale } } },
    });
    try {
      expect((await setLocale('fr_FR')).status).toBe(200);
      const path = { ...WEEK, groupBy: 'urgent' };
      await eventually('the member reads the French label', async () => {
        const reply = await results(request, name, path, reader);
        return reply.status === 200 && labelOf(groupWith(reply, 'urgent', true), 'urgent') === marker;
      });
      const asMember = await ok(request, name, path, reader);
      // `fr` has no text for false: the chain ends in `en`.
      expect(labelOf(groupWith(asMember, 'urgent', false), 'urgent')).toBe('No');
      // The admin's locale is unchanged, and an Accept-Language header changes nothing.
      const english = await call(request, tenantA, 'GET', `/api/metric-definitions/${name}/results?${query(path)}`, { headers: { 'Accept-Language': 'fr' } });
      expect(labelOf(groupWith(english, 'urgent', true), 'urgent')).toBe('Yes');
    } finally {
      await setLocale(before);
      await call(request, tenantA, 'DELETE', `/api/ui-messages/${resourceOf(message).id}`);
    }
  });

  test("a time bucket's key is its start in timeZone", async ({ request }) => {
    const name = await metric(request, { dimensions: [] });
    const reply = await ok(request, name, {
      rangeFrom: '2026-03-01T00:00:00+01:00', rangeTo: '2026-03-05T00:00:00+01:00', timeBucket: 'day', timeZone: 'Europe/Berlin',
    });
    expect(attributesOf(reply).timeZone).toBe('Europe/Berlin');
    const groups = groupsOf(reply);
    // Berlin days start at 23:00Z the day before (CET, UTC+1).
    expect(groups.map((group) => instant(keyOf(group, 'happenedAt')))).toEqual(
      Array.from({ length: 4 }, (_, i) => Date.parse('2026-02-28T23:00:00Z') + i * DAY_MS));
    // A bucket has no server label (R14); its key is the instant.
    for (const group of groups) {
      expect(isRecord(group.label) ? Object.keys(group.label) : []).not.toContain('happenedAt');
      expect(String(keyOf(group, 'happenedAt'))).toMatch(/^\d{4}-\d{2}-\d{2}T/);
    }
  });

  // -------------------------------------------------------------------------------------------
  // Drivers (R15)
  // -------------------------------------------------------------------------------------------

  function driverDimensions(result: ApiResult): Json[] {
    const dimensions = attributesOf(result).dimensions;
    expect(Array.isArray(dimensions), show(result)).toBe(true);
    return (dimensions as unknown[]).filter(isRecord);
  }

  function valuesOf(dimension: Json): Json[] {
    return Array.isArray(dimension.values) ? dimension.values.filter(isRecord) : [];
  }

  /** A driver value's key for `field`: the key object's member, or the key itself. */
  function driverKey(value: Json, field: string): unknown {
    return isRecord(value.key) ? value.key[field] : value.key;
  }

  function drivers(request: APIRequestContext, name: string, parameters: Record<string, string>): Promise<ApiResult> {
    return call(request, tenantA, 'GET', `/api/metric-definitions/${name}/drivers?${query(parameters)}`);
  }

  test('drivers rank values by abs(delta) and keep drivers-top', async ({ request }) => {
    const name = await metric(request, { dimensions: [{ field: 'priority' }, { field: 'status' }] });
    // compareTo defaults to previous. WEEK against the week before: high 2 vs 1, low 1 vs 1.
    const reply = await drivers(request, name, WEEK);
    expect(reply.status, show(reply)).toBe(200);
    expect(dataOf(reply).type).toBe('metric-drivers');
    expect([decimal(totalOf(reply).value), decimal(totalOf(reply).previous), decimal(totalOf(reply).delta)]).toEqual([3, 2, 1]);
    const dimensions = driverDimensions(reply);
    expect(dimensions.map((dimension) => dimension.field)).toEqual(['priority', 'status']);
    const priority = valuesOf(dimensions[0]);
    expect(priority.map((value) => driverKey(value, 'priority'))).toEqual(['high', 'low']);
    expect(priority.map((value) => decimal(value.delta))).toEqual([1, 0]);
    expect(priority.map((value) => Number(value.share))).toEqual([1, 0]);
    // Status: open 2 vs 1, closed 1 vs 1; its values are labelled.
    const status = valuesOf(dimensions[1]);
    expect(driverKey(status[0], 'status')).toBe('open');
    expect(JSON.stringify(status[0].label)).toContain('Open');
    await withLimit(request, 'query.metrics.drivers-top', 1,
      async () => valuesOf(driverDimensions(await drivers(request, name, WEEK))[0] ?? {}).length === 1,
      async () => {
        for (const dimension of driverDimensions(await drivers(request, name, WEEK))) expect(valuesOf(dimension)).toHaveLength(1);
      });
  });

  test('drivers of an avg metric are INVALID_QUERY', async ({ request }) => {
    const name = await metric(request, { measure: { kind: 'avg', field: 'points' }, dimensions: [{ field: 'priority' }] });
    const error = expectError(await drivers(request, name, WEEK), 400, 'INVALID_QUERY');
    expect(error.detail).toContain('drivers need a count or sum measure');
    // groupBy and timeBucket are not drivers' parameters.
    const counted = await metric(request, { dimensions: [{ field: 'priority' }] });
    expectInvalidQuery(await drivers(request, counted, { ...WEEK, groupBy: 'priority' }), 'groupBy');
    expectInvalidQuery(await drivers(request, counted, { ...WEEK, timeBucket: 'day' }), 'timeBucket');
  });

  test('share is null when the total delta is 0', async ({ request }) => {
    const name = await metric(request, { dimensions: [{ field: 'priority' }] });
    // [Mar 2, Mar 4) 2026 holds k1 and k2; the same days of 2025 hold k6 and k7.
    const reply = await drivers(request, name, { rangeFrom: '2026-03-02T00:00:00Z', rangeTo: '2026-03-04T00:00:00Z', compareTo: 'previous-year' });
    expect(reply.status, show(reply)).toBe(200);
    expect(decimal(totalOf(reply).delta)).toBe(0);
    const values = valuesOf(driverDimensions(reply)[0]);
    expect(values.length).toBeGreaterThan(0);
    for (const value of values) expect(value.share).toBeNull();
  });

  // -------------------------------------------------------------------------------------------
  // The view source (R18)
  // -------------------------------------------------------------------------------------------

  function viewDefinition(source: Json): Json {
    return {
      schemaVersion: 1,
      state: {},
      actions: {},
      sources: { m: { kind: 'metric', ...source } },
      nodes: [{
        kind: 'component', id: 'total', type: 'kn.stat', componentVersion: '1.0.0', slots: {}, events: {},
        props: {
          label: 'Tickets',
          value: { $source: 'm', path: ['data', 'attributes', 'total', 'value'] },
          compare: { $source: 'm', path: ['data', 'attributes', 'total', 'previous'] },
          format: { kind: 'integer' },
        },
      }],
    };
  }

  function postView(request: APIRequestContext, definition: Json): Promise<ApiResult> {
    const key = `acc.${uniqueName('p809-view').replace(/_/g, '-')}`;
    return call(request, tenantA, 'POST', '/api/ui-views', { body: { data: { type: 'ui-views', attributes: {
      name: key, displayName: 'Acc metric view', active: true, published: true, requiredPermission: null, definition,
    } } } });
  }

  async function view(request: APIRequestContext, definition: Json): Promise<Resource> {
    const made = await postView(request, definition);
    expect(made.status, show(made)).toBe(201);
    const resource = resourceOf(made);
    views.push(resource.id);
    return resource;
  }

  test('deleting a metric a published view uses is IN_USE', async ({ request }) => {
    const name = await metric(request, { dimensions: [{ field: 'status' }] });
    const used = await view(request, viewDefinition({ metric: name, rangeFrom: WEEK.rangeFrom, rangeTo: WEEK.rangeTo, compareTo: 'previous' }));
    const refused = await call(request, tenantA, 'DELETE', `/api/metrics/${metrics.get(name)}`);
    const error = expectError(refused, 409, 'IN_USE');
    expect(error.meta?.dependants, show(refused)).toEqual(
      expect.arrayContaining([expect.objectContaining({ type: 'ui-views', key: used.attributes.name })]));
    expect((await call(request, tenantA, 'GET', `/api/metric-definitions/${name}`)).status).toBe(200);
  });

  test("a member's view validation with a metric is answered permissively", async ({ request }) => {
    const name = await metric(request, { dimensions: [{ field: 'status' }] });
    const validate = (client: Client, definition: Json) => call(request, client, 'POST', '/api/ui-view-validations', {
      body: { data: { type: 'view-validations', attributes: { definition, published: true } } },
    });
    const codes = (reply: ApiResult): string[] => {
      expect(reply.status, show(reply)).toBe(201);
      const diagnostics = attributesOf(reply).diagnostics;
      return Array.isArray(diagnostics) ? diagnostics.filter(isRecord).map((diagnostic) => String(diagnostic.code)) : [];
    };
    const unknown = viewDefinition({ metric: `${name}-nope` });
    const undeclared = viewDefinition({ metric: name, groupBy: ['priority'] });
    // A setup reader is answered strictly.
    expect(codes(await validate(tenantA, unknown))).toContain('VIEW_SOURCE_UNRESOLVED');
    expect(codes(await validate(tenantA, undeclared))).toContain('VIEW_SOURCE_INVALID');
    // A customizer without VIEW_SETUP is answered "exists, any dimensions".
    const author = await customizer(request);
    for (const definition of [unknown, undeclared]) {
      const answered = codes(await validate(author, definition));
      expect(answered).not.toContain('VIEW_SOURCE_UNRESOLVED');
      expect(answered).not.toContain('VIEW_SOURCE_INVALID');
    }
  });

  test('deactivating a metric a published view uses is allowed and the node shows not-found', async ({ request }) => {
    const name = await metric(request, { dimensions: [] });
    const used = await view(request, viewDefinition({ metric: name, rangeFrom: WEEK.rangeFrom, rangeTo: WEEK.rangeTo }));
    const id = metrics.get(name) as string;
    const off = await call(request, tenantA, 'PATCH', `/api/metrics/${id}`, { body: { data: { type: 'metrics', id, attributes: { active: false } } } });
    expect(off.status, show(off)).toBe(200);
    // The view still renders; the node's source answers not-found at run time.
    const rendered = await call(request, tenantA, 'GET', `/api/ui-views/${encodeURIComponent(String(used.attributes.name))}/render`);
    expect(rendered.status, show(rendered)).toBe(200);
    await eventually(`${name} is not found`, async () => (await results(request, name, WEEK)).status === 404);
    expectError(await results(request, name, WEEK), 404, 'METRIC_NOT_FOUND');
  });

  test('a view naming an inactive metric still saves', async ({ request }) => {
    const name = await metric(request, { active: false, dimensions: [{ field: 'status' }] });
    await view(request, viewDefinition({ metric: name, groupBy: ['status'] }));
    // A name with no metrics row at all does not.
    const unresolved = await postView(request, viewDefinition({ metric: `${name}-nope` }));
    expect(unresolved.status, show(unresolved)).toBe(422);
    expect(unresolved.text).toContain('VIEW_SOURCE_UNRESOLVED');
  });

  /**
   * A user of its own profile with API_ACCESS and CUSTOMIZE_APPLICATION and without VIEW_SETUP,
   * called through a PAT the admin mints for it (`/api/admin/users/{id}/tokens`).
   */
  async function customizer(request: APIRequestContext): Promise<Client> {
    const created = await call(request, tenantA, 'POST', '/api/profiles', {
      body: { data: { type: 'profiles', attributes: { name: uniqueName('Acc p809 customizer'), description: 'kn-dev acceptance p8/09' } } },
    });
    expect(created.status, show(created)).toBe(201);
    const profile = resourceOf(created).id;
    const relationships = { profileId: { data: { type: 'profiles', id: profile } } };
    for (const permissionName of ['API_ACCESS', 'CUSTOMIZE_APPLICATION']) {
      const granted = await call(request, tenantA, 'POST', '/api/profile-system-permissions', {
        body: { data: { type: 'profile-system-permissions', attributes: { permissionName }, relationships } },
      });
      expect(granted.status, show(granted)).toBe(201);
    }
    const email = `${uniqueName('acc-p809-author').replace(/_/g, '-')}@example.com`;
    const user = await call(request, tenantA, 'POST', '/api/users', {
      body: { data: { type: 'users', attributes: { email, firstName: 'Metric', lastName: 'Author', userType: 'INTERNAL', status: 'ACTIVE' }, relationships } },
    });
    expect(user.status, show(user)).toBe(201);
    const userId = resourceOf(user).id;
    users.push(userId);
    const minted = await call(request, tenantA, 'POST', `/api/admin/users/${userId}/tokens`, {
      body: { data: { type: 'personal-access-tokens', attributes: { name: uniqueName('acc-p809'), expiresAt: new Date(Date.now() + DAY_MS).toISOString() } } },
    });
    expect(minted.status, 'mint the customizer a PAT').toBe(201);
    const token = String(resourceOf(minted).attributes.token);
    registerRunSecret(token);
    return { label: 'tenant A customizer', base: tenantA.base, token };
  }
});
