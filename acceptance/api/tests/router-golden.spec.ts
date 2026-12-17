/**
 * P1.08 — the router goldens for CRUD on Kelta Next (spec Q16; the Phase 1 gate's "router
 * goldens for CRUD").
 *
 * Kelta Next suite, Kelta Next only. Status: not yet run (runs when 07 / 08 land).
 *
 * Replays the 40 user-collection CRUD goldens of today's `DynamicCollectionRouterGoldenTest`
 * (the 40 it replays copied to `acceptance/api/router-goldens/`) black-box, on a Phase 1 twin of
 * the golden test's fixture, and compares status, Content-Type, ETag, X-Request-Id and the whole
 * normalized body. Each difference from the golden is one named edit below, with the spec row
 * that makes it. The `child_*` and `include` goldens wait for Phase 2 (sub-resources, includes);
 * the system-collection goldens are spec 03's (spec X1); `delete_referenced` needs a restricting
 * reference, which no Phase 1 user collection has (kn-core's integration test covers R27).
 *
 * Normalization, as kn-acceptance's `api/support/router-golden-fixture.ts` does it: live ids and
 * names map back to golden ones, the unique name prefix is stripped, timestamps read "<ts>",
 * user ids "<user>", request ids "<requestId>", and object keys are sorted.
 *
 * Phase 1 only: the goldens are today's Kelta's shapes (application/json answers, flat bodies,
 * `PUT`, `metadata`, references as attributes), which slice p2/40 (JSON:API 1.1 conformance)
 * drops on purpose (spec p2/40 §3, C1–C19). Once p2/40 is built every case skips; the jobs they
 * pinned are record-crud.spec.ts, list-query.spec.ts, records.spec.ts and the generic
 * jsonapi-conformance.spec.ts.
 */
import { readFileSync } from 'node:fs';
import { expect, test, type APIRequestContext } from '@playwright/test';
import {
  call,
  createNamedCollection,
  deleteCollection,
  gateOnRecordSlices,
  isRecord,
  NOT_INVALID,
  setDisplayField,
  show,
  targetOf,
  tenantA,
  uniqueName,
  type ApiResult,
  type Method,
  type UserCollection,
} from '../support/records';
import { sliceBuilt } from '../support/slices';

// ==================== Goldens ====================

interface Golden {
  readonly status: number;
  readonly headers: Record<string, string>;
  readonly body: unknown;
}

/** The goldens folder; by default this suite's copy (`router-goldens/`, from today's Kelta's router tests). */
const GOLDEN_DIR = process.env.GOLDEN_DIR
  ? new URL(`file://${process.env.GOLDEN_DIR.replace(/\/?$/, '/')}`)
  : new URL('../router-goldens/', import.meta.url);

function loadGolden(name: string): Golden {
  return JSON.parse(readFileSync(new URL(`${name}.json`, GOLDEN_DIR), 'utf8')) as Golden;
}

type Json = null | boolean | number | string | Json[] | { [key: string]: Json };

const TIMESTAMP = /^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?Z$/;
/** The golden test's user ids: two seeded users and the X-User-Id its resolver returned. */
const GOLDEN_USERS = ['user-1', 'user-2', '11111111-1111-1111-1111-111111111111', '22222222-2222-2222-2222-222222222222']; // claim

function sortKeys(value: Json, leaf: (key: string | null, value: Json) => Json, key: string | null = null): Json {
  if (Array.isArray(value)) {
    return value.map((item) => sortKeys(item, leaf));
  }
  if (value !== null && typeof value === 'object') {
    const out: { [key: string]: Json } = {};
    for (const k of Object.keys(value).sort()) {
      out[k] = sortKeys(value[k], leaf, k);
    }
    return out;
  }
  return leaf(key, value);
}

/** A golden body with timestamps and user ids normalized. */
function goldenBody(name: string): Json {
  return sortKeys(loadGolden(name).body as Json, (_key, value) => {
    if (typeof value !== 'string') {
      return value;
    }
    if (TIMESTAMP.test(value)) {
      return '<ts>';
    }
    return GOLDEN_USERS.includes(value) ? '<user>' : value;
  });
}

// ==================== The Phase 1 fixture ====================

type FixtureCollection = 'regions' | 'companies' | 'accounts' | 'contacts' | 'notes';

/** Every field of each fixture collection, in the golden test's order (audit fields aside). */
const FIELDS: Record<FixtureCollection, string[]> = {
  regions: ['name'],
  companies: ['name'],
  accounts: ['name', 'slug', 'region'],
  contacts: ['account', 'firstName', 'employer'],
  notes: ['contact', 'body'],
};

/** The reference fields of each fixture collection. */
const REFERENCES: Record<FixtureCollection, string[]> = {
  regions: [],
  companies: [],
  accounts: ['region'],
  contacts: ['account', 'employer'],
  notes: ['contact'],
};

const AUDIT: Record<string, Json> = { createdAt: '<ts>', createdBy: '<user>', updatedAt: '<ts>', updatedBy: '<user>' };

interface Fixture {
  readonly prefix: string;
  readonly collections: Record<FixtureCollection, UserCollection>;
  /** Golden record id to live id; refreshed by every seed. */
  records: Record<string, string>;
  /** The live user id the platform stamps (the caller's). */
  user: string;
}

/**
 * The golden test's collections as user collections, with Phase 1 field types only: `amount`
 * (CURRENCY) and `captureGeo` are left out (spec C25), and the golden's server-only `secret`
 * cannot be declared on a user collection.
 */
async function createFixture(request: APIRequestContext, prefix: string): Promise<Fixture> {
  const make = (name: FixtureCollection, fields: Parameters<typeof createNamedCollection>[3]) =>
    createNamedCollection(request, tenantA, `${prefix}_${name}`, fields, true, {canRead: true, canCreate: true, canEdit: true, canDelete: true});
  const regions = await make('regions', [{ name: 'name', type: 'STRING' }]);
  const companies = await make('companies', [{ name: 'name', type: 'STRING' }]);
  const accounts = await make('accounts', [
    { name: 'name', type: 'STRING', constraints: NOT_INVALID },
    { name: 'slug', type: 'STRING', required: true, uniqueConstraint: true },
    { name: 'region', type: 'LOOKUP', relationshipName: 'Region', relationships: targetOf(regions.id) },
  ]);
  await setDisplayField(request, tenantA, accounts, 'slug');
  const contacts = await make('contacts', [
    { name: 'account', type: 'MASTER_DETAIL', relationshipName: 'Account', relationships: targetOf(accounts.id) },
    { name: 'firstName', type: 'STRING', constraints: NOT_INVALID },
    { name: 'employer', type: 'LOOKUP', relationshipName: 'Employer', relationships: targetOf(companies.id) },
  ]);
  const notes = await make('notes', [
    { name: 'contact', type: 'LOOKUP', relationshipName: 'Contact', relationships: targetOf(contacts.id) },
    { name: 'body', type: 'STRING' },
  ]);
  return { prefix, collections: { regions, companies, accounts, contacts, notes }, records: {}, user: '' };
}

async function deleteFixture(request: APIRequestContext, fx: Fixture | null): Promise<void> {
  if (fx === null) {
    return;
  }
  for (const name of ['notes', 'contacts', 'accounts', 'companies', 'regions'] as FixtureCollection[]) {
    await deleteCollection(request, tenantA, fx.collections[name]);
  }
}

async function seedRow(request: APIRequestContext, fx: Fixture, name: FixtureCollection, attributes: Record<string, unknown>): Promise<string> {
  const collection = fx.collections[name].name;
  const reply = await call(request, tenantA, 'POST', `/api/${collection}`, { body: { data: { type: collection, attributes } } });
  expect(reply.status, `seed ${collection}: ${show(reply)}`).toBe(201);
  const data = reply.body.data;
  if (!isRecord(data)) {
    throw new Error(show(reply));
  }
  if (fx.user === '') {
    fx.user = String((data.attributes as Record<string, unknown>).createdBy);
  }
  return String(data.id);
}

/** Wipes every fixture record, then seeds the golden test's rows one at a time (creation order). */
async function reseed(request: APIRequestContext, fx: Fixture): Promise<void> {
  for (const name of ['notes', 'contacts', 'accounts', 'regions', 'companies'] as FixtureCollection[]) {
    const collection = fx.collections[name].name;
    const list = await call(request, tenantA, 'GET', `/api/${collection}?page[size]=200`);
    expect(list.status, show(list)).toBe(200);
    for (const row of (list.body.data as Array<{ id: string }>) ?? []) {
      const reply = await call(request, tenantA, 'DELETE', `/api/${collection}/${row.id}`);
      expect([204, 404], show(reply)).toContain(reply.status);
    }
  }
  const r: Record<string, string> = {};
  r['reg-1'] = await seedRow(request, fx, 'regions', { name: 'North' });
  r['reg-2'] = await seedRow(request, fx, 'regions', { name: 'South' });
  r['co-1'] = await seedRow(request, fx, 'companies', { name: 'Initech' });
  r['co-2'] = await seedRow(request, fx, 'companies', { name: 'Globex' });
  r['acc-1'] = await seedRow(request, fx, 'accounts', { name: 'Acme', slug: 'acme', region: r['reg-1'] });
  r['acc-2'] = await seedRow(request, fx, 'accounts', { name: 'Beta', slug: 'beta', region: null });
  r['acc-3'] = await seedRow(request, fx, 'accounts', { name: 'Gamma', slug: 'gamma', region: r['reg-2'] });
  r['con-1'] = await seedRow(request, fx, 'contacts', { account: r['acc-1'], firstName: 'Ann', employer: r['co-1'] });
  r['con-2'] = await seedRow(request, fx, 'contacts', { account: r['acc-1'], firstName: 'Bob', employer: null });
  r['con-3'] = await seedRow(request, fx, 'contacts', { account: r['acc-2'], firstName: 'Cid', employer: r['co-2'] });
  r['note-1'] = await seedRow(request, fx, 'notes', { contact: r['con-1'], body: 'hi' });
  r['note-2'] = await seedRow(request, fx, 'notes', { contact: r['con-3'], body: 'yo' });
  fx.records = r;
}

// ==================== Mapping golden <-> live ====================

/** Golden collection name to live name; `nope` gets a unique name no tenant has. */
function names(fx: Fixture): Record<string, string> {
  const out: Record<string, string> = { nope: `${fx.prefix}_nope` };
  for (const [golden, collection] of Object.entries(fx.collections)) {
    out[golden] = collection.name;
  }
  return out;
}

function mapPath(fx: Fixture, path: string): string {
  const n = names(fx);
  return path
    .split('/')
    .map((segment) => n[segment] ?? fx.records[segment] ?? segment)
    .join('/');
}

function mapQuery(fx: Fixture, query: string): string {
  const n = names(fx);
  return query
    .split('&')
    .map((pair) => {
      const fields = /^fields\[(.+)\]=(.*)$/.exec(pair);
      return fields ? `fields[${n[fields[1]] ?? fields[1]}]=${fields[2]}` : pair;
    })
    .join('&');
}

function mapBody(fx: Fixture, body: string): string {
  let out = body;
  for (const map of [fx.records, names(fx)]) {
    for (const [golden, live] of Object.entries(map)) {
      out = out.split(`"${golden}"`).join(`"${live}"`);
    }
  }
  return out;
}

/** A link in canonical form: its path, then its decoded parameters sorted. */
function canonicalLink(link: string): string {
  const url = new URL(link, 'http://link.invalid');
  const params = [...url.searchParams.entries()].map(([k, v]) => `${k}=${v}`).sort();
  return `${url.pathname}?${params.join('&')}`;
}

/**
 * A body in golden terms. Links compare parsed (spec R8 fixes the parameters, not how brackets
 * are percent-encoded).
 */
function normalizeLive(fx: Fixture, body: unknown, extraIds: Record<string, string>): Json {
  const back: Record<string, string> = {};
  for (const [golden, live] of Object.entries({ ...fx.records, ...extraIds })) {
    back[live] = golden;
  }
  const prefix = `${fx.prefix}_`;
  return sortKeys(body as Json, (key, value) => {
    if (key === 'requestId') {
      return '<requestId>';
    }
    if (typeof value !== 'string') {
      return value;
    }
    if (TIMESTAMP.test(value)) {
      return '<ts>';
    }
    if (value === fx.user) {
      return '<user>';
    }
    if (back[value] !== undefined) {
      return back[value];
    }
    let s = value.split(prefix).join('');
    for (const [live, golden] of Object.entries(back)) {
      s = s.split(live).join(golden);
    }
    s = s.split(fx.user).join('<user>');
    return (key === 'self' || key === 'prev' || key === 'next') ? canonicalLink(s) : s;
  });
}

function canonicalLinks(body: Json): Json {
  return sortKeys(body, (key, value) =>
    typeof value === 'string' && (key === 'self' || key === 'prev' || key === 'next') ? canonicalLink(value) : value,
  );
}

// ==================== Kelta Next's edits to the goldens ====================

type Resource = { type?: Json; attributes?: { [key: string]: Json }; relationships?: { [key: string]: Json } };

function isFixture(type: Json | undefined): type is FixtureCollection {
  return typeof type === 'string' && type in FIELDS;
}

function mapResources(body: Json, edit: (resource: Resource) => Resource): Json {
  if (body === null || typeof body !== 'object' || Array.isArray(body)) {
    return body;
  }
  const out: { [key: string]: Json } = { ...body };
  if (Array.isArray(out.data)) {
    out.data = out.data.map((item) => edit(item as Resource) as Json);
  } else if (out.data !== null && typeof out.data === 'object') {
    out.data = edit(out.data as Resource) as Json;
  }
  return sortKeys(out, (_key, value) => value);
}

/** Golden attributes Phase 1 does not serve (spec C25). */
const NOT_SERVED = ['amount', 'amount_currency_code', 'createdGeo', 'updatedGeo', 'recordTypeId', 'secret'];

/** The audit user fields: `LOOKUP`s to `users` (spec p1/03 R2, p1/07 C16), so references too. */
const AUDIT_REFERENCES = ['createdBy', 'updatedBy'];

/**
 * Edit C25 + R7: a live row serves every field of its collection (null when unset), the audit
 * fields, and a `{data: null}` relationship for an unset reference; no CURRENCY, geo or record
 * type attributes. Edit C16 + R7: the audit user fields are reference fields (`LOOKUP` to `users`,
 * spec p1/07 C16), so a row also has `createdBy` and `updatedBy` relationships to its user, which
 * today's user collections lacked (their audit columns had no field rows). Edit C24: no
 * relationship that names no reference field (`owner`, `ignored`). `sparse` keeps the attributes
 * the golden has plus the audit fields, both members (R18).
 */
function knColumns(body: Json, sparse = false): Json {
  return mapResources(body, (resource) => {
    if (!isFixture(resource.type) || resource.attributes === undefined) {
      return resource;
    }
    const type = resource.type;
    const attributes: { [key: string]: Json } = {};
    const keep = sparse ? Object.keys(resource.attributes) : FIELDS[type];
    for (const field of keep) {
      attributes[field] = null;
    }
    Object.assign(attributes, AUDIT);
    for (const [key, value] of Object.entries(resource.attributes)) {
      if (!NOT_SERVED.includes(key)) {
        attributes[key] = value;
      }
    }
    for (const key of NOT_SERVED) {
      delete attributes[key];
    }
    const relationships: { [key: string]: Json } = {};
    for (const ref of AUDIT_REFERENCES) {
      const user = attributes[ref];
      relationships[ref] = { data: user === null ? null : { id: user, type: 'users' } };
    }
    for (const ref of REFERENCES[type]) {
      if (!(ref in attributes)) {
        continue;
      }
      const sent = resource.relationships?.[ref];
      relationships[ref] = sent ?? { data: null };
    }
    const out: Resource = { ...resource, attributes };
    delete out.relationships;
    if (Object.keys(relationships).length > 0) {
      out.relationships = relationships;
    }
    return out;
  });
}

/** Edits the first error of an error document. */
function withError(body: Json, fields: { [key: string]: Json }): Json {
  const errors = (body as { errors: Array<{ [key: string]: Json }> }).errors;
  return sortKeys({ errors: [{ ...errors[0], ...fields }] }, (_key, value) => value);
}

function replaceText(body: Json, from: string, to: string): Json {
  return sortKeys(body, (_key, value) => (typeof value === 'string' ? value.split(from).join(to) : value));
}

// ==================== Replay and compare ====================

interface GoldenRequest {
  readonly method: Method;
  readonly path: string;
  readonly query?: string;
  readonly headers?: Record<string, string>;
  readonly body?: string;
  readonly contentType?: string;
}

interface Expectation {
  /** The expected body in golden terms; default `knColumns(goldenBody(name))`. */
  readonly body?: Json;
  readonly status?: number;
}

function base64url(text: string): string {
  return Buffer.from(text, 'utf8').toString('base64url');
}

/** Sends a golden request with `Accept: *\/*`, as MockMvc sent none. */
async function send(request: APIRequestContext, fx: Fixture, golden: GoldenRequest): Promise<ApiResult> {
  const path = mapPath(fx, golden.path) + (golden.query ? `?${mapQuery(fx, golden.query)}` : '');
  if (golden.body === undefined) {
    return call(request, tenantA, golden.method, path, { accept: '*/*', headers: golden.headers });
  }
  return call(request, tenantA, golden.method, path, {
    accept: '*/*',
    headers: golden.headers,
    raw: mapBody(fx, golden.body),
    contentType: golden.contentType ?? 'application/json',
  });
}

function expectGolden(reply: ApiResult, fx: Fixture, name: string, expectation: Expectation = {}): void {
  const golden = loadGolden(name);
  const status = expectation.status ?? golden.status;
  expect(reply.status, show(reply)).toBe(status);

  // R35, C31: `*/*` answers application/json; a 204 has no body and no Content-Type.
  const contentType = (reply.headers['content-type'] ?? '').split(';')[0].trim();
  expect(contentType || null, 'Content-Type').toBe(status === 204 ? null : 'application/json');
  expect(reply.headers.location, 'Location').toBeUndefined();

  // Edit C4: every answer carries its request id; an error's meta.requestId is that id.
  const requestId = reply.headers['x-request-id'];
  expect(requestId, 'X-Request-Id').toMatch(/^[A-Za-z0-9._-]{1,64}$/);
  const errors = reply.body.errors;
  if (Array.isArray(errors)) {
    for (const error of errors) {
      expect((error as { meta?: { requestId?: unknown } }).meta?.requestId, 'meta.requestId').toBe(requestId);
    }
  }

  // R29 + edit C7: a single-record 200 or 201 carries the ETag of the served updatedAt.
  const data = reply.body.data;
  const etag = reply.headers.etag;
  if ((status === 200 || status === 201) && isRecord(data) && isRecord(data.attributes)) {
    expect(etag, 'ETag').toBe(`"${base64url(String(data.attributes.updatedAt))}"`);
  } else {
    expect(etag, 'ETag').toBeUndefined();
  }

  // A created record's live id reads as the golden's new id (`accounts-new-1`).
  const extraIds: Record<string, string> = {};
  const goldenData = (golden.body as { data?: { id?: unknown } } | null)?.data;
  if (golden.status === 201 && typeof goldenData?.id === 'string' && isRecord(data) && typeof data.id === 'string') {
    extraIds[goldenData.id] = data.id;
  }
  if (status === 204) {
    expect(reply.text).toBe('');
    return;
  }
  const actual = normalizeLive(fx, reply.body, extraIds);
  const expected = canonicalLinks(expectation.body ?? knColumns(goldenBody(name)));
  expect(actual, show(reply)).toEqual(expected);
}

async function replay(request: APIRequestContext, fx: Fixture, name: string, golden: GoldenRequest, expectation: Expectation = {}): Promise<ApiResult> {
  const reply = await send(request, fx, golden);
  expectGolden(reply, fx, name, expectation);
  return reply;
}

/** The headers the golden test's geo(...) helper sends; Phase 1 stamps no geo (C25). */
const GEO_HEADERS = { 'X-Geo-Country': 'PT', 'X-Geo-City': 'Lisbon', 'X-Geo-Lat': '38.72', 'X-Geo-Lon': '-9.14' };
const LOCKED = '{"data":{"attributes":{"name":"Locked"}}}';
const GHOST = '{"data":{"attributes":{"name":"Ghost"}}}';

/** Edit (spec 03 R9): the live validator's message for the pattern constraint. */
const PATTERN_DETAIL = { detail: 'Value does not match required pattern' };

// ==================== The 40 goldens ====================

test.describe('P1.08 router goldens (Kelta Next)', () => {
  gateOnRecordSlices();
  test.skip(sliceBuilt('p2/40'), 'the goldens are Phase 1 shapes; slice p2/40 (JSON:API 1.1) replaces them');

  let fx: Fixture | null = null;

  test.beforeAll(async ({ playwright }) => {
    const context = await playwright.request.newContext();
    try {
      fx = await createFixture(context, uniqueName('acc_p108g'));
    } finally {
      await context.dispose();
    }
  });

  test.beforeEach(async ({ request }) => {
    await reseed(request, live());
  });

  test.afterAll(async ({ playwright }) => {
    const context = await playwright.request.newContext();
    try {
      await deleteFixture(context, fx);
    } finally {
      await context.dispose();
    }
  });

  function live(): Fixture {
    if (fx === null) {
      throw new Error('fixture not created');
    }
    return fx;
  }

  // ---- create ----

  test('create_valid', async ({ request }) => {
    // Unknown attributes are ignored (spec 03 R17); `owner` names no field and is not echoed (C24).
    await replay(request, live(), 'create_valid', {
      method: 'POST',
      path: '/api/accounts',
      headers: GEO_HEADERS,
      body: `{"data":{"type":"accounts","attributes":{"name":"Delta","slug":"delta","secret":"pw",
        "amount":5,"amount_currency_code":"EUR"},
        "relationships":{"region":{"data":{"type":"regions","id":"reg-2"}},
                         "owner":{"data":{"type":"users","id":"user-1"}}}}}`,
    });
  });

  test('create_plain_body', async ({ request }) => {
    await replay(request, live(), 'create_plain_body', { method: 'POST', path: '/api/accounts', body: '{"name":"Plain","slug":"plain"}' });
  });

  test('create_null_relationship', async ({ request }) => {
    await replay(request, live(), 'create_null_relationship', {
      method: 'POST',
      path: '/api/accounts',
      body: `{"data":{"type":"accounts","attributes":{"name":"Eps","slug":"eps"},
        "relationships":{"region":{"data":null},"ignored":{"meta":{}}}}}`,
    });
  });

  test('create_uuid_user_id', async ({ request }) => {
    // R23: the caller's id is stamped, never the X-User-Id it sends (the golden's fake trusted it;
    // both normalize to "<user>").
    await replay(request, live(), 'create_uuid_user_id', {
      method: 'POST',
      path: '/api/accounts',
      headers: { 'X-User-Id': '22222222-2222-2222-2222-222222222222' }, // claim
      body: '{"name":"Zed","slug":"zed"}',
    });
  });

  test('create_validation_error', async ({ request }) => {
    await replay(request, live(), 'create_validation_error', {
      method: 'POST', path: '/api/accounts', body: '{"data":{"type":"accounts","attributes":{"name":"INVALID","slug":"bad"}}}',
    }, { body: withError(goldenBody('create_validation_error'), PATTERN_DETAIL) });
  });

  test('create_duplicate', async ({ request }) => {
    // R26: the validator sees the duplicate before the database (the golden's fake threw 409).
    await replay(request, live(), 'create_duplicate', {
      method: 'POST', path: '/api/accounts', body: '{"data":{"type":"accounts","attributes":{"name":"DUP","slug":"acme"}}}',
    }, {
      status: 400,
      body: withError(goldenBody('create_duplicate'), {
        code: 'unique', detail: 'Value must be unique', status: '400', title: 'Validation Error',
      }),
    });
  });

  test('create_unknown_collection', async ({ request }) => {
    // C1: kn-core answers, as the golden's router did (today the gateway answers instead).
    await replay(request, live(), 'create_unknown_collection', { method: 'POST', path: '/api/nope', body: '{}' });
  });

  test('create_malformed_json', async ({ request }) => {
    await replay(request, live(), 'create_malformed_json', { method: 'POST', path: '/api/accounts', body: '{"data":' });
  });

  test('create_unsupported_media_type', async ({ request }) => {
    // The detail quotes the Content-Type as kn-core received it; a charset the edge adds is
    // stripped before comparing.
    const fixture = live();
    const reply = await send(request, fixture, { method: 'POST', path: '/api/accounts', body: 'name=x', contentType: 'text/plain' });
    const body = reply.body as { errors?: Array<{ detail?: string }> };
    for (const error of body.errors ?? []) {
      error.detail = error.detail?.replace(/;\s*charset=[^']*/i, '');
    }
    expectGolden(reply, fixture, 'create_unsupported_media_type');
  });

  // ---- get ----

  test('get_found', async ({ request }) => {
    await replay(request, live(), 'get_found', { method: 'GET', path: '/api/accounts/acc-1' });
  });

  test('get_not_found_display_lookup', async ({ request }) => {
    await replay(request, live(), 'get_not_found_display_lookup', { method: 'GET', path: '/api/accounts/acc-999' });
  });

  test('get_not_found_uuid', async ({ request }) => {
    await replay(request, live(), 'get_not_found_uuid', { method: 'GET', path: '/api/accounts/00000000-0000-0000-0000-000000000999' });
  });

  test('get_by_display_field', async ({ request }) => {
    await replay(request, live(), 'get_by_display_field', { method: 'GET', path: '/api/accounts/beta' });
  });

  test('get_unknown_collection', async ({ request }) => {
    await replay(request, live(), 'get_unknown_collection', { method: 'GET', path: '/api/nope/x' });
  });

  test('etag_get_uncached', async ({ request }) => {
    await replay(request, live(), 'etag_get_uncached', { method: 'GET', path: '/api/accounts/acc-2' });
  });

  // ---- list ----

  test('list_default', async ({ request }) => {
    await replay(request, live(), 'list_default', { method: 'GET', path: '/api/accounts' });
  });

  test('list_paging', async ({ request }) => {
    await replay(request, live(), 'list_paging', { method: 'GET', path: '/api/accounts', query: 'page[number]=2&page[size]=2' });
  });

  test('list_page_size_clamped', async ({ request }) => {
    await replay(request, live(), 'list_page_size_clamped', { method: 'GET', path: '/api/accounts', query: 'page[size]=500' });
  });

  test('list_sort_desc', async ({ request }) => {
    await replay(request, live(), 'list_sort_desc', { method: 'GET', path: '/api/accounts', query: 'sort=-name' });
  });

  test('list_filter_eq', async ({ request }) => {
    await replay(request, live(), 'list_filter_eq', { method: 'GET', path: '/api/accounts', query: 'filter[name][eq]=Acme' });
  });

  test('list_filter_unknown_field', async ({ request }) => {
    // R16: the engine's message names the collection; C14: the parameter as sent.
    await replay(request, live(), 'list_filter_unknown_field', {
      method: 'GET', path: '/api/accounts', query: 'filter[nope][eq]=x',
    }, {
      body: withError(goldenBody('list_filter_unknown_field'), {
        detail: "Filter field does not exist in collection 'accounts'",
        source: { parameter: 'filter[nope][eq]', pointer: '/data/attributes/nope' },
      }),
    });
  });

  test('list_sparse_fields', async ({ request }) => {
    // R18: the audit attributes come along with the named ones.
    await replay(request, live(), 'list_sparse_fields', {
      method: 'GET', path: '/api/accounts', query: 'fields[accounts]=name,slug',
    }, { body: knColumns(goldenBody('list_sparse_fields'), true) });
  });

  test('list_unknown_collection', async ({ request }) => {
    await replay(request, live(), 'list_unknown_collection', { method: 'GET', path: '/api/nope' });
  });

  // ---- patch and put ----

  test('patch_partial', async ({ request }) => {
    await replay(request, live(), 'patch_partial', {
      method: 'PATCH', path: '/api/accounts/acc-2', body: '{"data":{"type":"accounts","id":"acc-2","attributes":{"slug":"beta-2"}}}',
    });
  });

  test('patch_relationships', async ({ request }) => {
    // C24: `owner` names no field and is not echoed.
    await replay(request, live(), 'patch_relationships', {
      method: 'PATCH',
      path: '/api/accounts/acc-1',
      body: `{"data":{"type":"accounts","id":"acc-1","relationships":{"region":{"data":{"type":"regions","id":"reg-2"}},
        "owner":{"data":{"type":"users","id":"user-2"}}}}}`,
    });
  });

  test('patch_if_match_match', async ({ request }) => {
    const fixture = live();
    const current = await send(request, fixture, { method: 'GET', path: '/api/accounts/acc-1' });
    const etag = current.headers.etag;
    expect(etag, show(current)).toBeTruthy();
    await replay(request, fixture, 'patch_if_match_match', {
      method: 'PATCH', path: '/api/accounts/acc-1', headers: { 'If-Match': etag }, body: LOCKED,
    });
  });

  test('patch_if_match_mismatch', async ({ request }) => {
    await replay(request, live(), 'patch_if_match_mismatch', {
      method: 'PATCH', path: '/api/accounts/acc-1', headers: { 'If-Match': '"stale"' }, body: LOCKED,
    });
  });

  test('patch_if_match_wildcard', async ({ request }) => {
    await replay(request, live(), 'patch_if_match_wildcard', {
      method: 'PATCH', path: '/api/accounts/acc-1', headers: { 'If-Match': '*' }, body: '{"data":{"attributes":{"name":"Any"}}}',
    });
  });

  test('patch_if_match_missing_record', async ({ request }) => {
    await replay(request, live(), 'patch_if_match_missing_record', {
      method: 'PATCH', path: '/api/accounts/acc-404', headers: { 'If-Match': '"stale"' }, body: GHOST,
    });
  });

  test('patch_not_found', async ({ request }) => {
    await replay(request, live(), 'patch_not_found', { method: 'PATCH', path: '/api/accounts/acc-404', body: GHOST });
  });

  test('patch_validation_error', async ({ request }) => {
    await replay(request, live(), 'patch_validation_error', {
      method: 'PATCH', path: '/api/accounts/acc-1', body: '{"data":{"attributes":{"name":"INVALID"}}}',
    }, { body: withError(goldenBody('patch_validation_error'), PATTERN_DETAIL) });
  });

  test('patch_unknown_collection', async ({ request }) => {
    await replay(request, live(), 'patch_unknown_collection', { method: 'PATCH', path: '/api/nope/x', body: '{}' });
  });

  test('put_valid', async ({ request }) => {
    await replay(request, live(), 'put_valid', {
      method: 'PUT',
      path: '/api/accounts/acc-1',
      headers: GEO_HEADERS,
      body: '{"data":{"type":"accounts","id":"acc-1","attributes":{"name":"Acme 2"}}}',
    });
  });

  // ---- delete ----

  test('delete_found', async ({ request }) => {
    const fixture = live();
    await replay(request, fixture, 'delete_found', { method: 'DELETE', path: '/api/accounts/acc-2' });
    // contacts.account is MASTER_DETAIL: acc-2's contact con-3 goes with it.
    const child = await send(request, fixture, { method: 'GET', path: '/api/contacts/con-3' });
    expect(child.status, show(child)).toBe(404);
  });

  test('delete_not_found', async ({ request }) => {
    await replay(request, live(), 'delete_not_found', { method: 'DELETE', path: '/api/accounts/acc-404' });
  });

  test('delete_if_match_mismatch', async ({ request }) => {
    await replay(request, live(), 'delete_if_match_mismatch', {
      method: 'DELETE', path: '/api/accounts/acc-1', headers: { 'If-Match': '"stale"' },
    });
  });

  test('delete_if_match_match', async ({ request }) => {
    const fixture = live();
    const current = await send(request, fixture, { method: 'GET', path: '/api/accounts/acc-3' });
    const etag = current.headers.etag;
    expect(etag, show(current)).toBeTruthy();
    await replay(request, fixture, 'delete_if_match_match', {
      method: 'DELETE', path: '/api/accounts/acc-3', headers: { 'If-Match': etag },
    });
  });

  test('delete_unknown_collection', async ({ request }) => {
    await replay(request, live(), 'delete_unknown_collection', { method: 'DELETE', path: '/api/nope/x' });
  });

  // ---- routing ----

  test('routing_five_segments', async ({ request }) => {
    const fixture = live();
    // No gateway route table: kn-core's router answers for any first segment (C1).
    await replay(request, fixture, 'routing_five_segments', { method: 'GET', path: '/api/a/b/c/d/e' });
    await replay(request, fixture, 'routing_five_segments', { method: 'GET', path: '/api/accounts/b/c/d/e' }, {
      body: replaceText(goldenBody('routing_five_segments'), '/api/a/', '/api/accounts/'),
    });
  });

  test('routing_post_on_record_path', async ({ request }) => {
    await replay(request, live(), 'routing_post_on_record_path', { method: 'POST', path: '/api/accounts/acc-1', body: '{}' });
  });
});
