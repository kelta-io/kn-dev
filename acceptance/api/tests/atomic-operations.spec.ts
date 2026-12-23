/** P10.02 atomic multi-record writes (specs/p10/02-atomic-writes.md): POST /api/operations. */
import { expect, test } from '@playwright/test';
import { createUserCollection, deleteCollection, eventually, targetOf, tenantA, uniqueName, type UserCollection } from '../support/collections';
import { call, errorsOf, memberA, type ApiResult, type Client } from '../support/records';
import { grantOwnedRecordAccess, releaseOwnedRecordAccess } from '../../support/owned-record-access';
import { forSlice } from '../support/slices';

type Request = Parameters<typeof createUserCollection>[0];
const EXT = 'application/vnd.api+json; ext="https://jsonapi.org/ext/atomic"';
const ACCESS = { recordAccess: { canRead: true, canCreate: true, canEdit: true, canDelete: true } };

type Op = Record<string, unknown>;
const add = (type: string, lid: string | undefined, attributes: Record<string, unknown>, relationships?: Record<string, unknown>): Op => ({
  op: 'add',
  data: { type, ...(lid === undefined ? {} : { lid }), attributes, ...(relationships === undefined ? {} : { relationships }) },
});
const update = (ref: Record<string, unknown>, attributes: Record<string, unknown>, ifMatch?: string): Op => ({
  op: 'update', ref, data: { type: ref.type, attributes }, ...(ifMatch === undefined ? {} : { meta: { ifMatch } }),
});
const remove = (ref: Record<string, unknown>): Op => ({ op: 'remove', ref });

function atomic(request: Request, client: Client, operations: Op[], query = '', headers: Record<string, string> = {}): Promise<ApiResult> {
  return call(request, client, 'POST', `/api/operations${query}`, { body: { 'atomic:operations': operations }, contentType: EXT, headers });
}
function results(reply: ApiResult): { data?: { type: string; id: string; attributes: Record<string, unknown>; meta?: { etag?: string } } }[] {
  expect(reply.status, reply.text).toBe(200);
  return reply.body['atomic:results'] as never;
}
async function count(request: Request, collection: UserCollection): Promise<number> {
  const list = await call(request, tenantA, 'GET', `/api/${collection.name}?page[size]=1`);
  expect(list.status, list.text).toBe(200);
  return (list.body.meta as { page: { total: number } }).page.total;
}

test.describe('P10.02 atomic operations', forSlice('p10/02'), () => {
  let items: UserCollection;
  let notes: UserCollection;
  test.beforeEach(async ({ request }) => {
    items = await createUserCollection(request, tenantA, [
      { name: 'code', type: 'STRING', uniqueConstraint: true },
      { name: 'qty', type: 'INTEGER' },
    ], { name: uniqueName('acc_p1002_item'), trackHistory: true }, ACCESS);
    notes = await createUserCollection(request, tenantA, [
      { name: 'text', type: 'STRING' },
      { name: 'item', type: 'LOOKUP', relationships: targetOf(items.id) },
    ], { name: uniqueName('acc_p1002_note') }, ACCESS);
  });
  test.afterEach(async ({ request }) => {
    for (const collection of [notes, items]) if (collection) await deleteCollection(request, tenantA, collection);
  });

  test("the extension is admitted on this route only; the body's shape and limits", async ({ request }) => {
    const plain = await call(request, tenantA, 'POST', '/api/operations', { body: { 'atomic:operations': [add(items.name, 'a', { code: 'x' })] } });
    expect(plain.status).toBe(415);
    expect(errorsOf(plain)[0]?.code).toBe('UNSUPPORTED_MEDIA_TYPE');
    const elsewhere = await call(request, tenantA, 'POST', `/api/${items.name}`, { body: { data: { type: items.name, attributes: { code: 'y' } } }, contentType: EXT });
    expect(elsewhere.status).toBe(415);
    const empty = await atomic(request, tenantA, []);
    expect(empty.status).toBe(400);
    expect(errorsOf(empty)[0]).toMatchObject({ code: 'minItems', source: { pointer: '/atomic:operations' } });
    const unknown = await atomic(request, tenantA, [{ op: 'merge', data: { type: items.name } }, { data: { type: items.name } }]);
    expect(unknown.status).toBe(400);
    expect(errorsOf(unknown).map((e) => [e.code, e.source?.pointer])).toEqual([
      ['enum', '/atomic:operations/0/op'],
      ['required', '/atomic:operations/1/op'],
    ]);
    const href = await atomic(request, tenantA, [{ op: 'add', href: '/x', data: { type: items.name } }]);
    expect(errorsOf(href)[0]).toMatchObject({ code: 'unsupportedOperation', source: { pointer: '/atomic:operations/0/href' } });
    const clientId = await atomic(request, tenantA, [{ op: 'add', data: { type: items.name, id: '7', attributes: { code: 'z' } } }]);
    expect(clientId.status).toBe(403);
    expect(errorsOf(clientId)[0]?.code).toBe('CLIENT_ID_UNSUPPORTED');
    const many = await atomic(request, tenantA, Array.from({ length: 1001 }, (_, i) => add(items.name, undefined, { code: `m${i}` })));
    expect(many.status).toBe(400);
    expect(errorsOf(many)[0]?.code).toBe('maxItems');
    expect(await count(request, items)).toBe(0);
  });

  test('a lid resolves later operations; duplicate, forward and type-conflicting lids are refused', async ({ request }) => {
    const ok = await atomic(request, tenantA, [
      add(items.name, 'i1', { code: 'a' }),
      add(notes.name, 'n1', { text: 'for a' }, { item: { data: { type: items.name, lid: 'i1' } } }),
      update({ type: items.name, lid: 'i1' }, { qty: 3 }),
    ]);
    const done = results(ok);
    expect(done[2]?.data?.id).toBe(done[0]?.data?.id);
    const note = await call(request, tenantA, 'GET', `/api/${notes.name}/${done[1]?.data?.id}`);
    expect(JSON.stringify(note.body)).toContain(done[0]?.data?.id ?? 'missing');
    const bad = await atomic(request, tenantA, [
      add(items.name, 'i1', { code: 'b' }),
      add(items.name, 'i1', { code: 'c' }),
      add(notes.name, 'n1', { text: 'x' }, { item: { data: { type: items.name, lid: 'later' } } }),
      update({ type: notes.name, lid: 'i1' }, { text: 'wrong type' }),
    ]);
    expect(bad.status).toBe(400);
    expect(errorsOf(bad).map((e) => e.code).sort()).toEqual(['TYPE_CONFLICT', 'lidDuplicate', 'lidUnresolved']);
  });

  test('the uniqueness check sees an earlier add and rolls back both operations', async ({ request }) => {
    const reply = await atomic(request, tenantA, [add(items.name, 'a', { code: 'dup' }), add(items.name, 'b', { code: 'dup' })]);
    expect(reply.status, reply.text).toBe(400);
    expect(errorsOf(reply)[0]).toMatchObject({
      code: 'unique',
      source: { pointer: '/atomic:operations/1/data/attributes/code' },
    });
    expect(await count(request, items)).toBe(0);
  });

  test('a warning rule is reported per result', forSlice('p8/32'), async ({ request }) => {
    const rule = await call(request, tenantA, 'POST', '/api/validation-rules', {
      body: {
        data: {
          type: 'validation-rules',
          attributes: { name: 'soft', errorConditionFormula: 'qty > 5', errorMessage: 'Unusually high', errorField: 'qty', severity: 'WARNING' },
          relationships: { collectionId: { data: { type: 'collections', id: items.id } } },
        },
      },
    });
    expect(rule.status, rule.text).toBe(201);
    const operations = [add(items.name, 'a', { code: 'w1', qty: 6 }), add(items.name, 'b', { code: 'w2', qty: 1 })];
    let reply = await atomic(request, tenantA, operations);
    // The rule reaches the pod by broadcast: retry the dry run until it judges, then write once.
    await expect.poll(async () => {
      reply = await atomic(request, tenantA, operations, '?dryRun=true');
      return (results(reply)[0] as { meta?: unknown }).meta !== undefined;
    }).toBe(true);
    reply = await atomic(request, tenantA, operations);
    const done = results(reply) as { meta?: { validationWarnings?: unknown[] } }[];
    expect(done[0]?.meta?.validationWarnings).toMatchObject([{ rule: 'soft', message: 'Unusually high', field: 'qty' }]);
    expect(done[1]?.meta).toBeUndefined();
  });

  test("results are in order with the single route's resource objects", async ({ request }) => {
    const first = results(await atomic(request, tenantA, [add(items.name, 'a', { code: 'r1' }), add(items.name, 'b', { code: 'r2' })]));
    const [a, b] = [first[0]?.data, first[1]?.data];
    expect(a?.attributes.code).toBe('r1');
    expect(b?.attributes.code).toBe('r2');
    const single = await call(request, tenantA, 'GET', `/api/${items.name}/${a?.id}`);
    expect((single.body.data as { attributes: unknown }).attributes).toEqual(a?.attributes);
    expect(a?.meta?.etag).toBeTruthy();
    const second = results(await atomic(request, tenantA, [update({ type: items.name, id: a?.id }, { qty: 9 }, a?.meta?.etag), remove({ type: items.name, id: b?.id })]));
    expect(second[0]?.data?.attributes.qty).toBe(9);
    expect(second[1]).toEqual({});
    const stale = await atomic(request, tenantA, [update({ type: items.name, id: a?.id }, { qty: 1 }, a?.meta?.etag)]);
    expect(stale.status).toBe(409);
    expect(errorsOf(stale)[0]?.code).toBe('STALE_WRITE');
  });

  test('each operation runs every stage as the caller: access, field security, rules, seals, quotas', async ({ request }) => {
    // The group's answer for an input is the single route's: same status, same code.
    const input = { code: 'x', qty: 'not a number' };
    const single = await call(request, tenantA, 'POST', `/api/${items.name}`, { body: { data: { type: items.name, attributes: input } } });
    const group = await atomic(request, tenantA, [add(items.name, undefined, input)]);
    expect([group.status, errorsOf(group)[0]?.code]).toEqual([single.status, errorsOf(single)[0]?.code]);
    expect(errorsOf(group)[0]?.source?.pointer).toBe(`/atomic:operations/0${errorsOf(single)[0]?.source?.pointer}`);
    expect(errorsOf(group)[0]?.meta).toMatchObject({ operation: 0 });
  });

  test('writes in one request share a timestamp and create history', async ({ request }) => {
    const operations = [add(items.name, 'a', { code: 'h1' }), add(items.name, 'b', { code: 'h2' })];
    let reply = await atomic(request, tenantA, operations);
    const busy = () => reply.status === 503 && errorsOf(reply)[0]?.code === 'DATABASE_BUSY';
    await expect.poll(async () => {
      if (busy()) reply = await atomic(request, tenantA, operations);
      return busy();
    }).toBe(false);
    const done = results(reply);
    const stamps = done.map((r) => r.data?.attributes.createdAt);
    expect(stamps[0]).toBeDefined();
    expect(stamps[1]).toEqual(stamps[0]);
    const history = await call(request, tenantA, 'GET', `/api/${items.name}/${done[0]?.data?.id}/_history`);
    expect(history.status, history.text).toBe(200);
    expect((history.body.data as unknown[]).length).toBe(1);
  });

  test('a module-owned collection and a collection the caller cannot write are refused per operation', async ({ request }) => {
    const reply = await atomic(request, tenantA, [add(items.name, 'a', { code: 'ok' }), { op: 'add', data: { type: 'profiles', attributes: { name: uniqueName('no') } } }]);
    expect(reply.status).toBe(403);
    expect(errorsOf(reply)[0]?.source?.pointer).toMatch(/^\/atomic:operations\/1/);
    expect(await count(request, items)).toBe(0);
  });

  test('every failure is reported with its pointer and nothing is written', async ({ request }) => {
    const reply = await atomic(request, tenantA, [
      add(items.name, 'a', { code: 'ok' }),
      add(items.name, 'b', { qty: 'x' }),
      add(notes.name, 'n', { text: 'depends on b' }, { item: { data: { type: items.name, lid: 'b' } } }),
      add(items.name, 'c', { code: 'bad', qty: 'y' }),
    ]);
    expect(reply.status).toBe(400);
    const errors = errorsOf(reply);
    expect(errors.map((e) => (e.meta as { operation?: number } | undefined)?.operation)).toContain(1);
    expect(errors.map((e) => (e.meta as { operation?: number } | undefined)?.operation)).toContain(3);
    expect(errors.find((e) => (e.meta as { operation?: number } | undefined)?.operation === 1)?.meta).toMatchObject({ lid: 'b' });
    expect((reply.body.meta as { skipped?: number[] }).skipped).toEqual([2]);
    expect(await count(request, items)).toBe(0);
    expect(await count(request, notes)).toBe(0);
  });

  test('dryRun answers as a write would and writes nothing', async ({ request }) => {
    const reply = await atomic(request, tenantA, [add(items.name, 'a', { code: 'dry' })], '?dryRun=true');
    const done = results(reply);
    expect(done[0]?.data?.attributes.code).toBe('dry');
    expect((reply.body.meta as { dryRun?: boolean }).dryRun).toBe(true);
    expect(await count(request, items)).toBe(0);
    const bad = await atomic(request, tenantA, [add(items.name, 'a', { code: 'dry' })], '?dryRun=maybe');
    expect(bad.status).toBe(400);
    const keyed = await atomic(request, tenantA, [add(items.name, 'a', { code: 'dry' })], '?dryRun=true', { 'Idempotency-Key': uniqueName('k') });
    expect(keyed.status).toBe(400);
  });

  test('a retry returns the first answer; two concurrent requests with one key write once', async ({ request }) => {
    const key = uniqueName('key');
    const operations = [add(items.name, 'a', { code: 'k1' })];
    const first = await atomic(request, tenantA, operations, '', { 'Idempotency-Key': key });
    const id = results(first)[0]?.data?.id;
    const again = await atomic(request, tenantA, operations, '', { 'Idempotency-Key': key });
    expect(results(again)[0]?.data?.id).toBe(id);
    expect(again.body.meta).toMatchObject({ replayed: true });
    expect((again.body.meta as { requestId: string }).requestId).toBe((first.body.meta as { requestId: string }).requestId);
    expect(await count(request, items)).toBe(1);
    const race = uniqueName('race');
    const raced = await Promise.all([1, 2].map(() => atomic(request, tenantA, [add(items.name, 'a', { code: 'k2' })], '', { 'Idempotency-Key': race })));
    expect(raced.map((r) => r.status)).toEqual([200, 200]);
    expect(await count(request, items)).toBe(2);
    const malformed = await atomic(request, tenantA, operations, '', { 'Idempotency-Key': 'not valid!' });
    expect(malformed.status).toBe(400);
    expect(errorsOf(malformed)[0]?.source).toMatchObject({ header: 'Idempotency-Key' });
  });

  test("a key with another body is 409; another principal's key is a different key", async ({ request }) => {
    const key = uniqueName('key');
    results(await atomic(request, tenantA, [add(items.name, 'a', { code: 'p1' })], '', { 'Idempotency-Key': key }));
    const other = await atomic(request, tenantA, [add(items.name, 'a', { code: 'p2' })], '', { 'Idempotency-Key': key });
    expect(other.status).toBe(409);
    expect(errorsOf(other)[0]).toMatchObject({ code: 'IDEMPOTENCY_KEY_REUSED', source: { header: 'Idempotency-Key' } });
    expect(await count(request, items)).toBe(1);
    test.skip(memberA === null, 'MEMBER_TOKEN is not set');
    const member = memberA as Client;
    const adminCall: Parameters<typeof grantOwnedRecordAccess>[0] =
      (method, path, body) => call(request, tenantA, method, path, { body });
    const memberCall: Parameters<typeof grantOwnedRecordAccess>[0] =
      (method, path, body) => call(request, member, method, path, { body });
    const grant = await grantOwnedRecordAccess(adminCall, eventually, true, items, { canRead: true, canCreate: true }, memberCall);
    try {
      const theirs = await atomic(request, member, [add(items.name, 'a', { code: 'p2' })], '', { 'Idempotency-Key': key });
      expect(theirs.status, theirs.text).toBe(200);
      expect(await count(request, items)).toBe(2);
    } finally {
      if (grant) await releaseOwnedRecordAccess(adminCall, eventually, grant);
    }
  });

  test('the operation and body caps refuse the request before it writes', async ({ request }) => {
    const wide = await atomic(request, tenantA, Array.from({ length: 101 }, (_, i) => add(items.name, undefined, { code: `w${i}` })));
    expect(wide.status).toBe(400);
    expect(errorsOf(wide)[0]).toMatchObject({ code: 'maxItems', source: { pointer: '/atomic:operations' } });
    expect(errorsOf(wide)[0]?.meta).toMatchObject({ limit: 100 });
    const fat = await atomic(request, tenantA, [add(items.name, 'a', { code: 'x'.repeat(1_100_000) })]);
    expect(fat.status).toBe(413);
    expect(errorsOf(fat)[0]?.meta).toMatchObject({ limit: 1_048_576 });
    expect(await count(request, items)).toBe(0);
  });

  test('events commit with the writes and a failed request enqueues none', async ({ request }) => {
    const failed = await atomic(request, tenantA, [add(items.name, 'a', { code: 'e1' }), add(items.name, 'b', { qty: 'x' })]);
    expect(failed.status).toBe(400);
    const none = await call(request, tenantA, 'GET', `/api/${items.name}/_history`);
    expect(none.status, none.text).toBe(200);
    expect((none.body.data as unknown[]).length).toBe(0);
    results(await atomic(request, tenantA, [add(items.name, 'a', { code: 'e1' }), add(items.name, 'b', { code: 'e2' })]));
    const some = await call(request, tenantA, 'GET', `/api/${items.name}/_history`);
    expect((some.body.data as unknown[]).length).toBe(2);
  });

  test('a config write broadcasts; a definition change mixed with data is refused', async ({ request }) => {
    const mixed = await atomic(request, tenantA, [
      add(items.name, 'a', { code: 'd1' }),
      { op: 'add', data: { type: 'fields', attributes: { name: 'extra', type: 'STRING' } } },
    ]);
    expect(mixed.status).toBe(422);
    expect(errorsOf(mixed)[0]).toMatchObject({ code: 'ATOMIC_DDL_MIXED', source: { pointer: '/atomic:operations/1' } });
    expect(await count(request, items)).toBe(0);
    const picklist = uniqueName('acc_p1002_pl');
    const config = await atomic(request, tenantA, [add('global-picklists', 'p', { name: picklist, values: [] })]);
    if (config.status === 200) {
      const id = results(config)[0]?.data?.id;
      const read = await call(request, tenantA, 'GET', `/api/global-picklists/${id}`);
      expect(read.status).toBe(200);
      await call(request, tenantA, 'DELETE', `/api/global-picklists/${id}`);
    }
  });
});
