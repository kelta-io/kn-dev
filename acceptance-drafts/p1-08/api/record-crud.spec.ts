/**
 * P1.08 — JSON:API record CRUD, optimistic locking and the error envelope on a user collection
 * (spec R1, R2, R4, R5, R7, R19–R22, R24, R26, R29–R31, R33, R35; C1 status and code).
 *
 * `@contract`: runs on today's Kelta first, then on Kelta Next (spec §6, Q1). Status: not yet
 * run. Destination: kn-acceptance `api/tests/records/` (README.md → Landing).
 *
 * Every case asserts what a client reads: statuses, codes, pointers and the fields it uses,
 * never a whole body (ROADMAP → Acceptance). The collections are fixtures made through the
 * admin API (support.ts), with Phase 1 field types only; only the record calls are the contract.
 * Cases that write make their own records, so the seeded rows stay as seeded.
 */
import { expect, test, type APIRequestContext } from '@playwright/test';
import {
  call,
  createRecord,
  createRecordFixture,
  deleteRecordFixture,
  errorsOf,
  ETAG,
  expectEnvelope,
  expectError,
  HTTP_SLICES,
  isRecord,
  MISSING_ID,
  patchRecord,
  postRecord,
  relationshipData,
  resourceOf,
  runsWhen,
  seedRecordFixture,
  show,
  slicesBuilt,
  tenantA,
  uniqueName,
  type RecordFixture,
  type Resource,
  type Seed,
} from '../support';

const CONTRACT = { tag: '@contract' };

/** The four audit attributes every record serves (spec R7). */
const AUDIT = ['createdAt', 'createdBy', 'updatedAt', 'updatedBy'] as const;

/** A JSON media type: what a client parses an answer by (spec R35). */
const JSON_MEDIA_TYPE = /^application\/(vnd\.api\+)?json\b/i;

test.describe('P1.08 record CRUD', () => {
  test.skip(!slicesBuilt(...HTTP_SLICES), runsWhen(...HTTP_SLICES));

  let fx: RecordFixture | null = null;
  let seed: Seed = {};

  test.beforeAll(async ({ playwright }) => {
    const context = await playwright.request.newContext();
    try {
      fx = await createRecordFixture(context, tenantA, uniqueName('acc_p108c'));
      seed = await seedRecordFixture(context, tenantA, fx);
    } finally {
      await context.dispose();
    }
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
  async function newAccount(request: APIRequestContext, attributes: Record<string, unknown> = {}): Promise<Resource> {
    const slug = uniqueName('s');
    return createRecord(request, tenantA, fixture().accounts.name, { name: 'Fresh', slug, ...attributes });
  }

  async function getRecord(request: APIRequestContext, collection: string, id: string) {
    return call(request, tenantA, 'GET', `/api/${collection}/${id}`);
  }

  test('create, read, update and delete a record', CONTRACT, async ({ request }) => {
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
    expect((await getRecord(request, accounts, id)).body.data).toMatchObject({ attributes: { score: 2 } });

    const deleted = await call(request, tenantA, 'DELETE', `/api/${accounts}/${id}`);
    expect(deleted.status, show(deleted)).toBe(204);
    expect((await getRecord(request, accounts, id)).status).toBe(404);
  });

  test('an unknown collection is 404 on every record route', CONTRACT, async ({ request }) => {
    // C1: the detail, title and meta differ between the stacks; status and code do not.
    const nope = uniqueName('acc_p108_nope');
    const body = { data: { type: nope, attributes: { name: 'x' } } };
    const replies = [
      await call(request, tenantA, 'GET', `/api/${nope}`),
      await call(request, tenantA, 'POST', `/api/${nope}`, { body }),
      await call(request, tenantA, 'GET', `/api/${nope}/${MISSING_ID}`),
      await call(request, tenantA, 'PUT', `/api/${nope}/${MISSING_ID}`, { body }),
      await call(request, tenantA, 'PATCH', `/api/${nope}/${MISSING_ID}`, { body }),
      await call(request, tenantA, 'DELETE', `/api/${nope}/${MISSING_ID}`),
    ];
    for (const reply of replies) {
      expectError(reply, 404, 'NOT_FOUND');
    }
  });

  test('PUT is a partial update', CONTRACT, async ({ request }) => {
    const accounts = fixture().accounts.name;
    const account = await newAccount(request, { name: 'Before', score: 5, active: true });

    const put = await patchRecord(request, tenantA, accounts, account.id, { name: 'After' }, { method: 'PUT' });
    expect(put.status, show(put)).toBe(200);
    const after = resourceOf(put).attributes;
    expect(after.name).toBe('After');
    expect(after.slug).toBe(account.attributes.slug);
    expect(after.score).toBe(5);
    expect(after.active).toBe(true);
  });

  test('get by id answers the record with an ETag', CONTRACT, async ({ request }) => {
    const accounts = fixture().accounts.name;
    const read = await getRecord(request, accounts, seed.acme.id);
    expect(read.status, show(read)).toBe(200);
    const resource = resourceOf(read);
    expect(resource.id).toBe(seed.acme.id);
    expect(resource.type).toBe(accounts);
    expect(resource.attributes.name).toBe('Acme');

    // R29: an opaque quoted tag, stable while the record is unchanged, new after a write.
    const etag = read.headers.etag;
    expect(etag, show(read)).toMatch(ETAG);
    expect((await getRecord(request, accounts, seed.acme.id)).headers.etag).toBe(etag);

    const account = await newAccount(request);
    const before = (await getRecord(request, accounts, account.id)).headers.etag;
    expect(before).toMatch(ETAG);
    const patched = await patchRecord(request, tenantA, accounts, account.id, { score: 7 });
    expect(patched.status, show(patched)).toBe(200);
    const after = (await getRecord(request, accounts, account.id)).headers.etag;
    expect(after).toMatch(ETAG);
    expect(after).not.toBe(before);
  });

  test('a missing id is 404', CONTRACT, async ({ request }) => {
    expectError(await getRecord(request, fixture().accounts.name, MISSING_ID), 404, 'NOT_FOUND');
  });

  test('a record serves every field, references twice', CONTRACT, async ({ request }) => {
    const f = fixture();
    const acme = resourceOf(await getRecord(request, f.accounts.name, seed.acme.id));
    for (const name of ['name', 'slug', 'score', 'active', 'opened', 'region', ...AUDIT]) {
      expect(acme.attributes, `attribute ${name}`).toHaveProperty(name);
    }
    expect(acme.attributes.score).toBe(10);
    expect(acme.attributes.active).toBe(true);
    expect(String(acme.attributes.opened).slice(0, 10)).toBe('2026-01-15');
    for (const time of ['createdAt', 'updatedAt'] as const) {
      expect(Number.isFinite(Date.parse(String(acme.attributes[time]))), `${time} = ${String(acme.attributes[time])}`).toBe(true);
    }
    expect(typeof acme.attributes.createdBy).toBe('string');

    // A reference field: its id in attributes and as relationships.<field>.data.
    expect(acme.attributes.region).toBe(seed['reg-1'].id);
    expect(relationshipData(acme, 'region')).toEqual({ type: f.regions.name, id: seed['reg-1'].id });

    // An unset value is null, in attributes and in relationships.
    const beta = resourceOf(await getRecord(request, f.accounts.name, seed.beta.id));
    expect(beta.attributes.score).toBeNull();
    expect(beta.attributes.opened).toBeNull();
    expect(beta.attributes.region).toBeNull();
    expect(relationshipData(beta, 'region')).toBeNull();
  });

  test('create answers 201 with the stored record', CONTRACT, async ({ request }) => {
    const accounts = fixture().accounts.name;
    const slug = uniqueName('s');
    const sent = { name: 'Made', slug, score: 3, active: false, opened: '2026-04-30' };

    // R19: a client id is replaced.
    const created = await call(request, tenantA, 'POST', `/api/${accounts}`, {
      body: { data: { type: accounts, id: MISSING_ID, attributes: sent } },
    });
    expect(created.status, show(created)).toBe(201);
    const resource = resourceOf(created);
    expect(resource.id).not.toBe(MISSING_ID);
    expect(resource.type).toBe(accounts);
    expect(resource.attributes).toMatchObject({ name: 'Made', slug, score: 3, active: false });
    expect(String(resource.attributes.opened).slice(0, 10)).toBe('2026-04-30');
    expect(resource.attributes.createdAt).toBe(resource.attributes.updatedAt);
    expect(resource.attributes.createdBy).toBe(resource.attributes.updatedBy);

    const read = resourceOf(await getRecord(request, accounts, resource.id));
    for (const name of ['name', 'slug', 'score', 'active', 'opened', 'region', ...AUDIT]) {
      expect(read.attributes[name], `attribute ${name}`).toEqual(resource.attributes[name]);
    }
  });

  test('data.type is not checked', CONTRACT, async ({ request }) => {
    // Review 2026-11-01, finding 30 (R19): the path names the collection, not `data.type`.
    const accounts = fixture().accounts.name;
    const created = await call(request, tenantA, 'POST', `/api/${accounts}`, {
      body: { data: { type: 'not-this-collection', attributes: { name: 'Typed', slug: uniqueName('s') } } },
    });
    expect(created.status, show(created)).toBe(201);
    expect(resourceOf(created).type).toBe(accounts);
  });

  test('create with a null relationship stores null', CONTRACT, async ({ request }) => {
    // Review 2026-11-01, finding 8 (R20; golden `create_null_relationship`).
    const f = fixture();
    const created = await postRecord(
      request, tenantA, f.accounts.name,
      { name: 'Unlinked', slug: uniqueName('s') },
      { region: { data: null } },
    );
    expect(created.status, show(created)).toBe(201);
    const read = resourceOf(await getRecord(request, f.accounts.name, resourceOf(created).id));
    expect(read.attributes.region).toBeNull();
    expect(relationshipData(read, 'region')).toBeNull();
  });

  test('relationships set and clear a reference', CONTRACT, async ({ request }) => {
    const f = fixture();
    const region = (id: string) => ({ region: { data: { type: f.regions.name, id } } });

    const created = await postRecord(request, tenantA, f.accounts.name, { name: 'Linked', slug: uniqueName('s') }, region(seed['reg-2'].id));
    expect(created.status, show(created)).toBe(201);
    const id = resourceOf(created).id;
    let read = resourceOf(await getRecord(request, f.accounts.name, id));
    expect(read.attributes.region).toBe(seed['reg-2'].id);
    expect(relationshipData(read, 'region')).toEqual({ type: f.regions.name, id: seed['reg-2'].id });

    const moved = await patchRecord(request, tenantA, f.accounts.name, id, {}, { relationships: region(seed['reg-1'].id) });
    expect(moved.status, show(moved)).toBe(200);
    read = resourceOf(await getRecord(request, f.accounts.name, id));
    expect(read.attributes.region).toBe(seed['reg-1'].id);

    const cleared = await patchRecord(request, tenantA, f.accounts.name, id, {}, { relationships: { region: { data: null } } });
    expect(cleared.status, show(cleared)).toBe(200);
    read = resourceOf(await getRecord(request, f.accounts.name, id));
    expect(read.attributes.region).toBeNull();
    expect(relationshipData(read, 'region')).toBeNull();
  });

  test('PATCH changes only what it sends', CONTRACT, async ({ request }) => {
    const accounts = fixture().accounts.name;
    const account = await newAccount(request, { name: 'Keep', score: 4, active: true, opened: '2026-05-01' });

    const patched = await patchRecord(request, tenantA, accounts, account.id, { score: 9 });
    expect(patched.status, show(patched)).toBe(200);
    const answer = resourceOf(patched);
    expect(answer.id).toBe(account.id);
    // The answer is the whole stored record.
    expect(answer.attributes).toMatchObject({ name: 'Keep', slug: account.attributes.slug, score: 9, active: true });
    expect(String(answer.attributes.opened).slice(0, 10)).toBe('2026-05-01');
    expect(answer.attributes.createdAt).toBe(account.attributes.createdAt);

    const read = resourceOf(await getRecord(request, accounts, account.id));
    expect(read.attributes).toMatchObject({ name: 'Keep', score: 9, active: true });
  });

  test('PATCH of a missing id is 404', CONTRACT, async ({ request }) => {
    const reply = await patchRecord(request, tenantA, fixture().accounts.name, MISSING_ID, { score: 1 });
    expectError(reply, 404, 'NOT_FOUND');
  });

  test('DELETE is 204 and the record is gone', CONTRACT, async ({ request }) => {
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

  test('DELETE of a missing id is 404', CONTRACT, async ({ request }) => {
    expectError(await call(request, tenantA, 'DELETE', `/api/${fixture().accounts.name}/${MISSING_ID}`), 404, 'NOT_FOUND');
  });

  test('a validation error points at the field', CONTRACT, async ({ request }) => {
    const accounts = fixture().accounts.name;

    // name refuses exactly "INVALID" (support.ts NOT_INVALID); nothing is stored.
    const slug = uniqueName('s');
    const refused = await postRecord(request, tenantA, accounts, { name: 'INVALID', slug });
    const error = expectError(refused, 400, 'pattern');
    expect(error.source?.pointer).toBe('/data/attributes/name');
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
    const pointers = errorsOf(missing).map((e) => e.source?.pointer);
    expect(pointers, show(missing)).toContain('/data/attributes/slug');
  });

  test('a duplicate unique value is refused', CONTRACT, async ({ request }) => {
    const accounts = fixture().accounts.name;
    const duplicate = await postRecord(request, tenantA, accounts, { name: 'Copy', slug: 'acme' });
    // R26: the validator sees the duplicate first (spec 03 R15).
    expect(expectError(duplicate, 400, 'unique').source?.pointer).toBe('/data/attributes/slug');

    // On update the record itself does not count; another record's value does.
    const account = await newAccount(request);
    const same = await patchRecord(request, tenantA, accounts, account.id, { slug: account.attributes.slug });
    expect(same.status, show(same)).toBe(200);
    const taken = await patchRecord(request, tenantA, accounts, account.id, { slug: 'beta' });
    expect(expectError(taken, 400, 'unique').source?.pointer).toBe('/data/attributes/slug');
  });

  test('If-Match: current passes, stale is 409, star and blank skip', CONTRACT, async ({ request }) => {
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

    const put = await patchRecord(request, tenantA, accounts, account.id, { score: 98 }, { method: 'PUT', headers: { 'If-Match': first } });
    expectError(put, 409, 'STALE_WRITE');
    expect(resourceOf(await getRecord(request, accounts, account.id)).attributes.score).toBe(3);
  });

  test('stale If-Match with an invalid body is 409', CONTRACT, async ({ request }) => {
    // Review 2026-11-01, finding 21 (R30): 404, then 409, then validation. The client reloads
    // before it fixes fields.
    const accounts = fixture().accounts.name;
    const account = await newAccount(request);
    const first = (await getRecord(request, accounts, account.id)).headers.etag;
    expect((await patchRecord(request, tenantA, accounts, account.id, { score: 1 })).status).toBe(200);
    const stale = await patchRecord(request, tenantA, accounts, account.id, { name: 'INVALID' }, { headers: { 'If-Match': first } });
    expectError(stale, 409, 'STALE_WRITE');
    expect(resourceOf(await getRecord(request, accounts, account.id)).attributes.name).toBe('Fresh');
  });

  test('If-Match on a missing record is 404', CONTRACT, async ({ request }) => {
    const accounts = fixture().accounts.name;
    const etag = (await getRecord(request, accounts, seed.acme.id)).headers.etag;
    const patched = await patchRecord(request, tenantA, accounts, MISSING_ID, { score: 1 }, { headers: { 'If-Match': etag } });
    expectError(patched, 404, 'NOT_FOUND');
    const deleted = await call(request, tenantA, 'DELETE', `/api/${accounts}/${MISSING_ID}`, { headers: { 'If-Match': etag } });
    expectError(deleted, 404, 'NOT_FOUND');
  });

  test('DELETE with a stale If-Match keeps the record', CONTRACT, async ({ request }) => {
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

  test('every error has the envelope', CONTRACT, async ({ request }) => {
    const accounts = fixture().accounts.name;
    const account = await newAccount(request);
    const stale = '"stale"';
    const replies = [
      await getRecord(request, accounts, MISSING_ID),
      await postRecord(request, tenantA, accounts, { name: 'INVALID', slug: uniqueName('s') }),
      await patchRecord(request, tenantA, accounts, account.id, { score: 1 }, { headers: { 'If-Match': stale } }),
      await call(request, tenantA, 'GET', `/api/${accounts}?filter[nope][eq]=1`),
      await call(request, tenantA, 'GET', `/api/${accounts}?sort=nope`),
      await call(request, tenantA, 'POST', `/api/${accounts}`, { raw: '{"data": ', contentType: 'application/vnd.api+json' }),
      await call(request, tenantA, 'POST', `/api/${accounts}`, { raw: 'name=x', contentType: 'text/plain' }),
    ];
    for (const reply of replies) {
      expect(reply.status, show(reply)).toBeGreaterThanOrEqual(400);
      expectEnvelope(reply);
    }
    // An error with a source names it; one without names the path.
    const missing = errorsOf(replies[0])[0];
    expect(missing.source).toBeUndefined();
    expect(String(missing.meta?.path)).toContain(`/api/${accounts}/${MISSING_ID}`);
    expect(errorsOf(replies[1])[0].source?.pointer).toBe('/data/attributes/name');
  });

  test('answers are a JSON media type', CONTRACT, async ({ request }) => {
    // Review 2026-11-01, finding 8 (R35): 200, 201 and error answers.
    const accounts = fixture().accounts.name;
    const replies = [
      await call(request, tenantA, 'GET', `/api/${accounts}`),
      await getRecord(request, accounts, seed.acme.id),
      await postRecord(request, tenantA, accounts, { name: 'Media', slug: uniqueName('s') }),
      await getRecord(request, accounts, MISSING_ID),
      await postRecord(request, tenantA, accounts, { name: 'INVALID', slug: uniqueName('s') }),
    ];
    expect(replies.map((reply) => reply.status)).toEqual([200, 200, 201, 404, 400]);
    for (const reply of replies) {
      expect(reply.headers['content-type'] ?? '', show(reply)).toMatch(JSON_MEDIA_TYPE);
    }
  });

  test('malformed JSON is 400', CONTRACT, async ({ request }) => {
    const accounts = fixture().accounts.name;
    const reply = await call(request, tenantA, 'POST', `/api/${accounts}`, { raw: '{"data": {"attributes": ', contentType: 'application/vnd.api+json' });
    expectError(reply, 400, 'INVALID_PAYLOAD');
    const patched = await call(request, tenantA, 'PATCH', `/api/${accounts}/${seed.acme.id}`, { raw: 'not json', contentType: 'application/json' });
    expectError(patched, 400, 'INVALID_PAYLOAD');
  });

  test('a non-JSON content type is 415', CONTRACT, async ({ request }) => {
    const accounts = fixture().accounts.name;
    const body = JSON.stringify({ data: { type: accounts, attributes: { name: 'Typed', slug: uniqueName('s') } } });
    const reply = await call(request, tenantA, 'POST', `/api/${accounts}`, { raw: body, contentType: 'text/plain' });
    expectError(reply, 415, 'UNSUPPORTED_MEDIA_TYPE');
    // Both JSON media types are accepted.
    const json = await call(request, tenantA, 'POST', `/api/${accounts}`, {
      raw: JSON.stringify({ data: { type: accounts, attributes: { name: 'Plain', slug: uniqueName('s') } } }),
      contentType: 'application/json',
    });
    expect(json.status, show(json)).toBe(201);
    expect(isRecord(json.body.data)).toBe(true);
  });
});
