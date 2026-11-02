/**
 * P1.08 — the list query: paging and its clamp, sort, filters with every operator and alias,
 * sparse fieldsets (spec R8–R18), and the rules Kelta Next changes on purpose (spec R12's
 * collation, R14a, C9, C10, C12–C14, C16, C17, C29, C33).
 *
 * Kelta Next suite, Kelta Next only. Status: not yet run (runs when 07 / 08 land). The cases from
 * `paging meta and links` to `sparse fieldsets` are the former `@contract` cases of
 * kn-acceptance's api/tests/records/list-query.spec.ts, ported with Kelta Next's shape only (kn-dev
 * spec ops/acceptance-in-kn-dev.md §4).
 *
 * Uses the read-only record fixture (../support/records.ts), plus a `texts` collection whose
 * labels hold LIKE wildcards.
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
  labelsOf,
  linksOf,
  metaOf,
  relationshipData,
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
import { sliceBuilt } from '../support/slices';

const AUDIT = ['createdAt', 'createdBy', 'updatedAt', 'updatedBy'];

/** The query parameters of a `links` entry (relative or absolute), decoded. */
function paramsOf(link: unknown): URLSearchParams {
  expect(typeof link, `link ${String(link)}`).toBe('string');
  return new URL(String(link), 'http://link.invalid').searchParams;
}

/** The path of a `links` entry. */
function pathOf(link: unknown): string {
  return new URL(String(link), 'http://link.invalid').pathname;
}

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

  /** The seed labels of GET /api/<accounts>?<query>, asserting 200. */
  async function labels(request: APIRequestContext, query: string): Promise<string[]> {
    return labelsOf(await list(request, accounts(), query), seed);
  }

  // The list query grammar: the former `@contract` cases of kn-acceptance's
  // api/tests/records/list-query.spec.ts (spec R8–R18), on the read-only fixture, seeded in this
  // order:
  //
  //   label     name        slug      score  active  opened      region
  //   acme      Acme        acme      10     true    2026-01-15  reg-1
  //   beta      Beta        beta      null   false   null        null
  //   gamma     Gamma       gamma     30     true    2026-03-01  reg-2
  //   acmelabs  acme labs   acmelabs  20     false   2026-02-01  null
  //
  // A filter without `sort` answers in creation order (R11), so the expected labels are in seed
  // order. Not ported: the default order (router-golden.spec.ts › list_default), sort and filter on
  // an unknown field (`› parameter errors name the parameter` covers both) and `isnull` with 0 and
  // booleans in any case (`› isnull takes true, false, 1 and 0 only`).

  test('paging meta and links', async ({ request }) => {
    // R8, R9; Q3: the deprecated `metadata` alias is the same object as `meta`.
    const page2 = await list(request, accounts(), 'page[number]=2&page[size]=2');
    expect(labelsOf(page2, seed)).toEqual(['gamma', 'acmelabs']);
    const meta = metaOf(page2);
    expect(meta).toMatchObject({ totalCount: 4, currentPage: 2, pageSize: 2, totalPages: 2 });
    expect(page2.body.metadata).toEqual(meta);

    const links = linksOf(page2);
    expect(pathOf(links.self)).toMatch(new RegExp(`/api/${accounts()}$`));
    expect(paramsOf(links.self).get('page[number]')).toBe('2');
    expect(paramsOf(links.self).get('page[size]')).toBe('2');
    expect(paramsOf(links.prev).get('page[number]')).toBe('1');
    expect(links.next).toBeNull();

    const page1 = await list(request, accounts(), 'page[number]=1&page[size]=2&filter[score][isnull]=false');
    expect(metaOf(page1)).toMatchObject({ totalCount: 3, currentPage: 1, pageSize: 2, totalPages: 2 });
    const first = linksOf(page1);
    expect(first.prev).toBeNull();
    expect(paramsOf(first.next).get('page[number]')).toBe('2');
    // Links keep the other parameters.
    expect(paramsOf(first.next).get('filter[score][isnull]')).toBe('false');

    // totalPages rounds up; an empty answer has zero pages.
    expect(metaOf(await list(request, accounts(), 'page[size]=3')).totalPages).toBe(2);
    const empty = await list(request, accounts(), 'filter[slug][eq]=nomatch');
    expect(empty.body.data).toEqual([]);
    expect(metaOf(empty)).toMatchObject({ totalCount: 0, totalPages: 0 });
  });

  test('page size is clamped and says so', async ({ request }) => {
    // R9
    const defaults = metaOf(await list(request, accounts(), ''));
    expect(defaults).toMatchObject({ currentPage: 1, pageSize: 20, totalCount: 4 });
    expect(defaults.pageSizeClamped).toBeUndefined();

    const clamped = metaOf(await list(request, accounts(), 'page[size]=500'));
    expect(clamped).toMatchObject({ pageSize: 200, requestedPageSize: 500, pageSizeClamped: true });

    const exact = metaOf(await list(request, accounts(), 'page[size]=200'));
    expect(exact.pageSize).toBe(200);
    expect(exact.pageSizeClamped).toBeUndefined();
    expect(exact.requestedPageSize).toBeUndefined();
  });

  test('page parameters out of range fall back', async ({ request }) => {
    // R9
    expect(metaOf(await list(request, accounts(), 'page[number]=0')).currentPage).toBe(1);
    expect(metaOf(await list(request, accounts(), 'page[number]=-3')).currentPage).toBe(1);
    expect(metaOf(await list(request, accounts(), 'page[number]=abc')).currentPage).toBe(1);
    expect(metaOf(await list(request, accounts(), 'page[size]=abc')).pageSize).toBe(20);
    const smallest = await list(request, accounts(), 'page[size]=0');
    expect(metaOf(smallest).pageSize).toBe(1);
    expect(resourcesOf(smallest)).toHaveLength(1);
  });

  test('page number past the end is empty', async ({ request }) => {
    // R9 (review 2026-11-01, finding 19): an empty page, not an error.
    const past = await list(request, accounts(), 'page[number]=9&page[size]=2');
    expect(past.body.data).toEqual([]);
    expect(metaOf(past)).toMatchObject({ currentPage: 9, totalCount: 4 });
    expect(linksOf(past).next).toBeNull();
  });

  test('sort ascending, descending and on two fields', async ({ request }) => {
    // R10. Sorts use slug, score and active only, and never sort a null.
    expect(await labels(request, 'sort=slug')).toEqual(['acme', 'acmelabs', 'beta', 'gamma']);
    expect(await labels(request, 'sort=-slug')).toEqual(['gamma', 'beta', 'acmelabs', 'acme']);
    expect(await labels(request, 'sort=score&filter[score][isnull]=false')).toEqual(['acme', 'acmelabs', 'gamma']);
    expect(await labels(request, 'sort=-score&filter[score][isnull]=false')).toEqual(['gamma', 'acmelabs', 'acme']);
    expect(await labels(request, 'sort=active,slug')).toEqual(['acmelabs', 'beta', 'acme', 'gamma']);
    expect(await labels(request, 'sort=-active,-slug')).toEqual(['gamma', 'acme', 'beta', 'acmelabs']);
    // Sort applies before paging.
    expect(await labels(request, 'sort=-slug&page[size]=2&page[number]=2')).toEqual(['acmelabs', 'acme']);
  });

  test('comparison operators', async ({ request }) => {
    // R13
    expect(await labels(request, 'filter[score][eq]=30')).toEqual(['gamma']);
    expect(await labels(request, 'filter[score][gt]=10')).toEqual(['gamma', 'acmelabs']);
    expect(await labels(request, 'filter[score][gte]=20')).toEqual(['gamma', 'acmelabs']);
    expect(await labels(request, 'filter[score][lt]=20')).toEqual(['acme']);
    expect(await labels(request, 'filter[score][lte]=20')).toEqual(['acme', 'acmelabs']);
    expect(await labels(request, 'filter[slug][gt]=beta')).toEqual(['gamma']);
    expect(await labels(request, 'filter[active][eq]=false')).toEqual(['beta', 'acmelabs']);
  });

  test('text operators', async ({ request }) => {
    // R13
    expect(await labels(request, 'filter[name][contains]=cme')).toEqual(['acme', 'acmelabs']);
    expect(await labels(request, 'filter[name][contains]=CME')).toEqual([]);
    expect(await labels(request, 'filter[name][starts]=Ac')).toEqual(['acme']);
    expect(await labels(request, 'filter[name][starts]=a')).toEqual(['acmelabs']);
    expect(await labels(request, 'filter[name][ends]=labs')).toEqual(['acmelabs']);
    expect(await labels(request, 'filter[name][ends]=ma')).toEqual(['gamma']);
  });

  test('case-insensitive operators', async ({ request }) => {
    // R13
    expect(await labels(request, 'filter[name][icontains]=CME')).toEqual(['acme', 'acmelabs']);
    expect(await labels(request, 'filter[name][istarts]=AC')).toEqual(['acme', 'acmelabs']);
    expect(await labels(request, 'filter[name][iends]=MA')).toEqual(['gamma']);
    expect(await labels(request, 'filter[name][ieq]=ACME')).toEqual(['acme']);
    expect(await labels(request, 'filter[name][eq]=ACME')).toEqual([]);
  });

  test('long-form aliases', async ({ request }) => {
    // R13: the filter builder's long forms; operators match in any case.
    expect(await labels(request, 'filter[slug][equals]=beta')).toEqual(['beta']);
    expect(await labels(request, 'filter[score][not_equals]=10')).toEqual(['gamma', 'acmelabs']);
    expect(await labels(request, 'filter[score][greater_than]=10')).toEqual(['gamma', 'acmelabs']);
    expect(await labels(request, 'filter[score][greater_than_or_equal]=20')).toEqual(['gamma', 'acmelabs']);
    expect(await labels(request, 'filter[score][less_than]=20')).toEqual(['acme']);
    expect(await labels(request, 'filter[score][less_than_or_equal]=20')).toEqual(['acme', 'acmelabs']);
    expect(await labels(request, 'filter[name][starts_with]=Ga')).toEqual(['gamma']);
    expect(await labels(request, 'filter[name][ends_with]=ta')).toEqual(['beta']);
    expect(await labels(request, 'filter[slug][any]=acme,gamma')).toEqual(['acme', 'gamma']);
    expect(await labels(request, 'filter[slug][EQ]=beta')).toEqual(['beta']);
    expect(await labels(request, 'filter[slug][Equals]=beta')).toEqual(['beta']);
  });

  test('shorthand eq and ANDed filters', async ({ request }) => {
    // R13
    expect(await labels(request, 'filter[slug]=gamma')).toEqual(['gamma']);
    expect(await labels(request, 'filter[active]=false')).toEqual(['beta', 'acmelabs']);
    expect(await labels(request, 'filter[active][eq]=true&filter[score][gt]=10')).toEqual(['gamma']);
    expect(await labels(request, 'filter[name][icontains]=acme&filter[active]=true')).toEqual(['acme']);
    // A repeated parameter of another operator keeps its last value.
    expect(await labels(request, 'filter[slug][eq]=acme&filter[slug][eq]=beta')).toEqual(['beta']);
  });

  test('neq never matches null', async ({ request }) => {
    // R13: beta's score is null, neither equal nor unequal to 10.
    expect(await labels(request, 'filter[score][neq]=10')).toEqual(['gamma', 'acmelabs']);
    expect(await labels(request, 'filter[opened][neq]=2026-01-15')).toEqual(['gamma', 'acmelabs']);
  });

  test('isnull true and false', async ({ request }) => {
    // R13, C13
    expect(await labels(request, 'filter[score][isnull]=true')).toEqual(['beta']);
    expect(await labels(request, 'filter[score][isnull]=false')).toEqual(['acme', 'gamma', 'acmelabs']);
    expect(await labels(request, 'filter[region][isnull]=true')).toEqual(['beta', 'acmelabs']);
    expect(await labels(request, 'filter[opened][isnull]=false')).toEqual(['acme', 'gamma', 'acmelabs']);
  });

  test('in takes commas and repeats', async ({ request }) => {
    // R13
    expect(await labels(request, 'filter[slug][in]=acme,gamma')).toEqual(['acme', 'gamma']);
    expect(await labels(request, 'filter[slug][in]=acme&filter[slug][in]=beta')).toEqual(['acme', 'beta']);
    // Trimmed, blanks dropped, duplicates removed.
    expect(await labels(request, 'filter[slug][in]=%20acme%20,,acme')).toEqual(['acme']);
    expect(await labels(request, 'filter[score][in]=10,30')).toEqual(['acme', 'gamma']);
    // eq takes commas literally.
    expect(await labels(request, 'filter[slug][eq]=acme,gamma')).toEqual([]);
    // Nothing usable in the list is an error.
    expectError(await call(request, tenantA, 'GET', `/api/${accounts()}?filter[slug][in]=,`), 400, 'INVALID_QUERY');
  });

  test('in over the cap is 400', async ({ request }) => {
    // At the default cap (spec C18: query.filter.in-max-values = 200).
    const values = (n: number) => Array.from({ length: n }, (_, i) => `v${i}`).join(',');
    const at = await list(request, accounts(), `filter[slug][in]=acme,${values(199)}`);
    expect(labelsOf(at, seed)).toEqual(['acme']);
    expectError(await call(request, tenantA, 'GET', `/api/${accounts()}?filter[slug][in]=${values(201)}`), 400, 'INVALID_QUERY');
  });

  test('unknown operator is 400', async ({ request }) => {
    // R14
    expectError(await call(request, tenantA, 'GET', `/api/${accounts()}?filter[slug][like]=a`), 400, 'INVALID_QUERY');
    expectError(await call(request, tenantA, 'GET', `/api/${accounts()}?filter[slug][eq][x]=a`), 400, 'INVALID_QUERY');
  });

  test('filter by id and audit fields', async ({ request }) => {
    // R17
    expect(await labels(request, `filter[id][eq]=${seed.gamma.id}`)).toEqual(['gamma']);
    expect(await labels(request, `filter[id][in]=${seed.acme.id},${seed.beta.id}`)).toEqual(['acme', 'beta']);

    const creator = String(seed.acme.attributes.createdBy);
    expect(await labels(request, `filter[createdBy][eq]=${creator}`)).toEqual(['acme', 'beta', 'gamma', 'acmelabs']);

    const createdAt = encodeURIComponent(String(seed.acme.attributes.createdAt));
    expect(await labels(request, `filter[createdAt][gt]=${createdAt}`)).toEqual(['beta', 'gamma', 'acmelabs']);
    expect(await labels(request, 'sort=-createdAt')).toEqual(['acmelabs', 'gamma', 'beta', 'acme']);
  });

  test('date filters', async ({ request }) => {
    // R17
    expect(await labels(request, 'filter[opened][eq]=2026-03-01')).toEqual(['gamma']);
    expect(await labels(request, 'filter[opened][gte]=2026-02-01')).toEqual(['gamma', 'acmelabs']);
    expect(await labels(request, 'filter[opened][lt]=2026-02-01')).toEqual(['acme']);
    expect(await labels(request, 'sort=opened&filter[opened][isnull]=false')).toEqual(['acme', 'acmelabs', 'gamma']);
  });

  test('date-only value on a date-time filter', async ({ request }) => {
    // R17 (review 2026-11-01, finding 1): a date-time filter takes an instant, a local date-time
    // with or without seconds (UTC) or a date (start of that day, UTC), trimmed. The fixture was
    // created after 2026-01-01.
    const all = ['acme', 'beta', 'gamma', 'acmelabs'];
    expect(await labels(request, 'filter[createdAt][gte]=2026-01-01')).toEqual(all);
    expect(await labels(request, 'filter[createdAt][lt]=2000-01-01')).toEqual([]);
    expect(await labels(request, 'filter[createdAt][gte]=2026-01-01T00:00')).toEqual(all);
    expect(await labels(request, 'filter[createdAt][gte]=2026-01-01T00:00:00')).toEqual(all);
    expect(await labels(request, 'filter[createdAt][gte]=%202026-01-01%20')).toEqual(all);
    // A date filter takes an instant as its UTC date.
    expect(await labels(request, 'filter[opened][eq]=2026-03-01T00:00:00Z')).toEqual(['gamma']);
  });

  test('a non-UUID id or reference value matches nothing', async ({ request }) => {
    // R17 (review 2026-11-01, finding 5): no 400; `in` drops such values.
    expect(await labels(request, 'filter[id][eq]=not-a-uuid')).toEqual([]);
    expect(await labels(request, 'filter[region][eq]=not-a-uuid')).toEqual([]);
    expect(await labels(request, `filter[id][in]=not-a-uuid,${seed.acme.id}`)).toEqual(['acme']);
    expect(await labels(request, 'filter[region][in]=not-a-uuid')).toEqual([]);
    // neq matches every row that has a value.
    expect(await labels(request, 'filter[region][neq]=not-a-uuid')).toEqual(['acme', 'gamma']);
  });

  test('sparse fieldsets', async ({ request }) => {
    // R18: the audit attributes stay; a reference field is kept as a relationship.
    const rows = resourcesOf(await list(request, accounts(), `fields[${accounts()}]=name`));
    expect(rows).toHaveLength(4);
    for (const row of rows) {
      expect(typeof row.id).toBe('string');
      expect(row.type).toBe(accounts());
      expect(row.attributes).toHaveProperty('name');
      for (const audit of AUDIT) {
        expect(row.attributes, `audit attribute ${audit}`).toHaveProperty(audit);
      }
      for (const left of ['slug', 'score', 'active', 'opened']) {
        expect(row.attributes, `attribute ${left}`).not.toHaveProperty(left);
      }
      expect(row.relationships?.region, 'relationship region').toBeUndefined();
    }

    // The plain form, and a reference field kept as a relationship.
    const plain = resourcesOf(await list(request, accounts(), 'fields=slug,region'));
    const acme = plain.find((row) => row.id === seed.acme.id);
    expect(acme?.attributes.slug).toBe('acme');
    expect(acme?.attributes).not.toHaveProperty('name');
    expect(acme === undefined ? undefined : relationshipData(acme, 'region')).toMatchObject({ id: seed['reg-1'].id });

    // An unknown name is refused.
    expectError(await call(request, tenantA, 'GET', `/api/${accounts()}?fields[${accounts()}]=nope`), 400, 'INVALID_QUERY');
  });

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
    // C33 (review 2026-11-01, finding 3): include is served from slice p2/03 on
    // (include.spec.ts, which skips exactly when this case runs).
    test.skip(sliceBuilt('p2/03'), 'include is served from slice p2/03 (core.query.includes)');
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
    // as a (former) `@contract` case; today's Kelta on the reference stack (collation en_US.utf8)
    // answered sort=label with apple, banana, Banana, eclair, Éclair, Zebra, so the case is Kelta
    // Next's own.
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
