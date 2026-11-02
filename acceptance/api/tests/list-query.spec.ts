/**
 * P1.08 — the list query rules Kelta Next changes on purpose (spec R12's collation, R14a, C9,
 * C10, C12–C14, C16, C17, C29, C33).
 *
 * Kelta Next suite, Kelta Next only. Status: not yet run (runs when 07 / 08 land). The list
 * query's contract cases are ../../../api/tests/records/list-query.spec.ts.
 *
 * Uses the read-only record fixture of the contract list-query spec (../support/records.ts), plus a
 * `texts` collection whose labels hold LIKE wildcards.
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
  expectError,
  gateOnRecordSlices,
  idsOf,
  KN_PHASE,
  labelsOf,
  linksOf,
  metaOf,
  resourceOf,
  resourcesOf,
  seedRecordFixture,
  show,
  tenantA,
  uniqueName,
  type ApiResult,
  type RecordFixture,
  type Seed,
  type UserCollection,
} from '../support/records';

const AUDIT = ['createdAt', 'createdBy', 'updatedAt', 'updatedBy'];

/** Text labels with LIKE wildcards, and look-alikes a wildcard would also match. */
const TEXTS = ['50% off', '500 off', 'a_b', 'axb', 'back\\slash', 'backslash'] as const;

test.describe('P1.08 list query (Kelta Next)', () => {
  gateOnRecordSlices();

  let fx: RecordFixture | null = null;
  let seed: Seed = {};
  let texts: UserCollection | null = null;
  const textIds = new Map<string, string>();

  test.beforeAll(async ({ playwright }) => {
    const context = await playwright.request.newContext();
    try {
      const prefix = uniqueName('acc_p108k');
      fx = await createRecordFixture(context, tenantA, prefix);
      seed = await seedRecordFixture(context, tenantA, fx);
      texts = await createNamedCollection(context, tenantA, `${prefix}_texts`, [{ name: 'label', type: 'STRING' }]);
      for (const label of TEXTS) {
        textIds.set((await createRecord(context, tenantA, texts.name, { label })).id, label);
      }
    } finally {
      await context.dispose();
    }
  });

  test.afterAll(async ({ playwright }) => {
    const context = await playwright.request.newContext();
    try {
      if (texts !== null) {
        await deleteCollection(context, tenantA, texts.id);
      }
      await deleteRecordFixture(context, tenantA, fx);
    } finally {
      await context.dispose();
    }
  });

  function accounts(): string {
    if (fx === null) {
      throw new Error('fixture not created');
    }
    return fx.accounts.name;
  }

  async function list(request: APIRequestContext, collection: string, query: string): Promise<ApiResult> {
    const reply = await call(request, tenantA, 'GET', `/api/${collection}?${query}`);
    expect(reply.status, `?${query}: ${show(reply)}`).toBe(200);
    return reply;
  }

  async function textLabels(request: APIRequestContext, query: string): Promise<string[]> {
    if (texts === null) {
      throw new Error('fixture not created');
    }
    const reply = await list(request, texts.name, query);
    return idsOf(reply).map((id) => textIds.get(id) ?? id).sort();
  }

  test('ties keep a stable order across pages', async ({ request }) => {
    // C9: `id` ascending is the last sort key, so equal `active` values page deterministically.
    const byId = (labels: string[]) => labels.map((label) => seed[label].id).sort();
    const expected = [...byId(['beta', 'acmelabs']), ...byId(['acme', 'gamma'])];

    const whole = idsOf(await list(request, accounts(), 'sort=active'));
    expect(whole).toEqual(expected);

    const paged: string[] = [];
    for (let page = 1; page <= 4; page += 1) {
      paged.push(...idsOf(await list(request, accounts(), `sort=active&page[size]=1&page[number]=${page}`)));
    }
    expect(paged).toEqual(expected);

    const descending = idsOf(await list(request, accounts(), 'sort=-active'));
    expect(descending).toEqual([...byId(['acme', 'gamma']), ...byId(['beta', 'acmelabs'])]);
  });

  test('text operators match % and _ literally', async ({ request }) => {
    // C10: today `50%` and `a_b` are LIKE patterns and match the look-alikes too.
    expect(await textLabels(request, 'filter[label][contains]=50%25')).toEqual(['50% off']);
    expect(await textLabels(request, 'filter[label][starts]=50%25')).toEqual(['50% off']);
    expect(await textLabels(request, 'filter[label][contains]=_')).toEqual(['a_b']);
    expect(await textLabels(request, 'filter[label][ends]=_b')).toEqual(['a_b']);
    expect(await textLabels(request, 'filter[label][icontains]=A_B')).toEqual(['a_b']);
    expect(await textLabels(request, 'filter[label][istarts]=%25')).toEqual([]);
    expect(await textLabels(request, `filter[label][contains]=${encodeURIComponent('\\')}`)).toEqual(['back\\slash']);
    expect(await textLabels(request, `filter[label][iends]=${encodeURIComponent('K\\SLASH')}`)).toEqual(['back\\slash']);
  });

  test('a filter value of the wrong type is 400 without database detail', async ({ request }) => {
    // C12, C29: checked before SQL; no sqlState, no PostgreSQL text.
    const cases: ReadonlyArray<readonly [string, string]> = [
      ['filter[score][eq]=abc', 'score'],
      ['filter[score][gt]=1.5x', 'score'],
      ['filter[active][eq]=maybe', 'active'],
      ['filter[opened][eq]=2026-13-45', 'opened'],
      ['filter[opened][gte]=yesterday', 'opened'],
      ['filter[createdAt][gt]=noon', 'createdAt'],
      ['filter[score][in]=1,two', 'score'],
    ];
    for (const [query, field] of cases) {
      const reply = await call(request, tenantA, 'GET', `/api/${accounts()}?${query}`);
      const error = expectError(reply, 400, 'INVALID_QUERY');
      expect(error.source?.pointer, query).toBe(`/data/attributes/${field}`);
      expect(error.detail, query).toContain(field);
      expect(error.meta ?? {}, query).not.toHaveProperty('sqlState');
      expect(reply.text, query).not.toMatch(/ERROR:|SQLSTATE|invalid input syntax|operator does not exist/i);
    }
  });

  test('isnull takes true, false, 1 and 0 only', async ({ request }) => {
    // C13 (review 2026-11-01, finding 6): in any case and trimmed. Today `1` and a padded
    // ` true` mean "is not null", and so does every other value.
    const isNull = ['beta'];
    const notNull = ['acme', 'gamma', 'acmelabs'];
    expect(labelsOf(await list(request, accounts(), 'filter[score][isnull]=1'), seed)).toEqual(isNull);
    expect(labelsOf(await list(request, accounts(), 'filter[score][isnull]=%20true'), seed)).toEqual(isNull);
    expect(labelsOf(await list(request, accounts(), 'filter[score][isnull]=TRUE'), seed)).toEqual(isNull);
    expect(labelsOf(await list(request, accounts(), 'filter[score][isnull]=0'), seed)).toEqual(notNull);
    expect(labelsOf(await list(request, accounts(), 'filter[score][isnull]=False'), seed)).toEqual(notNull);
    for (const value of ['yes', '', '2']) {
      const reply = await call(request, tenantA, 'GET', `/api/${accounts()}?filter[score][isnull]=${value}`);
      expect(expectError(reply, 400, 'INVALID_QUERY').source?.parameter, `isnull=${value}`).toBe('filter[score][isnull]');
    }
  });

  test('an operator that does not fit the type is 400', async ({ request }) => {
    // R14a (review 2026-11-01, finding 2): checked against the operator and type matrix before
    // SQL. Today these reach the database.
    const cases: ReadonlyArray<readonly [string, string, string]> = [
      ['filter[score][contains]=1', 'filter[score][contains]', 'score'],
      ['filter[active][gt]=false', 'filter[active][gt]', 'active'],
      ['filter[id][gt]=00000000-0000-4000-8000-000000000000', 'filter[id][gt]', 'id'],
    ];
    for (const [query, parameter, field] of cases) {
      const reply = await call(request, tenantA, 'GET', `/api/${accounts()}?${query}`);
      const error = expectError(reply, 400, 'INVALID_QUERY');
      expect(error.source?.parameter, query).toBe(parameter);
      expect(error.source?.pointer, query).toBe(`/data/attributes/${field}`);
      expect(reply.text, query).not.toMatch(/ERROR:|SQLSTATE|operator does not exist/i);
    }
  });

  test('include is 400 in Phase 1', async ({ request }) => {
    // C33 (review 2026-11-01, finding 3): include is served from Phase 2.
    test.skip(KN_PHASE >= 2, 'include is served from Phase 2 (core.query.includes)');
    const paths = [`/api/${accounts()}?include=region`, `/api/${accounts()}/${seed.acme.id}?include=region`];
    for (const path of paths) {
      const reply = await call(request, tenantA, 'GET', path);
      const error = expectError(reply, 400, 'INVALID_QUERY');
      expect(error.source?.parameter, path).toBe('include');
      expect(error.detail, path).toBe('include is not supported yet');
    }
  });

  test('parameter errors name the parameter', async ({ request }) => {
    // C14: `source.parameter` as sent, next to today's pointer.
    const cases: ReadonlyArray<readonly [string, string, string | undefined]> = [
      ['filter[nope][eq]=1', 'filter[nope][eq]', '/data/attributes/nope'],
      ['filter[nope]=1', 'filter[nope]', '/data/attributes/nope'],
      ['filter[slug][like]=a', 'filter[slug][like]', undefined],
      ['filter[score][eq]=abc', 'filter[score][eq]', '/data/attributes/score'],
      ['sort=slug,-nope', 'sort', '/data/attributes/nope'],
      [`fields[${accounts()}]=nope`, `fields[${accounts()}]`, '/data/attributes/nope'],
    ];
    for (const [query, parameter, pointer] of cases) {
      const reply = await call(request, tenantA, 'GET', `/api/${accounts()}?${query}`);
      const error = expectError(reply, 400, 'INVALID_QUERY');
      expect(error.source?.parameter, query).toBe(parameter);
      if (pointer !== undefined) {
        expect(error.source?.pointer, query).toBe(pointer);
      }
      expect(error.meta?.requestId, query).toBeTruthy();
    }
  });

  test('get by id applies sparse fieldsets like the list', async ({ request }) => {
    // C16: today GET by id drops the audit attributes and ignores unknown names.
    const plain = await call(request, tenantA, 'GET', `/api/${accounts()}/${seed.acme.id}`);
    expect(plain.status, show(plain)).toBe(200);

    const sparse = await call(request, tenantA, 'GET', `/api/${accounts()}/${seed.acme.id}?fields[${accounts()}]=name`);
    expect(sparse.status, show(sparse)).toBe(200);
    expect(Object.keys(resourceOf(sparse).attributes).sort()).toEqual(['name', ...AUDIT].sort());
    expect(resourceOf(sparse).relationships?.region).toBeUndefined();
    // R18: the ETag does not change.
    expect(sparse.headers.etag).toBe(plain.headers.etag);

    const listed = resourcesOf(await list(request, accounts(), `fields[${accounts()}]=name&filter[id][eq]=${seed.acme.id}`));
    expect(listed[0].attributes).toEqual(resourceOf(sparse).attributes);

    const unknown = await call(request, tenantA, 'GET', `/api/${accounts()}/${seed.acme.id}?fields[${accounts()}]=nope`);
    expectError(unknown, 400, 'INVALID_QUERY');
  });

  test('a bracket for another type is ignored', async ({ request }) => {
    // C16: fields[<type>] applies to <type> only (today the first bracket of any type applies).
    const other = await list(request, accounts(), 'fields[some_other_type]=name');
    for (const row of resourcesOf(other)) {
      expect(row.attributes).toHaveProperty('slug');
      expect(row.attributes).toHaveProperty('score');
    }
    const both = await list(request, accounts(), `fields[some_other_type]=slug&fields[${accounts()}]=name`);
    for (const row of resourcesOf(both)) {
      expect(row.attributes).toHaveProperty('name');
      expect(row.attributes).not.toHaveProperty('slug');
    }
  });

  test('links keep repeated parameters', async ({ request }) => {
    // C17: today `links` keep only the first value of a repeated parameter.
    const query = 'filter[slug][in]=acme&filter[slug][in]=gamma&filter[slug][in]=beta&page[size]=1';
    const first = await list(request, accounts(), query);
    expect(metaOf(first).totalCount).toBe(3);
    const next = linksOf(first).next;
    expect(typeof next, show(first)).toBe('string');
    const params = new URL(String(next), 'http://link.invalid').searchParams;
    expect(params.getAll('filter[slug][in]').sort()).toEqual(['acme', 'beta', 'gamma']);
    expect(params.get('page[number]')).toBe('2');

    // Following the link answers page 2 of the same three records.
    const path = new URL(String(next), 'http://link.invalid');
    const second = await call(request, tenantA, 'GET', `/api/${accounts()}?${path.searchParams.toString()}`);
    expect(second.status, show(second)).toBe(200);
    expect(metaOf(second)).toMatchObject({ totalCount: 3, currentPage: 2 });
    expect(errorsOf(second)).toEqual([]);
  });

  test('text sorts and compares in the pinned collation', async ({ request }) => {
    // R12, X10 (review 2026-11-01, finding 4): text sorts and compares byte-wise (collation C), so
    // upper case sorts before lower case and an accented letter after every ASCII letter. Drafted
    // as `@contract`; today's Kelta on the reference stack (database collation en_US.utf8) answers
    // sort=label with apple, banana, Banana, eclair, Éclair, Zebra, so the case is Kelta Next's own.
    const words = await createNamedCollection(request, tenantA, uniqueName('acc_p108k_words'), [
      { name: 'label', type: 'STRING' },
    ]);
    try {
      for (const label of ['apple', 'Banana', 'banana', 'Éclair', 'eclair', 'Zebra']) {
        await createRecord(request, tenantA, words.name, { label });
      }
      const sorted = async (query: string): Promise<unknown[]> => {
        const reply = await call(request, tenantA, 'GET', `/api/${words.name}?${query}`);
        expect(reply.status, `?${query}: ${show(reply)}`).toBe(200);
        return resourcesOf(reply).map((row) => row.attributes.label);
      };
      expect(await sorted('sort=label')).toEqual(['Banana', 'Zebra', 'apple', 'banana', 'eclair', 'Éclair']);
      expect(await sorted('sort=-label')).toEqual(['Éclair', 'eclair', 'banana', 'apple', 'Zebra', 'Banana']);
      expect(await sorted('sort=label&filter[label][gt]=Zebra')).toEqual(['apple', 'banana', 'eclair', 'Éclair']);
      expect(await sorted('sort=label&filter[label][lt]=a')).toEqual(['Banana', 'Zebra']);
      expect(await sorted(`sort=label&filter[label][gte]=${encodeURIComponent('É')}`)).toEqual(['Éclair']);
    } finally {
      await deleteCollection(request, tenantA, words.id);
    }
  });
});
