/**
 * P2.32 — search (kn-dev spec specs/p2/32-search.md; inventory rows `core.search.full-text`,
 * `core.search.search-settings`). P10/09 R11 and R19 define the registered wire IDs of the
 * admin search resources.
 *
 * Kelta Next suite. `GET /api/_search?filter[text]=…&page[size]=…` answers records of any user
 * collection as JSON:API resources of their own type, with `meta.label`. Indexing is a work
 * consumer, so every case waits for the index with `eventually`.
 *
 * Every describe takes `forSlice('p2/32')` (../support/slices.ts): tagged `@p2-32`, skipped until
 * the stack has built the slice.
 *
 * Fixture (each case's own): `<p>_notes` with `title` (STRING, the display field), `body` (TEXT,
 * searchable), `secretly` (STRING, not searchable), `email` (EMAIL, searchable), `phone` (PHONE,
 * searchable), `amount` (INTEGER, searchable, whose type's `search` is `none`).
 *
 * Environment: ../support/records.ts's.
 */
import { expect, test, type APIRequestContext } from '@playwright/test';
import { storedId, wire } from '../../support/wire';
import { eventually } from '../support/collections';
import {
  call,
  createNamedCollection,
  createRecord,
  deleteCollection,
  expectError,
  gateOnRecordSlices,
  patchRecord,
  resourceOf,
  setDisplayField,
  show,
  targetOf,
  tenantA,
  uniqueName,
  type ApiResult,
  type UserCollection,
} from '../support/records';
import { forSlice } from '../support/slices';

interface Hit {
  readonly id: string;
  readonly type: string;
  readonly attributes?: Record<string, unknown>;
  readonly links?: Record<string, unknown>;
  readonly meta?: Record<string, unknown>;
}

function searchPath(text: string, size?: number): string {
  const page = size === undefined ? '' : `&page[size]=${size}`;
  return `/api/_search?filter[text]=${encodeURIComponent(text)}${page}`;
}

function search(request: APIRequestContext, text: string, size?: number): Promise<ApiResult> {
  return call(request, tenantA, 'GET', searchPath(text, size));
}

function hitsOf(result: ApiResult): Hit[] {
  expect(result.status, show(result)).toBe(200);
  expect(Array.isArray(result.body.data), show(result)).toBe(true);
  return result.body.data as unknown as Hit[];
}

async function hitIds(request: APIRequestContext, text: string): Promise<string[]> {
  return hitsOf(await search(request, text, 100)).map((hit) => hit.id);
}

function untilFound(request: APIRequestContext, text: string, id: string): Promise<void> {
  return eventually(`"${text}" finds ${id}`, async () => (await hitIds(request, text)).includes(id));
}

function untilGone(request: APIRequestContext, text: string, id: string): Promise<void> {
  return eventually(`"${text}" no longer finds ${id}`, async () => !(await hitIds(request, text)).includes(id));
}

/** A word no other record holds: letters only, so it survives tokenizing whole. */
function word(): string {
  return `w${uniqueName('').replace(/[^a-z0-9]/gi, '').toLowerCase()}`;
}

async function patchField(
  request: APIRequestContext,
  collection: UserCollection,
  name: string,
  attributes: Record<string, unknown>,
): Promise<void> {
  const id = collection.fieldIds[name];
  const result = await call(request, tenantA, 'PATCH', `/api/fields/${id}`, {
    body: { data: { type: 'fields', id, attributes } },
  });
  expect(result.status, show(result)).toBe(200);
}

async function notes(request: APIRequestContext, display = true): Promise<UserCollection> {
  const collection = await createNamedCollection(request, tenantA, uniqueName('acc_p232_notes'), [
    { name: 'title', type: 'STRING' },
    { name: 'body', type: 'TEXT', searchable: true },
    { name: 'secretly', type: 'STRING' },
    { name: 'email', type: 'EMAIL', searchable: true },
    { name: 'phone', type: 'PHONE', searchable: true },
    { name: 'amount', type: 'INTEGER', searchable: true },
  ]);
  if (display) await setDisplayField(request, tenantA, collection, 'title');
  return collection;
}

async function record(request: APIRequestContext, collection: UserCollection, attributes: Record<string, unknown>): Promise<string> {
  return (await createRecord(request, tenantA, collection.name, attributes)).id;
}

test.describe('P2.32 search', forSlice('p2/32'), () => {
  gateOnRecordSlices();

  test("a hit is the record's own resource with a label", async ({ request }) => {
    const collection = await notes(request);
    try {
      const term = word();
      const id = await record(request, collection, { title: `Quarterly ${term}`, secretly: 'kept out' });
      await untilFound(request, term, id);
      const hit = hitsOf(await search(request, term)).find((candidate) => candidate.id === id);
      expect(hit?.type).toBe(collection.name);
      expect(hit?.attributes).toEqual({ title: `Quarterly ${term}` });
      expect(hit?.meta?.label).toBe(`Quarterly ${term}`);
      expect(String(hit?.links?.self)).toContain(`/api/${collection.name}/${id}`);
      expect(hit?.meta).not.toHaveProperty('rank');
    } finally {
      await deleteCollection(request, tenantA, collection);
    }
  });

  test('the same query gives the same order', async ({ request }) => {
    const collection = await notes(request);
    try {
      const term = word();
      const ids = [
        await record(request, collection, { title: term }),
        await record(request, collection, { title: term }),
        await record(request, collection, { title: term }),
      ];
      for (const id of ids) await untilFound(request, term, id);
      const first = await hitIds(request, term);
      expect(await hitIds(request, term)).toEqual(first);
    } finally {
      await deleteCollection(request, tenantA, collection);
    }
  });

  test('a short query answers no hits', async ({ request }) => {
    for (const text of ['', 'ab', '  ab  ']) {
      expect(hitsOf(await search(request, text))).toEqual([]);
    }
  });

  test('page size defaults and clamps', async ({ request }) => {
    const collection = await notes(request);
    try {
      const term = word();
      const ids: string[] = [];
      for (let index = 0; index < 101; index += 1) ids.push(await record(request, collection, { title: term }));
      await eventually('every record is indexed', async () => hitsOf(await search(request, term, 100)).length === 100);
      expect(hitsOf(await search(request, term))).toHaveLength(20);
      expect(hitsOf(await search(request, term, 5))).toHaveLength(5);
      expect(hitsOf(await search(request, term, 100000))).toHaveLength(100);
    } finally {
      await deleteCollection(request, tenantA, collection);
    }
  });

  test('a searchable field and the display field match; another does not', async ({ request }) => {
    const collection = await notes(request);
    try {
      const [inDisplay, inBody, inPlain] = [word(), word(), word()];
      const number = Date.now() % 1_000_000_000;
      const id = await record(request, collection, { title: inDisplay, body: inBody, secretly: inPlain, amount: number });
      await untilFound(request, inDisplay, id);
      await untilFound(request, inBody, id);
      expect(await hitIds(request, inPlain)).toEqual([]);
      expect(await hitIds(request, String(number))).toEqual([]);
    } finally {
      await deleteCollection(request, tenantA, collection);
    }
  });

  test('system collections are not searched', async ({ request }) => {
    const collection = await notes(request);
    let profileId: string | undefined;
    try {
      // A profile's name is its display field, the one field of a system collection an index would
      // take without `searchable`.
      const term = word();
      const profile = await call(request, tenantA, 'POST', '/api/profiles', {
        body: { data: { type: 'profiles', attributes: { name: term } } },
      });
      expect(profile.status, show(profile)).toBe(201);
      profileId = resourceOf(profile).id;
      const marker = await record(request, collection, { title: term });
      await untilFound(request, term, marker);
      for (const hit of hitsOf(await search(request, term, 100))) expect(hit.type).toBe(collection.name);
    } finally {
      if (profileId !== undefined) await call(request, tenantA, 'DELETE', `/api/profiles/${profileId}`);
      await deleteCollection(request, tenantA, collection);
    }
  });

  test('an update and a delete reach the index', async ({ request }) => {
    const collection = await notes(request);
    try {
      const [before, after] = [word(), word()];
      const id = await record(request, collection, { title: before });
      await untilFound(request, before, id);
      const updated = await patchRecord(request, tenantA, collection.name, id, { title: after });
      expect(updated.status, show(updated)).toBe(200);
      await untilFound(request, after, id);
      await untilGone(request, before, id);
      const removed = await call(request, tenantA, 'DELETE', `/api/${collection.name}/${id}`);
      expect(removed.status, show(removed)).toBe(204);
      await untilGone(request, after, id);
    } finally {
      await deleteCollection(request, tenantA, collection);
    }
  });

  test('turning searchable on finds existing records', async ({ request }) => {
    const collection = await notes(request);
    try {
      const term = word();
      const id = await record(request, collection, { title: 'plain', secretly: term });
      expect(await hitIds(request, term)).toEqual([]);
      await patchField(request, collection, 'secretly', { searchable: true });
      await untilFound(request, term, id);
    } finally {
      await deleteCollection(request, tenantA, collection);
    }
  });

  test('turning searchable off stops matches at once', async ({ request }) => {
    const collection = await notes(request);
    try {
      const term = word();
      const id = await record(request, collection, { title: 'plain', body: term });
      await untilFound(request, term, id);
      await patchField(request, collection, 'body', { searchable: false });
      // The purge commits with the definition, so the answer is immediate on every replica.
      expect(await hitIds(request, term)).toEqual([]);
    } finally {
      await deleteCollection(request, tenantA, collection);
    }
  });

  test('reindex is a resource an admin starts and reads', async ({ request }) => {
    const collection = await notes(request);
    try {
      const term = word();
      const id = await record(request, collection, { title: term });
      await untilFound(request, term, id);
      const started = await call(request, tenantA, 'POST', '/api/admin/search-reindexes', {
        body: { data: { type: 'search-reindexes', attributes: { collection: collection.name } } },
      });
      expect(started.status, show(started)).toBe(202);
      const job = resourceOf(started);
      expect(job.type).toBe('search-reindexes');
      expect(job.id).toMatch(/^sri_[0-9A-Za-z]{22}$/);
      await eventually('the reindex finishes', async () => {
        const read = await call(request, tenantA, 'GET', `/api/admin/search-reindexes/${job.id}`);
        expect(read.status, show(read)).toBe(200);
        const current = resourceOf(read);
        expect(current.id).toBe(job.id);
        return current.attributes.state === 'DONE';
      });
      await untilFound(request, term, id);
      const status = await call(request, tenantA, 'GET', '/api/admin/search-indexes');
      expect(status.status, show(status)).toBe(200);
      const indexId = wire('six', storedId('col', collection.id));
      const row = (status.body.data as unknown as { id: string; type: string; attributes: Record<string, unknown> }[])
        .find((candidate) => candidate.id === indexId);
      expect(row?.type).toBe('search-indexes');
      expect(row?.attributes.collection).toBe(collection.name);
      expect(row?.attributes.indexedRecords).toBe(1);

      const unknown = await call(request, tenantA, 'POST', '/api/admin/search-reindexes', {
        body: { data: { type: 'search-reindexes', attributes: { collection: 'users' } } },
      });
      expect(unknown.status, show(unknown)).toBe(422);
    } finally {
      await deleteCollection(request, tenantA, collection);
    }
  });

  test("today's parameters are refused", async ({ request }) => {
    for (const path of [
      '/api/_search?q=report',
      '/api/_search?filter[text]=report&limit=20',
      '/api/_search?filter[text]=report&page[number]=2',
      '/api/_search?filter[text]=report&sort=id',
      '/api/_search?filter[text]=report&include=owner',
      '/api/_search?filter[text]=report&filter[other]=x',
      '/api/_search',
    ]) {
      expectError(await call(request, tenantA, 'GET', path), 400, 'INVALID_QUERY');
    }
  });

  test('a reference id does not match', async ({ request }) => {
    const target = await notes(request);
    const source = await createNamedCollection(request, tenantA, uniqueName('acc_p232_refs'), [
      { name: 'title', type: 'STRING', searchable: true },
      { name: 'note', type: 'LOOKUP', searchable: true, relationships: targetOf(target.id) },
    ]);
    try {
      const targetId = await record(request, target, { title: word() });
      const term = word();
      const { id } = await createRecord(request, tenantA, source.name, { title: term }, {
        note: { data: { type: target.name, id: targetId } },
      });
      await untilFound(request, term, id);
      expect(await hitIds(request, targetId)).not.toContain(id);
    } finally {
      await deleteCollection(request, tenantA, source);
      await deleteCollection(request, tenantA, target);
    }
  });

  test('terms are ORed and ranked', async ({ request }) => {
    const collection = await notes(request);
    try {
      const [one, two] = [word(), word()];
      const both = await record(request, collection, { title: `${one} ${two}` });
      const single = await record(request, collection, { title: one });
      await untilFound(request, one, both);
      await untilFound(request, one, single);
      const ids = await hitIds(request, `${one} ${two}`);
      expect(ids).toContain(single);
      expect(ids.indexOf(both)).toBeLessThan(ids.indexOf(single));
    } finally {
      await deleteCollection(request, tenantA, collection);
    }
  });

  test('identifiers split on punctuation', async ({ request }) => {
    const collection = await notes(request);
    try {
      const term = word();
      const id = await record(request, collection, { title: `reports/${term}.final-v2` });
      await untilFound(request, term, id);
      await untilFound(request, `${term}.final`, id);
    } finally {
      await deleteCollection(request, tenantA, collection);
    }
  });

  test('the last term is a prefix', async ({ request }) => {
    const collection = await notes(request);
    try {
      const term = word();
      const id = await record(request, collection, { title: term });
      await untilFound(request, term, id);
      await untilFound(request, term.slice(0, -2), id);
      expect(await hitIds(request, `${term.slice(0, -2)} zzzzzzzz`)).not.toContain(id);
      expect(await hitIds(request, `zzzzzzzz ${term.slice(0, 2)}`), 'a two-letter last term is no prefix').not.toContain(id);
    } finally {
      await deleteCollection(request, tenantA, collection);
    }
  });

  test('non-ASCII text is found in any case', async ({ request }) => {
    const collection = await notes(request);
    try {
      const term = word();
      const id = await record(request, collection, { title: `École ${term}` });
      await untilFound(request, term, id);
      await untilFound(request, 'école', id);
      await untilFound(request, 'ÉCOLE', id);
      expect(await hitIds(request, 'cole'), 'a tokenizer that drops non-ASCII would match this').not.toContain(id);
    } finally {
      await deleteCollection(request, tenantA, collection);
    }
  });

  test('a collection with no display field labels hits with the id', async ({ request }) => {
    const collection = await notes(request, false);
    try {
      const term = word();
      const id = await record(request, collection, { body: term, title: 'not a display field' });
      await untilFound(request, term, id);
      const hit = hitsOf(await search(request, term)).find((candidate) => candidate.id === id);
      expect(hit?.meta?.label).toBe(id);
      expect(hit?.attributes ?? {}).toEqual({});
      expect(await hitIds(request, 'not a display')).not.toContain(id);
    } finally {
      await deleteCollection(request, tenantA, collection);
    }
  });

  test('a lookup display field labels the hit with its id', async ({ request }) => {
    const target = await notes(request);
    const source = await createNamedCollection(request, tenantA, uniqueName('acc_p232_owned'), [
      { name: 'owner', type: 'LOOKUP', relationships: targetOf(target.id) },
      { name: 'body', type: 'TEXT', searchable: true },
    ]);
    try {
      await setDisplayField(request, tenantA, source, 'owner');
      const targetId = await record(request, target, { title: word() });
      const term = word();
      const { id } = await createRecord(request, tenantA, source.name, { body: term }, {
        owner: { data: { type: target.name, id: targetId } },
      });
      await untilFound(request, term, id);
      const hit = hitsOf(await search(request, term)).find((candidate) => candidate.id === id);
      expect(hit?.meta?.label).toBe(id);
      expect(hit?.attributes ?? {}).toEqual({});
    } finally {
      await deleteCollection(request, tenantA, source);
      await deleteCollection(request, tenantA, target);
    }
  });

  test('an exact field matches however it was typed', async ({ request }) => {
    const collection = await notes(request);
    try {
      const local = word();
      const digits = String(Date.now()).slice(-7);
      const id = await record(request, collection, {
        title: 'contact',
        email: `${local}@example.com`,
        phone: `+1 (555) ${digits.slice(0, 3)}-${digits.slice(3)}`,
      });
      await untilFound(request, local, id);
      await untilFound(request, `${local}@example.com`, id);
      await untilFound(request, `1555${digits}`, id);
      // Neither piece matches alone: only their concatenation is the stored lexeme.
      await untilFound(request, `15 55${digits}`, id);
    } finally {
      await deleteCollection(request, tenantA, collection);
    }
  });
});
