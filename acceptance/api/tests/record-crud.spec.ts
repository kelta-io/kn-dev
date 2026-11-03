/**
 * P1.08 — JSON:API record CRUD, optimistic locking and the error envelope on a user collection
 * (kn-dev spec p1/08 R1, R5, R19–R21, R24, R26, R29, R30; C1's status and code), and each basic
 * field type through a record (spec p1/07 R14).
 *
 * Kelta Next suite. The former `@contract` cases of kn-acceptance's
 * api/tests/records/record-crud.spec.ts and api/tests/user-collection-storage.spec.ts › each basic
 * type round-trips through a record, ported with Kelta Next's shape only (kn-dev spec
 * ops/acceptance-in-kn-dev.md §4). Not ported from record-crud.spec.ts (the router goldens of
 * router-golden.spec.ts and the cases of records.spec.ts cover their jobs): PUT as a partial
 * update, get by id with an ETag, a missing id, every field served, a null relationship, PATCH as
 * a partial update, PATCH and DELETE of a missing id, the error envelope, the JSON media type and
 * the 415.
 *
 * Every case waits for 07 / 08 (gateOnRecordSlices). The record fixture (../support/records.ts) is
 * made once for the file; the cases that write make their own records, so the seeded rows stay as
 * seeded. Environment: see ../support/records.ts.
 */
import { expect, test, type APIRequestContext } from '@playwright/test';
import {
  call,
  createNamedCollection,
  createRecord,
  createRecordFixture,
  deleteCollection,
  deleteRecordFixture,
  errorsOf,
  ETAG,
  expectError,
  expectSameInstant,
  gateOnRecordSlices,
  MISSING_ID,
  patchRecord,
  postRecord,
  relationshipData,
  resourceOf,
  resourcesOf,
  seedRecordFixture,
  show,
  tenantA,
  uniqueName,
  type ApiResult,
  type RecordFixture,
  type Resource,
  type Seed,
  type UserCollection,
} from '../support/records';

test.describe('P1.08 record CRUD', () => {
  gateOnRecordSlices();

  let fx: RecordFixture | null = null;
  let seed: Seed = {};
  const made: UserCollection[] = [];

  test.beforeAll(async ({ playwright }) => {
    test.setTimeout(180_000);
    const context = await playwright.request.newContext();
    try {
      fx = await createRecordFixture(context, tenantA, uniqueName('acc_p108c'), {canRead: true, canCreate: true, canEdit: true, canDelete: true});
      seed = await seedRecordFixture(context, tenantA, fx);
    } finally {
      await context.dispose();
    }
  });

  test.afterEach(async ({ request }) => {
    for (const collection of made.reverse()) {
      await deleteCollection(request, tenantA, collection);
    }
    made.length = 0;
  });

  test.afterAll(async ({ playwright }) => {
    const context = await playwright.request.newContext();
    try {
      await deleteRecordFixture(context, tenantA, fx);
    } finally {
      await context.dispose();
    }
  });

  function fixture(): RecordFixture {
    if (fx === null) {
      throw new Error('fixture not created');
    }
    return fx;
  }

  /** A fresh account with a slug no other case uses. */
  function newAccount(request: APIRequestContext, attributes: Record<string, unknown> = {}): Promise<Resource> {
    return createRecord(request, tenantA, fixture().accounts.name, { name: 'Fresh', slug: uniqueName('s'), ...attributes });
  }

  function getRecord(request: APIRequestContext, collection: string, id: string): Promise<ApiResult> {
    return call(request, tenantA, 'GET', `/api/${collection}/${id}`);
  }

  test('create, read, update and delete a record', async ({ request }) => {
    // R1, R5
    const accounts = fixture().accounts.name;
    const slug = uniqueName('s');

    const created = await postRecord(request, tenantA, accounts, { name: 'Round', slug, score: 1 });
    expect(created.status, show(created)).toBe(201);
    const id = resourceOf(created).id;

    const read = await getRecord(request, accounts, id);
    expect(read.status, show(read)).toBe(200);
    expect(resourceOf(read).attributes.slug).toBe(slug);

    const updated = await patchRecord(request, tenantA, accounts, id, { score: 2 });
    expect(updated.status, show(updated)).toBe(200);
    expect(resourceOf(await getRecord(request, accounts, id)).attributes.score).toBe(2);

    const deleted = await call(request, tenantA, 'DELETE', `/api/${accounts}/${id}`);
    expect(deleted.status, show(deleted)).toBe(204);
    expect((await getRecord(request, accounts, id)).status).toBe(404);
  });

  test('an unknown collection is 404 on every record route', async ({ request }) => {
    // C1: status and code on every route (records.spec.ts › an unknown collection is kn-core's 404
    // checks the whole entry on GET).
    const nope = uniqueName('acc_p108_nope');
    const body = { data: { type: nope, attributes: { name: 'x' } } };
    const replies = [
      await call(request, tenantA, 'GET', `/api/${nope}`),
      await call(request, tenantA, 'POST', `/api/${nope}`, { body }),
      await call(request, tenantA, 'GET', `/api/${nope}/${MISSING_ID}`),
      await call(request, tenantA, 'PATCH', `/api/${nope}/${MISSING_ID}`, { body }),
      await call(request, tenantA, 'DELETE', `/api/${nope}/${MISSING_ID}`),
    ];
    for (const reply of replies) {
      expectError(reply, 404, 'NOT_FOUND');
    }
  });

  test('create answers 201 with the stored record', async ({ request }) => {
    const accounts = fixture().accounts.name;
    const slug = uniqueName('s');
    const sent = { name: 'Made', slug, score: 3, active: false, opened: '2026-04-30' };

    // R19; spec p2/40 A8: a client id is 403 CLIENT_ID_UNSUPPORTED and nothing is written.
    const withId = await call(request, tenantA, 'POST', `/api/${accounts}`, {
      body: { data: { type: accounts, id: MISSING_ID, attributes: sent } },
    });
    expectError(withId, 403, 'CLIENT_ID_UNSUPPORTED');
    expect((await getRecord(request, accounts, MISSING_ID)).status).toBe(404);

    const created = await call(request, tenantA, 'POST', `/api/${accounts}`, {
      body: { data: { type: accounts, attributes: sent } },
    });
    expect(created.status, show(created)).toBe(201);
    const resource = resourceOf(created);
    expect(resource.type).toBe(accounts);
    // spec p2/40 A11: Location is the resource's links.self.
    const self = (created.body.data as { links?: { self?: unknown } }).links?.self;
    expect(created.headers.location, show(created)).toBe(self);
    // A DATE is served as `YYYY-MM-DD` (spec p1/08 → Values).
    expect(resource.attributes).toMatchObject({ name: 'Made', slug, score: 3, active: false, opened: '2026-04-30' });
    expect(resource.attributes.createdAt).toBe(resource.attributes.updatedAt);
    // References are relationships only (spec p2/40 D6).
    expect(relationshipData(resource, 'createdBy')).toEqual(relationshipData(resource, 'updatedBy'));
    expect(relationshipData(resource, 'region')).toBeNull();

    // The answer is what a read gives: the same values, a time as the same instant (spec C32).
    const read = resourceOf(await getRecord(request, accounts, resource.id));
    for (const name of ['name', 'slug', 'score', 'active', 'opened']) {
      expect(read.attributes[name], `attribute ${name}`).toEqual(resource.attributes[name]);
    }
    for (const name of ['region', 'createdBy', 'updatedBy']) {
      expect(read.attributes, `${name} is a relationship only`).not.toHaveProperty(name);
      expect(relationshipData(read, name), `relationship ${name}`).toEqual(relationshipData(resource, name));
    }
    for (const time of ['createdAt', 'updatedAt']) {
      expectSameInstant(read.attributes[time], resource.attributes[time], `attribute ${time}`);
    }
  });

  test('a data.type other than the collection is 409', async ({ request }) => {
    // spec p2/40 A8, A9, R10, R11: `data.type` must be the collection's (409 TYPE_CONFLICT); a
    // PATCH's `data.id` must be the URL's (409 ID_CONFLICT) and is required (400). Nothing is written.
    const accounts = fixture().accounts.name;
    const slug = uniqueName('s');
    const created = await call(request, tenantA, 'POST', `/api/${accounts}`, {
      body: { data: { type: 'not-this-collection', attributes: { name: 'Typed', slug } } },
    });
    expectError(created, 409, 'TYPE_CONFLICT');
    expect(resourcesOf(await call(request, tenantA, 'GET', `/api/${accounts}?filter[slug][eq]=${slug}`))).toEqual([]);

    const path = `/api/${accounts}/${seed.acme.id}`;
    const patch = (data: Record<string, unknown>) => call(request, tenantA, 'PATCH', path, { body: { data } });
    expectError(await patch({ type: 'not-this-collection', id: seed.acme.id, attributes: { score: 99 } }), 409, 'TYPE_CONFLICT');
    expectError(await patch({ type: accounts, id: MISSING_ID, attributes: { score: 99 } }), 409, 'ID_CONFLICT');
    expect((await patch({ type: accounts, attributes: { score: 99 } })).status).toBe(400);
    expect(resourceOf(await getRecord(request, accounts, seed.acme.id)).attributes.score).not.toBe(99);
  });

  test('a reference sent as an attribute is 400', async ({ request }) => {
    // spec p2/40 D6, A10: a reference field is a relationship only; linkage needs `type` and `id`.
    const f = fixture();
    const asAttribute = await postRecord(request, tenantA, f.accounts.name, { name: 'Attr', slug: uniqueName('s'), region: seed['reg-1'].id });
    expect(asAttribute.status, show(asAttribute)).toBe(400);
    expect(errorsOf(asAttribute).map((e) => e.source), show(asAttribute)).toContainEqual({ pointer: '/data/attributes/region' });
    const noType = await postRecord(request, tenantA, f.accounts.name, { name: 'NoType', slug: uniqueName('s') }, {
      region: { data: { id: seed['reg-1'].id } },
    });
    expect(noType.status, show(noType)).toBe(400);
    expect(errorsOf(noType).map((e) => e.source?.pointer), show(noType)).toContain('/data/relationships/region/data');
  });

  test('relationships set and clear a reference', async ({ request }) => {
    // R20; spec p2/40 D6: a reference is served as relationships.<field>.data only.
    const f = fixture();
    const region = (id: string) => ({ region: { data: { type: f.regions.name, id } } });

    const created = await postRecord(request, tenantA, f.accounts.name, { name: 'Linked', slug: uniqueName('s') }, region(seed['reg-2'].id));
    expect(created.status, show(created)).toBe(201);
    const id = resourceOf(created).id;
    let read = resourceOf(await getRecord(request, f.accounts.name, id));
    expect(read.attributes).not.toHaveProperty('region');
    expect(relationshipData(read, 'region')).toEqual({ type: f.regions.name, id: seed['reg-2'].id });

    const moved = await patchRecord(request, tenantA, f.accounts.name, id, {}, { relationships: region(seed['reg-1'].id) });
    expect(moved.status, show(moved)).toBe(200);
    read = resourceOf(await getRecord(request, f.accounts.name, id));
    expect(relationshipData(read, 'region')).toEqual({ type: f.regions.name, id: seed['reg-1'].id });

    const cleared = await patchRecord(request, tenantA, f.accounts.name, id, {}, { relationships: { region: { data: null } } });
    expect(cleared.status, show(cleared)).toBe(200);
    read = resourceOf(await getRecord(request, f.accounts.name, id));
    expect(relationshipData(read, 'region')).toBeNull();
  });

  test('DELETE is 204 and the record is gone', async ({ request }) => {
    const accounts = fixture().accounts.name;
    const account = await newAccount(request);
    const deleted = await call(request, tenantA, 'DELETE', `/api/${accounts}/${account.id}`);
    expect(deleted.status, show(deleted)).toBe(204);
    expect(deleted.text).toBe('');
    expectError(await getRecord(request, accounts, account.id), 404, 'NOT_FOUND');

    const list = await call(request, tenantA, 'GET', `/api/${accounts}?filter[id][eq]=${account.id}`);
    expect(list.status, show(list)).toBe(200);
    expect(list.body.data).toEqual([]);
  });

  test('a validation error points at the field', async ({ request }) => {
    // R24
    const accounts = fixture().accounts.name;

    // name refuses exactly "INVALID" (NOT_INVALID); nothing is stored.
    const slug = uniqueName('s');
    const refused = await postRecord(request, tenantA, accounts, { name: 'INVALID', slug });
    expect(expectError(refused, 400, 'pattern').source?.pointer).toBe('/data/attributes/name');
    const none = await call(request, tenantA, 'GET', `/api/${accounts}?filter[slug][eq]=${slug}`);
    expect(none.body.data, show(none)).toEqual([]);

    // The same on update; the record keeps its value.
    const account = await newAccount(request);
    const patched = await patchRecord(request, tenantA, accounts, account.id, { name: 'INVALID' });
    expect(expectError(patched, 400, 'pattern').source?.pointer).toBe('/data/attributes/name');
    expect(resourceOf(await getRecord(request, accounts, account.id)).attributes.name).toBe('Fresh');

    // A required field left out.
    const missing = await postRecord(request, tenantA, accounts, { name: 'No slug' });
    expect(missing.status, show(missing)).toBe(400);
    expect(errorsOf(missing).map((e) => e.source?.pointer), show(missing)).toContain('/data/attributes/slug');
  });

  test('a duplicate unique value is refused', async ({ request }) => {
    const accounts = fixture().accounts.name;
    const duplicate = await postRecord(request, tenantA, accounts, { name: 'Copy', slug: 'acme' });
    // R26: the validator sees the duplicate first (spec p1/03 R15).
    expect(expectError(duplicate, 400, 'unique').source?.pointer).toBe('/data/attributes/slug');

    // On update the record itself does not count; another record's value does.
    const account = await newAccount(request);
    const same = await patchRecord(request, tenantA, accounts, account.id, { slug: account.attributes.slug });
    expect(same.status, show(same)).toBe(200);
    const taken = await patchRecord(request, tenantA, accounts, account.id, { slug: 'beta' });
    expect(expectError(taken, 400, 'unique').source?.pointer).toBe('/data/attributes/slug');
  });

  test('If-Match: current passes, stale is 409, star and blank skip', async ({ request }) => {
    // R29, R30
    const accounts = fixture().accounts.name;
    const account = await newAccount(request, { score: 0 });
    const first = (await getRecord(request, accounts, account.id)).headers.etag;
    expect(first).toMatch(ETAG);

    const current = await patchRecord(request, tenantA, accounts, account.id, { score: 1 }, { headers: { 'If-Match': first } });
    expect(current.status, show(current)).toBe(200);

    // `first` is now stale: 409, and nothing is written.
    const stale = await patchRecord(request, tenantA, accounts, account.id, { score: 99 }, { headers: { 'If-Match': first } });
    expectError(stale, 409, 'STALE_WRITE');
    expect(resourceOf(await getRecord(request, accounts, account.id)).attributes.score).toBe(1);

    // A value that is no ETag at all is stale too.
    const junk = await patchRecord(request, tenantA, accounts, account.id, { score: 99 }, { headers: { 'If-Match': '"stale"' } });
    expectError(junk, 409, 'STALE_WRITE');

    const star = await patchRecord(request, tenantA, accounts, account.id, { score: 2 }, { headers: { 'If-Match': '*' } });
    expect(star.status, show(star)).toBe(200);
    const blank = await patchRecord(request, tenantA, accounts, account.id, { score: 3 }, { headers: { 'If-Match': '' } });
    expect(blank.status, show(blank)).toBe(200);
    expect(resourceOf(await getRecord(request, accounts, account.id)).attributes.score).toBe(3);
  });

  test('stale If-Match with an invalid body is 409', async ({ request }) => {
    // R30 (review 2026-11-01, finding 21): 404, then 409, then validation. The client reloads
    // before it fixes fields.
    const accounts = fixture().accounts.name;
    const account = await newAccount(request);
    const first = (await getRecord(request, accounts, account.id)).headers.etag;
    expect((await patchRecord(request, tenantA, accounts, account.id, { score: 1 })).status).toBe(200);
    const stale = await patchRecord(request, tenantA, accounts, account.id, { name: 'INVALID' }, { headers: { 'If-Match': first } });
    expectError(stale, 409, 'STALE_WRITE');
    expect(resourceOf(await getRecord(request, accounts, account.id)).attributes.name).toBe('Fresh');
  });

  test('If-Match on a missing record is 404', async ({ request }) => {
    // R30
    const accounts = fixture().accounts.name;
    const etag = (await getRecord(request, accounts, seed.acme.id)).headers.etag;
    const patched = await patchRecord(request, tenantA, accounts, MISSING_ID, { score: 1 }, { headers: { 'If-Match': etag } });
    expectError(patched, 404, 'NOT_FOUND');
    const deleted = await call(request, tenantA, 'DELETE', `/api/${accounts}/${MISSING_ID}`, { headers: { 'If-Match': etag } });
    expectError(deleted, 404, 'NOT_FOUND');
  });

  test('DELETE with a stale If-Match keeps the record', async ({ request }) => {
    // R29, R30
    const accounts = fixture().accounts.name;
    const account = await newAccount(request);
    const first = (await getRecord(request, accounts, account.id)).headers.etag;
    expect((await patchRecord(request, tenantA, accounts, account.id, { score: 1 })).status).toBe(200);

    const stale = await call(request, tenantA, 'DELETE', `/api/${accounts}/${account.id}`, { headers: { 'If-Match': first } });
    expectError(stale, 409, 'STALE_WRITE');
    expect((await getRecord(request, accounts, account.id)).status).toBe(200);

    const current = (await getRecord(request, accounts, account.id)).headers.etag;
    const deleted = await call(request, tenantA, 'DELETE', `/api/${accounts}/${account.id}`, { headers: { 'If-Match': current } });
    expect(deleted.status, show(deleted)).toBe(204);
  });

  test('malformed JSON is 400', async ({ request }) => {
    // R20
    const accounts = fixture().accounts.name;
    const reply = await call(request, tenantA, 'POST', `/api/${accounts}`, {
      raw: '{"data": {"attributes": ',
      contentType: 'application/vnd.api+json',
    });
    expectError(reply, 400, 'INVALID_PAYLOAD');
    const patched = await call(request, tenantA, 'PATCH', `/api/${accounts}/${seed.acme.id}`, {
      raw: 'not json',
      contentType: 'application/vnd.api+json',
    });
    expectError(patched, 400, 'INVALID_PAYLOAD');
  });

  test('each basic type round-trips through a record', async ({ request }) => {
    // spec p1/07 R14: the column of each basic type keeps the value a client sent.
    const collection = await createNamedCollection(request, tenantA, uniqueName('acc_p107_types'), [
      { name: 'title', type: 'STRING' },
      { name: 'body', type: 'TEXT' },
      { name: 'count', type: 'INTEGER' },
      { name: 'big', type: 'LONG' },
      { name: 'ratio', type: 'DOUBLE' },
      { name: 'flag', type: 'BOOLEAN' },
      { name: 'day', type: 'DATE' },
      { name: 'at', type: 'DATETIME' },
      { name: 'meta', type: 'JSON' },
    ], true, {canRead: true, canCreate: true, canEdit: true, canDelete: true});
    made.push(collection);

    const values = {
      title: 'Grüße ✓ — "quoted"',
      body: 'x'.repeat(5000),
      count: 2147483647,
      big: 9007199254740991,
      ratio: 0.125,
      flag: true,
      day: '2026-03-01',
      at: '2026-03-01T12:34:56Z',
      meta: { list: [1, 'two', null], nested: { yes: true } },
    };
    const created = await postRecord(request, tenantA, collection.name, values);
    expect(created.status, show(created)).toBe(201);

    const read = await getRecord(request, collection.name, resourceOf(created).id);
    expect(read.status, show(read)).toBe(200);
    const got = resourceOf(read).attributes;
    expect(got.title).toBe(values.title);
    expect(got.body).toBe(values.body);
    expect(got.count).toBe(values.count);
    expect(got.big).toBe(values.big);
    expect(got.ratio).toBe(values.ratio);
    expect(got.flag).toBe(values.flag);
    // A DATE is served as `YYYY-MM-DD`, a DATETIME as RFC 3339 UTC (spec p1/08 → Values, C32).
    expect(got.day).toBe(values.day);
    expectSameInstant(got.at, values.at, 'at');
    expect(got.meta).toEqual(values.meta);
  });
});
