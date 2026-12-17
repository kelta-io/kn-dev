/**
 * P1.08 — record routes on Kelta Next: identity and tenant checks, routing, tenant isolation,
 * display-field lookup, bodies and content types, audit stamping, media types, the request id,
 * ETags on writes, the permission gate and fresh definitions (spec Request contract steps 2
 * and 7, R2, R3, R5, R6, R20, R21, R23, R33, R35, R36; C1–C4, C7, C8, C21, C31, C34; Q9, Q20).
 * Spec p2/40 changed the bodies (only `{"data": …}`: A7), the media type (always
 * `application/vnd.api+json`: G1, C1), `PUT` (gone: A12), the audit references (relationships:
 * D6) and `_revert` (a `metadata-reverts` resource: A14, C11).
 *
 * Kelta Next suite, Kelta Next only. Status: not yet run (runs when 07 / 08 land). CRUD, the
 * list query, validation and include are record-crud.spec.ts, list-query.spec.ts,
 * validation.spec.ts and include.spec.ts. "a list holds only the tenant's own records" is the
 * former `@contract` case of kn-acceptance's platform/tests/tenant-isolation.spec.ts.
 *
 * Environment (beyond ../support/records.ts): MEMBER_TOKEN for the permission case, TENANT_B_BASE_URL
 * and TENANT_B_TOKEN for the cross-tenant case.
 */
import { expect, test, type APIRequestContext } from '@playwright/test';
import { grantOwnedRecordAccess, releaseOwnedRecordAccess, type FixtureCall } from '../../support/owned-record-access';
import { eventually } from '../support/collections';
import { sliceBuilt } from '../support/slices';
import {
  anonymous,
  call,
  callWithoutContentType,
  createNamedCollection,
  createRecord,
  createRecordFixture,
  deleteCollection,
  deleteRecordFixture,
  errorsOf,
  ETAG,
  expectEnvelope,
  expectError,
  gateOnRecordSlices,
  idsOf,
  isRecord,
  memberA,
  MISSING_ID,
  ownUserId,
  patchRecord,
  postField,
  postRecord,
  relatedIdOf,
  relationshipData,
  resourceOf,
  runsWhen,
  seedRecordFixture,
  show,
  slicesBuilt,
  tenantA,
  tenantB,
  uniqueName,
  WIRE_ID,
  withToken,
  type ApiResult,
  type Client,
  type RecordFixture,
  type Seed,
  type UserCollection,
} from '../support/records';

test.describe('P1.08 record routes (Kelta Next)', () => {
  gateOnRecordSlices();

  let fx: RecordFixture | null = null;
  let seed: Seed = {};
  const made: Array<{ client: Client; collection: UserCollection }> = [];

  test.beforeAll(async ({ playwright }) => {
    const context = await playwright.request.newContext();
    try {
      fx = await createRecordFixture(context, tenantA, uniqueName('acc_p108r'), {canRead: true, canCreate: true, canEdit: true, canDelete: true});
      seed = await seedRecordFixture(context, tenantA, fx);
    } finally {
      await context.dispose();
    }
  });

  test.afterEach(async ({ request }) => {
    for (const { client, collection } of made.reverse()) {
      await deleteCollection(request, client, collection);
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

  async function made1(request: APIRequestContext, client: Client, name: string): Promise<UserCollection> {
    const collection = await createNamedCollection(request, client, name, [{ name: 'title', type: 'STRING' }], true, {canRead: true, canCreate: true, canEdit: true, canDelete: true});
    made.push({ client, collection });
    return collection;
  }

  function errorAnswer(reply: ApiResult, status: number, code: string, detail: string) {
    const error = expectError(reply, status, code);
    expect(error.detail, show(reply)).toBe(detail);
    expectEnvelope(reply);
    return error;
  }

  test('a bad credential is 401', async ({ request }) => {
    // Request contract step 2 (review 2026-11-01, findings 15 and 30). The edge refuses the
    // credential, or kn-core refuses the assertion: either way 401 and nothing is written. An
    // expired assertion cannot be sent from outside the edge; kn-core's integration test
    // `expired_assertion_is_401_on_record_routes` covers it.
    const accounts = fixture().accounts.name;
    const bad = withToken(tenantA, 'kn-acceptance-not-a-credential');
    const slug = uniqueName('s');
    expect((await call(request, bad, 'GET', `/api/${accounts}`)).status).toBe(401);
    const created = await postRecord(request, bad, accounts, { name: 'Bad', slug });
    expect(created.status, show(created)).toBe(401);
    const none = await call(request, tenantA, 'GET', `/api/${accounts}?filter[slug][eq]=${slug}`);
    expect(none.body.data, show(none)).toEqual([]);
  });

  test('an unknown slug is TENANT_NOT_FOUND', async ({ request }) => {
    // Request contract step 2 (finding 15): today's gateway text. The base URL ends with the
    // tenant slug (support.ts); another slug no tenant has takes its place. It must match the slug
    // pattern (no `_`): the edge answers `404 NOT_FOUND` for a segment that cannot be a slug
    // (kn-dev spec p1/10 → Matching 3, 4).
    const slug = uniqueName('nope').replace(/_/g, '-');
    const base = tenantA.base.replace(/\/[^/]+$/, `/${slug}`);
    const reply = await call(request, { ...tenantA, base }, 'GET', `/api/${fixture().accounts.name}`);
    errorAnswer(reply, 404, 'TENANT_NOT_FOUND', `Tenant not found: ${slug}`);
  });

  test('an anonymous caller is 401 on a user collection', async ({ request }) => {
    // C34, Q9 (finding 9): no hook of a user collection admits anonymous callers. The edge or
    // kn-core refuses; nothing is read or written.
    const accounts = fixture().accounts.name;
    const nobody = anonymous;
    const slug = uniqueName('s');
    expect((await call(request, nobody, 'GET', `/api/${accounts}`)).status).toBe(401);
    expect((await call(request, nobody, 'GET', `/api/${accounts}/${seed.acme.id}`)).status).toBe(401);
    expect((await postRecord(request, nobody, accounts, { name: 'Nobody', slug })).status).toBe(401);
    expect((await patchRecord(request, nobody, accounts, seed.acme.id, { score: 0 })).status).toBe(401);
    expect((await call(request, nobody, 'DELETE', `/api/${accounts}/${seed.acme.id}`)).status).toBe(401);
    const acme = await call(request, tenantA, 'GET', `/api/${accounts}/${seed.acme.id}`);
    expect(resourceOf(acme).attributes.score).toBe(10);
    const none = await call(request, tenantA, 'GET', `/api/${accounts}?filter[slug][eq]=${slug}`);
    expect(none.body.data, show(none)).toEqual([]);
  });

  test('a member cannot write setup collections', async ({ request }) => {
    // C34, Q9 (finding 9): `collections` and `fields` carry writePermission
    // [CUSTOMIZE_APPLICATION, MODIFY_ALL_DATA]; a collection definition (spec p2/40, was `_define`)
    // is a create on `collections`.
    if (sliceBuilt('p2/14')) expect(memberA, 'selected P2 fixture requires MEMBER_TOKEN').not.toBeNull();
    else test.skip(memberA === null, 'needs MEMBER_TOKEN');
    const member = memberA as Client;
    const accounts = fixture().accounts;
    const name = uniqueName('acc_p108r_member');
    const collection = { data: { type: 'collections', attributes: { name, displayName: 'Member' } } };
    errorAnswer(await call(request, member, 'POST', '/api/collections', { body: collection }), 403, 'FORBIDDEN',
      'Insufficient permissions for create on collections');
    const definition = { data: { type: 'collection-definitions', attributes: { name, displayName: 'Member', fields: [] } } };
    errorAnswer(await call(request, member, 'POST', '/api/collection-definitions', { body: definition }), 403, 'FORBIDDEN',
      'Insufficient permissions for create on collections');
    errorAnswer(await postField(request, member, accounts.id, { name: 'memberField', type: 'STRING' }), 403, 'FORBIDDEN',
      'Insufficient permissions for create on fields');
    errorAnswer(
      await call(request, member, 'PATCH', `/api/collections/${accounts.id}`, {
        body: { data: { type: 'collections', id: accounts.id, attributes: { displayName: 'Member was here' } } },
      }),
      403, 'FORBIDDEN', 'Insufficient permissions for edit on collections',
    );
    const none = await call(request, tenantA, 'GET', `/api/collections?filter[name][eq]=${name}`);
    expect(none.body.data, show(none)).toEqual([]);

    // Reads of `collections` and records of a user collection need no setup permission.
    expect((await call(request, member, 'GET', `/api/collections/${accounts.id}`)).status).toBe(200);
    const transport = (client: Client): FixtureCall => (method, path, body) =>
      call(request, client, method, path, body === undefined ? {} : { body });
    if (sliceBuilt('p2/14')) {
      expect((await postRecord(request, member, accounts.name, { name: 'Before grant', slug: uniqueName('s') })).status).toBe(403);
    }
    const grant = await grantOwnedRecordAccess(transport(tenantA), eventually, sliceBuilt('p2/14'), accounts,
      { canRead: true, canCreate: true }, transport(member));
    try {
      const record = await postRecord(request, member, accounts.name, { name: 'By member', slug: uniqueName('s') });
      expect(record.status, show(record)).toBe(201);
    } finally {
      if (grant !== undefined) await releaseOwnedRecordAccess(transport(tenantA), eventually, grant);
    }
  });

  test('an inactive collection is 404', async ({ request }) => {
    const collection = await made1(request, tenantA, uniqueName('acc_p108r_off'));
    const record = await createRecord(request, tenantA, collection.name, { title: 'kept' });
    const off = await call(request, tenantA, 'PATCH', `/api/collections/${collection.id}`, {
      body: { data: { type: 'collections', id: collection.id, attributes: { active: false } } },
    });
    expect(off.status, show(off)).toBe(200);

    // At once on every replica (C21), on every record route.
    const detail = `Collection '${collection.name}' not found`;
    const body = { data: { type: collection.name, attributes: { title: 'x' } } };
    errorAnswer(await call(request, tenantA, 'GET', `/api/${collection.name}`), 404, 'NOT_FOUND', detail);
    errorAnswer(await call(request, tenantA, 'POST', `/api/${collection.name}`, { body }), 404, 'NOT_FOUND', detail);
    errorAnswer(await call(request, tenantA, 'GET', `/api/${collection.name}/${record.id}`), 404, 'NOT_FOUND', detail);
    errorAnswer(await call(request, tenantA, 'PATCH', `/api/${collection.name}/${record.id}`, { body }), 404, 'NOT_FOUND', detail);
    errorAnswer(await call(request, tenantA, 'DELETE', `/api/${collection.name}/${record.id}`), 404, 'NOT_FOUND', detail);
  });

  test('an unserved path is 404 and a wrong method 405', async ({ request }) => {
    const accounts = fixture().accounts.name;
    const id = seed.acme.id;

    const deep = `/api/${accounts}/${id}/x/y/z`;
    errorAnswer(await call(request, tenantA, 'GET', deep), 404, 'NOT_FOUND', `No handler for GET ${deep}`);

    const body = { data: { type: accounts, attributes: { name: 'x' } } };
    errorAnswer(await call(request, tenantA, 'POST', `/api/${accounts}/${id}`, { body }), 405, 'METHOD_NOT_ALLOWED',
      'Method POST is not supported for this endpoint');
    errorAnswer(await call(request, tenantA, 'DELETE', `/api/${accounts}`), 405, 'METHOD_NOT_ALLOWED',
      'Method DELETE is not supported for this endpoint');
    errorAnswer(await call(request, tenantA, 'PATCH', `/api/${accounts}`, { body }), 405, 'METHOD_NOT_ALLOWED',
      'Method PATCH is not supported for this endpoint');
    // C3: by path shape, before the collection is resolved.
    const nope = uniqueName('acc_p108_nope');
    expectError(await call(request, tenantA, 'POST', `/api/${nope}/${MISSING_ID}`, { body }), 405, 'METHOD_NOT_ALLOWED');
  });

  test('GET on a write-only static path is 405', async ({ request }) => {
    // C3 (review 2026-11-01, finding 24): the path shape answers 405, never 404, for a method the
    // path does not serve. Phase 2 left no POST-only static path with a GET list
    // (`collection-definitions` lists); the one that remains, `POST /api/formula-checks`, is a
    // transient check that has no GET (spec p2/16 answers `404`), so the static-path case is
    // the unsupported method on `/api/tenants`.
    errorAnswer(await call(request, tenantA, 'DELETE', '/api/tenants'), 405, 'METHOD_NOT_ALLOWED',
      'Method DELETE is not supported for this endpoint');
    expectError(await call(request, tenantA, 'GET', '/api/formula-checks'), 404, 'NOT_FOUND');
  });

  test("another tenant's record is 404", async ({ request }) => {
    test.skip(tenantB === null, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN');
    const b = tenantB as Client;
    const name = uniqueName('acc_p108r_iso');
    const mine = await made1(request, tenantA, name);
    await made1(request, b, name);
    const record = await createRecord(request, tenantA, mine.name, { title: 'A only' });
    const path = `/api/${name}/${record.id}`;

    const notFound = `Record '${record.id}' not found in collection '${name}'`;
    errorAnswer(await call(request, b, 'GET', path), 404, 'NOT_FOUND', notFound);
    errorAnswer(await patchRecord(request, b, name, record.id, { title: 'B was here' }), 404, 'NOT_FOUND', notFound);
    errorAnswer(await call(request, b, 'DELETE', path), 404, 'NOT_FOUND', notFound);
    const listed = await call(request, b, 'GET', `/api/${name}?filter[id][eq]=${record.id}`);
    expect(listed.status, show(listed)).toBe(200);
    expect(listed.body.data).toEqual([]);

    const still = await call(request, tenantA, 'GET', path);
    expect(still.status, show(still)).toBe(200);
    expect(resourceOf(still).attributes.title).toBe('A only');
  });

  test("a list holds only the tenant's own records", async ({ request }) => {
    // R5, R36: two tenants with a collection of the same name; each list holds only its own
    // tenant's records. (kn-acceptance platform/tests/tenant-isolation.spec.ts, ported.)
    test.skip(tenantB === null, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN');
    const b = tenantB as Client;
    const name = uniqueName('acc_p108r_iso');
    await made1(request, tenantA, name);
    await made1(request, b, name);
    const mine = await createRecord(request, tenantA, name, { title: 'A only' });
    const theirs = await createRecord(request, b, name, { title: 'B only' });

    const listA = await call(request, tenantA, 'GET', `/api/${name}?page[size]=200`);
    const listB = await call(request, b, 'GET', `/api/${name}?page[size]=200`);
    expect(listA.status, show(listA)).toBe(200);
    expect(listB.status, show(listB)).toBe(200);
    expect(idsOf(listA)).toEqual([mine.id]);
    expect(idsOf(listB)).toEqual([theirs.id]);
  });

  test('get by display field', async ({ request }) => {
    const f = fixture();
    // R6: slug is required, unique and the display field.
    const found = await call(request, tenantA, 'GET', `/api/${f.accounts.name}/gamma`);
    expect(found.status, show(found)).toBe(200);
    expect(resourceOf(found).id).toBe(seed.gamma.id);
    expect(found.headers.etag).toMatch(ETAG);

    errorAnswer(await call(request, tenantA, 'GET', `/api/${f.accounts.name}/nomatch`), 404, 'NOT_FOUND',
      `Record 'nomatch' not found in collection '${f.accounts.name}'`);
    // No display field: no lookup.
    expectError(await call(request, tenantA, 'GET', `/api/${f.regions.name}/North`), 404, 'NOT_FOUND');
    // Only GET looks up by display field.
    expectError(await patchRecord(request, tenantA, f.accounts.name, 'gamma', { score: 31 }), 404, 'NOT_FOUND');
    expectError(await call(request, tenantA, 'DELETE', `/api/${f.accounts.name}/gamma`), 404, 'NOT_FOUND');
  });

  test('a flat body is 400', async ({ request }) => {
    // spec p2/40 A7, C8: a request document is `{"data": <resource object>}`; the flat body of
    // spec p1/08 R20 is refused, and nothing is written.
    const accounts = fixture().accounts.name;
    const slug = uniqueName('s');
    const created = await call(request, tenantA, 'POST', `/api/${accounts}`, { body: { name: 'Flat', slug, score: 2 } });
    expect(created.status, show(created)).toBe(400);
    expectEnvelope(created);
    expect(idsOf(await call(request, tenantA, 'GET', `/api/${accounts}?filter[slug][eq]=${slug}`))).toEqual([]);

    const patched = await call(request, tenantA, 'PATCH', `/api/${accounts}/${seed.acme.id}`, { body: { score: 3 } });
    expect(patched.status, show(patched)).toBe(400);
    expectEnvelope(patched);
  });

  test('a body that is not an object is 400', async ({ request }) => {
    // R20 (review 2026-11-01, finding 29), as spec p2/40 A7 restates it: a write is a JSON:API
    // document, so a body, or a top-level `data`, that is not an object is not one.
    const accounts = fixture().accounts.name;
    const detail = 'Request body must be a JSON:API document with a data object';
    for (const raw of ['[]', '"text"', '42', 'null', '{"data": []}', '{"data": "x"}']) {
      const reply = await call(request, tenantA, 'POST', `/api/${accounts}`, { raw, contentType: 'application/vnd.api+json' });
      errorAnswer(reply, 400, 'INVALID_PAYLOAD', detail);
    }
    const patched = await call(request, tenantA, 'PATCH', `/api/${accounts}/${seed.acme.id}`, {
      raw: '[{"score": 1}]', contentType: 'application/vnd.api+json',
    });
    errorAnswer(patched, 400, 'INVALID_PAYLOAD', detail);
  });

  test('a write without Content-Type is 415', async () => {
    // R33 (finding 29): today the missing header defaults to JSON. Spec p2/40 rule 2.2: the error
    // points at the header.
    const accounts = fixture().accounts.name;
    const body = JSON.stringify({ data: { type: accounts, attributes: { name: 'Untyped', slug: uniqueName('s') } } });
    const created = await callWithoutContentType(tenantA, 'POST', `/api/${accounts}`, body);
    expect(expectError(created, 415, 'UNSUPPORTED_MEDIA_TYPE').source, show(created)).toEqual({ header: 'Content-Type' });
    expectEnvelope(created);
    const patch = JSON.stringify({ data: { type: accounts, id: seed.acme.id, attributes: { score: 1 } } });
    const patched = await callWithoutContentType(tenantA, 'PATCH', `/api/${accounts}/${seed.acme.id}`, patch);
    expect(expectError(patched, 415, 'UNSUPPORTED_MEDIA_TYPE').source, show(patched)).toEqual({ header: 'Content-Type' });
  });

  test('application/json is not a request media type', async ({ request }) => {
    // spec p2/40 D2, C2: a write in any type but application/vnd.api+json is 415, before the body
    // is read.
    const accounts = fixture().accounts.name;
    const body = { data: { type: accounts, attributes: { name: 'Json', slug: uniqueName('s') } } };
    for (const contentType of ['application/json', 'application/vnd.api+json; charset=utf-8']) {
      const reply = await call(request, tenantA, 'POST', `/api/${accounts}`, { body, contentType });
      expect(expectError(reply, 415, 'UNSUPPORTED_MEDIA_TYPE').source, `${contentType}: ${show(reply)}`).toEqual({ header: 'Content-Type' });
    }
  });

  test('audit fields come from the credential', async ({ request }) => {
    test.skip(!slicesBuilt('06'), runsWhen('06'));
    const accounts = fixture().accounts.name;
    const me = await ownUserId(request, tenantA);
    const spoof = { 'X-User-Id': MISSING_ID };

    // R23: a caller-sent X-User-Id is never stamped. Q20: body audit values are ignored.
    // `createdBy` and `updatedBy` are relationships to `users` (spec p2/40 D6).
    const created = await call(request, tenantA, 'POST', `/api/${accounts}`, {
      headers: spoof,
      body: {
        data: {
          type: accounts,
          attributes: { name: 'Audited', slug: uniqueName('s'), createdAt: '2000-01-01T00:00:00Z' },
        },
      },
    });
    expect(created.status, show(created)).toBe(201);
    const firstResource = resourceOf(created);
    const first = firstResource.attributes;
    expect(relationshipData(firstResource, 'createdBy')).toEqual({ type: 'users', id: me });
    expect(relationshipData(firstResource, 'updatedBy')).toEqual({ type: 'users', id: me });
    expect(first).not.toHaveProperty('createdBy');
    expect(first.createdAt).toBe(first.updatedAt);
    expect(String(first.createdAt).startsWith('2000-')).toBe(false);

    const id = firstResource.id;
    const patched = await patchRecord(request, tenantA, accounts, id,
      { score: 1, createdAt: '2000-01-01T00:00:00Z' }, { headers: spoof });
    expect(patched.status, show(patched)).toBe(200);
    const secondResource = resourceOf(patched);
    const second = secondResource.attributes;
    expect(relatedIdOf(secondResource, 'updatedBy')).toBe(me);
    expect(relatedIdOf(secondResource, 'createdBy')).toBe(me);
    expect(second.createdAt).toBe(first.createdAt);
    expect(Date.parse(String(second.updatedAt))).toBeGreaterThan(Date.parse(String(first.updatedAt)) - 1);
    expect(second.updatedAt).not.toBe(first.updatedAt);
  });

  test('the answer is application/vnd.api+json whatever Accept says', async ({ request }) => {
    // spec p2/40 G1, rule 1, C1 (p1/08 R35's application/json mode is gone): every answer with a
    // body is application/vnd.api+json, with no parameter; an Accept without a JSON:API instance
    // proceeds; one whose every JSON:API instance has a foreign parameter is 406.
    const accounts = fixture().accounts.name;
    const path = `/api/${accounts}/${seed.acme.id}`;
    const typeOf = (reply: ApiResult) => reply.headers['content-type'] ?? '';

    for (const accept of ['application/vnd.api+json', 'application/json', '*/*', 'text/html']) {
      const reply = await call(request, tenantA, 'GET', path, { accept });
      expect(reply.status, `${accept}: ${show(reply)}`).toBe(200);
      expect(typeOf(reply), accept).toBe('application/vnd.api+json');
    }
    const refused = await call(request, tenantA, 'GET', path, { accept: 'application/vnd.api+json; charset=utf-8' });
    expect(expectError(refused, 406, 'NOT_ACCEPTABLE').source, show(refused)).toEqual({ header: 'Accept' });
    // Writes and errors follow the same rule.
    const created = await postRecord(request, tenantA, accounts, { name: 'Typed', slug: uniqueName('s') });
    expect(typeOf(created)).toBe('application/vnd.api+json');
    const missing = await call(request, tenantA, 'GET', `/api/${accounts}/${MISSING_ID}`, { accept: 'application/json' });
    expect(missing.status).toBe(404);
    expect(typeOf(missing)).toBe('application/vnd.api+json');
  });

  test("an unknown collection is kn-core's 404", async ({ request }) => {
    // C1: kn-core answers, not the edge.
    const nope = uniqueName('acc_p108_nope');
    const reply = await call(request, tenantA, 'GET', `/api/${nope}`);
    const error = errorAnswer(reply, 404, 'NOT_FOUND', `Collection '${nope}' not found`);
    expect(error.title).toBe('Not Found');
    expect(error.meta?.path).toBe(`/api/${nope}`);
    expect(Object.keys(error.meta ?? {}).sort()).toEqual(['path', 'requestId']);
  });

  test('a sub-resource path is 404', async ({ request }) => {
    // C2, made permanent by spec p2/03 C13: no sub-resource routes; the parent's to-many
    // relationship links the filtered child list instead (include.spec.ts).
    const f = fixture();
    const children = `/api/${f.accounts.name}/${seed.acme.id}/${f.contacts.name}`;
    errorAnswer(await call(request, tenantA, 'GET', children), 404, 'NOT_FOUND', `No handler for GET ${children}`);
    const child = `${children}/${seed['con-1'].id}`;
    errorAnswer(await call(request, tenantA, 'GET', child), 404, 'NOT_FOUND', `No handler for GET ${child}`);
  });

  test('the request id is in the header and the error', async ({ request }) => {
    // C4: one id per request, on every response and in meta.requestId.
    const accounts = fixture().accounts.name;
    const replies = [
      await call(request, tenantA, 'GET', `/api/${accounts}`),
      await call(request, tenantA, 'GET', `/api/${accounts}/${seed.acme.id}`),
      await postRecord(request, tenantA, accounts, { name: 'Req', slug: uniqueName('s') }),
      await call(request, tenantA, 'GET', `/api/${accounts}/${MISSING_ID}`),
      await call(request, tenantA, 'GET', `/api/${uniqueName('acc_p108_nope')}`),
      await call(request, tenantA, 'GET', `/api/${accounts}/${seed.acme.id}/x/y/z`),
    ];
    const ids = new Set<string>();
    for (const reply of replies) {
      const id = reply.headers['x-request-id'];
      expect(id, show(reply)).toMatch(/^[A-Za-z0-9._-]{1,64}$/);
      ids.add(id);
      if (reply.status >= 400) {
        expectEnvelope(reply);
        for (const error of errorsOf(reply)) {
          expect(error.meta?.requestId, show(reply)).toBe(id);
        }
      }
    }
    expect(ids.size).toBe(replies.length);
    const created = replies[2];
    expect(created.status, show(created)).toBe(201);
    const deleted = await call(request, tenantA, 'DELETE', `/api/${accounts}/${resourceOf(created).id}`);
    expect(deleted.status).toBe(204);
    expect(deleted.headers['x-request-id']).toMatch(/^[A-Za-z0-9._-]{1,64}$/);
  });

  test('write answers carry the new ETag', async ({ request }) => {
    // C7: 201 and 200 single-record answers carry the ETag a GET would give.
    const accounts = fixture().accounts.name;
    const etagOfGet = async (id: string) => (await call(request, tenantA, 'GET', `/api/${accounts}/${id}`)).headers.etag;

    const created = await postRecord(request, tenantA, accounts, { name: 'Tagged', slug: uniqueName('s') });
    expect(created.status, show(created)).toBe(201);
    const id = resourceOf(created).id;
    expect(created.headers.etag).toMatch(ETAG);
    expect(created.headers.etag).toBe(await etagOfGet(id));

    const patched = await patchRecord(request, tenantA, accounts, id, { score: 1 }, { headers: { 'If-Match': created.headers.etag } });
    expect(patched.status, show(patched)).toBe(200);
    expect(patched.headers.etag).not.toBe(created.headers.etag);
    expect(patched.headers.etag).toBe(await etagOfGet(id));

    // spec p2/40 A12, C9: PUT is not a JSON:API method; it is 405 with Allow and changes nothing.
    const put = await patchRecord(request, tenantA, accounts, id, { score: 2 }, { method: 'PUT', headers: { 'If-Match': patched.headers.etag } });
    expectError(put, 405, 'METHOD_NOT_ALLOWED');
    expect(put.headers.allow ?? '', show(put)).toContain('PATCH');
    expect(patched.headers.etag).toBe(await etagOfGet(id));
  });

  test('_revert answers a metadata-reverts resource with the record', async ({ request }) => {
    // C7 (review 2026-11-01, finding 30) and C8 (finding 28): a system record's GET carries its
    // ETag, and `_revert`, a write, answers the ETag that GET gives next. Spec p2/40 A14, C11: the
    // answer is 201 with the `metadata-reverts` resource, the record included with `meta.etag`
    // (the value the ETag header carried), and no Location (no read URL).
    const collection = await made1(request, tenantA, uniqueName('acc_p108r_rev'));
    const path = `/api/collections/${collection.id}`;
    const renamed = await call(request, tenantA, 'PATCH', path, {
      body: { data: { type: 'collections', id: collection.id, attributes: { displayName: 'Acc revert v2' } } },
    });
    expect(renamed.status, show(renamed)).toBe(200);
    const before = await call(request, tenantA, 'GET', path);
    expect(before.status, show(before)).toBe(200);
    expect(before.headers.etag).toMatch(ETAG);

    const reverted = await call(request, tenantA, 'POST', `${path}/_revert`, {
      body: { data: { type: 'metadata-reverts', attributes: { version: 1 } } },
    });
    expect(reverted.status, show(reverted)).toBe(201);
    expect(reverted.headers.location, show(reverted)).toBeUndefined();
    const revert = resourceOf(reverted);
    expect(revert.type).toBe('metadata-reverts');
    expect(revert.attributes.version).toBe(1);
    expect(typeof revert.attributes.newVersion, show(reverted)).toBe('number');
    expect(relationshipData(revert, 'record')).toEqual({ type: 'collections', id: collection.id });
    const included = Array.isArray(reverted.body.included) ? (reverted.body.included as unknown[]) : [];
    const record = included.find((item) => isRecord(item) && item.type === 'collections' && item.id === collection.id);
    expect(record, show(reverted)).toBeDefined();
    const etag = isRecord(record) && isRecord(record.meta) ? record.meta.etag : undefined;
    expect(etag, show(reverted)).toMatch(ETAG);
    expect(etag).not.toBe(before.headers.etag);
    const after = await call(request, tenantA, 'GET', path);
    expect(etag).toBe(after.headers.etag);
    expect(resourceOf(after).attributes.displayName).toBe(`Acc ${collection.name}`);
  });

  test('a new collection and field are served at once', async ({ request }) => {
    // C21: no wait for a broadcast; shows the rule only with two or more replicas behind the edge.
    for (let round = 0; round < 5; round += 1) {
      const collection = await createNamedCollection(request, tenantA, uniqueName('acc_p108r_new'), [{ name: 'title', type: 'STRING' }], false, {canRead: true, canCreate: true, canEdit: true, canDelete: true});
      made.push({ client: tenantA, collection });
      const created = await postRecord(request, tenantA, collection.name, { title: `round ${round}` });
      expect(created.status, show(created)).toBe(201);
      const listed = await call(request, tenantA, 'GET', `/api/${collection.name}`);
      expect(listed.status, show(listed)).toBe(200);

      const added = await postField(request, tenantA, collection.id, { name: 'extra', type: 'INTEGER' });
      expect(added.status, show(added)).toBe(201);
      const id = resourceOf(created).id;
      const patched = await patchRecord(request, tenantA, collection.name, id, { extra: round });
      expect(patched.status, show(patched)).toBe(200);
      const read = await call(request, tenantA, 'GET', `/api/${collection.name}/${id}`);
      expect(resourceOf(read).attributes.extra).toBe(round);
      expect(read.headers.etag).toMatch(ETAG);
      expect(resourceOf(read).id).toMatch(WIRE_ID);
    }
  });
});
