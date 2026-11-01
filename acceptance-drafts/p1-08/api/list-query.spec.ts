/**
 * P1.08 — the list query on a user collection: paging and its clamp, default order, sort,
 * filters with every operator and alias, and sparse fieldsets (spec R8–R18).
 *
 * `@contract`: runs on today's Kelta first, then on Kelta Next (spec §6, Q1). Status: not yet
 * run. Destination: kn-acceptance `api/tests/records/` (README.md → Landing).
 *
 * The fixture is read only (support.ts `seedRecordFixture`), seeded in this order:
 *
 *   label     name        slug      score  active  opened      region
 *   acme      Acme        acme      10     true    2026-01-15  reg-1
 *   beta      Beta        beta      null   false   null        null
 *   gamma     Gamma       gamma     30     true    2026-03-01  reg-2
 *   acmelabs  acme labs   acmelabs  20     false   2026-02-01  null
 *
 * Sorts use `slug`, `score` and `active` only, whose order no collation changes, and never sort
 * a null (PostgreSQL puts nulls first in a descending sort). A filter without `sort` answers in
 * creation order (R11), so the expected labels below are in seed order. One case (review
 * 2026-11-01, finding 4) checks the pinned collation itself on a collection of its own.
 */
import { expect, test, type APIRequestContext } from '@playwright/test';
import {
  call,
  createRecord,
  createRecordFixture,
  createUserCollection,
  deleteCollection,
  deleteRecordFixture,
  expectError,
  HTTP_SLICES,
  isRecord,
  labelsOf,
  linksOf,
  metaOf,
  resourcesOf,
  runsWhen,
  seedRecordFixture,
  show,
  slicesBuilt,
  tenantA,
  uniqueName,
  type ApiResult,
  type RecordFixture,
  type Seed,
} from '../support';

const CONTRACT = { tag: '@contract' };

const AUDIT = ['createdAt', 'createdBy', 'updatedAt', 'updatedBy'] as const;

/** The query parameters of a `links` entry (relative or absolute), decoded. */
function paramsOf(link: unknown): URLSearchParams {
  expect(typeof link, `link ${String(link)}`).toBe('string');
  return new URL(String(link), 'http://link.invalid').searchParams;
}

/** The path of a `links` entry. */
function pathOf(link: unknown): string {
  return new URL(String(link), 'http://link.invalid').pathname;
}

test.describe('P1.08 list query', () => {
  test.skip(!slicesBuilt(...HTTP_SLICES), runsWhen(...HTTP_SLICES));

  let fx: RecordFixture | null = null;
  let seed: Seed = {};

  test.beforeAll(async ({ playwright }) => {
    const context = await playwright.request.newContext();
    try {
      fx = await createRecordFixture(context, tenantA, uniqueName('acc_p108q'));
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

  function accounts(): string {
    if (fx === null) {
      throw new Error('fixture not created');
    }
    return fx.accounts.name;
  }

  /** GET /api/<accounts>?<query>, asserting 200. */
  async function list(request: APIRequestContext, query: string): Promise<ApiResult> {
    const reply = await call(request, tenantA, 'GET', `/api/${accounts()}${query === '' ? '' : `?${query}`}`);
    expect(reply.status, `?${query}: ${show(reply)}`).toBe(200);
    return reply;
  }

  /** The seed labels of GET /api/<accounts>?<query>. */
  async function labels(request: APIRequestContext, query: string): Promise<string[]> {
    return labelsOf(await list(request, query), seed);
  }

  test('paging meta and links', CONTRACT, async ({ request }) => {
    const page2 = await list(request, 'page[number]=2&page[size]=2');
    expect(labelsOf(page2, seed)).toEqual(['gamma', 'acmelabs']);
    const meta = metaOf(page2);
    expect(meta).toMatchObject({ totalCount: 4, currentPage: 2, pageSize: 2, totalPages: 2 });
    // Q3: the deprecated `metadata` alias is the same object.
    expect(page2.body.metadata).toEqual(meta);

    const links = linksOf(page2);
    expect(pathOf(links.self)).toMatch(new RegExp(`/api/${accounts()}$`));
    expect(paramsOf(links.self).get('page[number]')).toBe('2');
    expect(paramsOf(links.self).get('page[size]')).toBe('2');
    expect(paramsOf(links.prev).get('page[number]')).toBe('1');
    expect(links.next).toBeNull();

    const page1 = await list(request, 'page[number]=1&page[size]=2&filter[score][isnull]=false');
    expect(metaOf(page1)).toMatchObject({ totalCount: 3, currentPage: 1, pageSize: 2, totalPages: 2 });
    const first = linksOf(page1);
    expect(first.prev).toBeNull();
    expect(paramsOf(first.next).get('page[number]')).toBe('2');
    // Links keep the other parameters.
    expect(paramsOf(first.next).get('filter[score][isnull]')).toBe('false');

    // totalPages rounds up; an empty answer has zero pages.
    expect(metaOf(await list(request, 'page[size]=3')).totalPages).toBe(2);
    const empty = await list(request, 'filter[slug][eq]=nomatch');
    expect(empty.body.data).toEqual([]);
    expect(metaOf(empty)).toMatchObject({ totalCount: 0, totalPages: 0 });
  });

  test('page size is clamped and says so', CONTRACT, async ({ request }) => {
    const defaults = metaOf(await list(request, ''));
    expect(defaults).toMatchObject({ currentPage: 1, pageSize: 20, totalCount: 4 });
    expect(defaults.pageSizeClamped).toBeUndefined();

    const clamped = metaOf(await list(request, 'page[size]=500'));
    expect(clamped).toMatchObject({ pageSize: 200, requestedPageSize: 500, pageSizeClamped: true });

    const exact = metaOf(await list(request, 'page[size]=200'));
    expect(exact.pageSize).toBe(200);
    expect(exact.pageSizeClamped).toBeUndefined();
    expect(exact.requestedPageSize).toBeUndefined();
  });

  test('page parameters out of range fall back', CONTRACT, async ({ request }) => {
    expect(metaOf(await list(request, 'page[number]=0')).currentPage).toBe(1);
    expect(metaOf(await list(request, 'page[number]=-3')).currentPage).toBe(1);
    expect(metaOf(await list(request, 'page[number]=abc')).currentPage).toBe(1);
    expect(metaOf(await list(request, 'page[size]=abc')).pageSize).toBe(20);
    const smallest = await list(request, 'page[size]=0');
    expect(metaOf(smallest).pageSize).toBe(1);
    expect(resourcesOf(smallest)).toHaveLength(1);
  });

  test('page number past the end is empty', CONTRACT, async ({ request }) => {
    // Review 2026-11-01, finding 19: an empty page, not an error (R9).
    const past = await list(request, 'page[number]=9&page[size]=2');
    expect(past.body.data).toEqual([]);
    expect(metaOf(past)).toMatchObject({ currentPage: 9, totalCount: 4 });
    expect(linksOf(past).next).toBeNull();
  });

  test('default order is creation order', CONTRACT, async ({ request }) => {
    expect(await labels(request, '')).toEqual(['acme', 'beta', 'gamma', 'acmelabs']);
    expect(await labels(request, 'page[size]=2&page[number]=2')).toEqual(['gamma', 'acmelabs']);
  });

  test('sort ascending, descending and on two fields', CONTRACT, async ({ request }) => {
    expect(await labels(request, 'sort=slug')).toEqual(['acme', 'acmelabs', 'beta', 'gamma']);
    expect(await labels(request, 'sort=-slug')).toEqual(['gamma', 'beta', 'acmelabs', 'acme']);
    expect(await labels(request, 'sort=score&filter[score][isnull]=false')).toEqual(['acme', 'acmelabs', 'gamma']);
    expect(await labels(request, 'sort=-score&filter[score][isnull]=false')).toEqual(['gamma', 'acmelabs', 'acme']);
    expect(await labels(request, 'sort=active,slug')).toEqual(['acmelabs', 'beta', 'acme', 'gamma']);
    expect(await labels(request, 'sort=-active,-slug')).toEqual(['gamma', 'acme', 'beta', 'acmelabs']);
    // Sort applies before paging.
    expect(await labels(request, 'sort=-slug&page[size]=2&page[number]=2')).toEqual(['acmelabs', 'acme']);
  });

  test('sort on an unknown field is 400', CONTRACT, async ({ request }) => {
    const reply = await call(request, tenantA, 'GET', `/api/${accounts()}?sort=nope`);
    expect(expectError(reply, 400, 'INVALID_QUERY').source?.pointer).toBe('/data/attributes/nope');
    const descending = await call(request, tenantA, 'GET', `/api/${accounts()}?sort=slug,-nope`);
    expectError(descending, 400, 'INVALID_QUERY');
  });

  test('comparison operators', CONTRACT, async ({ request }) => {
    expect(await labels(request, 'filter[score][eq]=30')).toEqual(['gamma']);
    expect(await labels(request, 'filter[score][gt]=10')).toEqual(['gamma', 'acmelabs']);
    expect(await labels(request, 'filter[score][gte]=20')).toEqual(['gamma', 'acmelabs']);
    expect(await labels(request, 'filter[score][lt]=20')).toEqual(['acme']);
    expect(await labels(request, 'filter[score][lte]=20')).toEqual(['acme', 'acmelabs']);
    expect(await labels(request, 'filter[slug][gt]=beta')).toEqual(['gamma']);
    expect(await labels(request, 'filter[active][eq]=false')).toEqual(['beta', 'acmelabs']);
  });

  test('text operators', CONTRACT, async ({ request }) => {
    expect(await labels(request, 'filter[name][contains]=cme')).toEqual(['acme', 'acmelabs']);
    expect(await labels(request, 'filter[name][contains]=CME')).toEqual([]);
    expect(await labels(request, 'filter[name][starts]=Ac')).toEqual(['acme']);
    expect(await labels(request, 'filter[name][starts]=a')).toEqual(['acmelabs']);
    expect(await labels(request, 'filter[name][ends]=labs')).toEqual(['acmelabs']);
    expect(await labels(request, 'filter[name][ends]=ma')).toEqual(['gamma']);
  });

  test('case-insensitive operators', CONTRACT, async ({ request }) => {
    expect(await labels(request, 'filter[name][icontains]=CME')).toEqual(['acme', 'acmelabs']);
    expect(await labels(request, 'filter[name][istarts]=AC')).toEqual(['acme', 'acmelabs']);
    expect(await labels(request, 'filter[name][iends]=MA')).toEqual(['gamma']);
    expect(await labels(request, 'filter[name][ieq]=ACME')).toEqual(['acme']);
    expect(await labels(request, 'filter[name][eq]=ACME')).toEqual([]);
  });

  test('long-form aliases', CONTRACT, async ({ request }) => {
    // R13: the reference UI's filter builder writes these; operators match in any case.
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

  test('shorthand eq and ANDed filters', CONTRACT, async ({ request }) => {
    expect(await labels(request, 'filter[slug]=gamma')).toEqual(['gamma']);
    expect(await labels(request, 'filter[active]=false')).toEqual(['beta', 'acmelabs']);
    expect(await labels(request, 'filter[active][eq]=true&filter[score][gt]=10')).toEqual(['gamma']);
    expect(await labels(request, 'filter[name][icontains]=acme&filter[active]=true')).toEqual(['acme']);
    // A repeated parameter of another operator keeps its last value.
    expect(await labels(request, 'filter[slug][eq]=acme&filter[slug][eq]=beta')).toEqual(['beta']);
  });

  test('neq never matches null', CONTRACT, async ({ request }) => {
    // beta's score is null: neither equal nor unequal to 10.
    expect(await labels(request, 'filter[score][neq]=10')).toEqual(['gamma', 'acmelabs']);
    expect(await labels(request, 'filter[opened][neq]=2026-01-15')).toEqual(['gamma', 'acmelabs']);
  });

  test('isnull true and false', CONTRACT, async ({ request }) => {
    expect(await labels(request, 'filter[score][isnull]=true')).toEqual(['beta']);
    expect(await labels(request, 'filter[score][isnull]=false')).toEqual(['acme', 'gamma', 'acmelabs']);
    expect(await labels(request, 'filter[region][isnull]=true')).toEqual(['beta', 'acmelabs']);
    expect(await labels(request, 'filter[opened][isnull]=false')).toEqual(['acme', 'gamma', 'acmelabs']);
  });

  test('isnull takes 0 and booleans in any case', CONTRACT, async ({ request }) => {
    // Review 2026-11-01, finding 6 (C13): `0` means false, and true and false match in any
    // case. `1` is not here: today it means "is not null", on Kelta Next "is null"
    // (kn/api/list-query.spec.ts).
    expect(await labels(request, 'filter[score][isnull]=0')).toEqual(['acme', 'gamma', 'acmelabs']);
    expect(await labels(request, 'filter[score][isnull]=TRUE')).toEqual(['beta']);
    expect(await labels(request, 'filter[score][isnull]=False')).toEqual(['acme', 'gamma', 'acmelabs']);
  });

  test('in takes commas and repeats', CONTRACT, async ({ request }) => {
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

  test('in over the cap is 400', CONTRACT, async ({ request }) => {
    // At the default cap (spec C18: query.filter.in-max-values = 200).
    const values = (n: number) => Array.from({ length: n }, (_, i) => `v${i}`).join(',');
    const at = await list(request, `filter[slug][in]=acme,${values(199)}`);
    expect(labelsOf(at, seed)).toEqual(['acme']);
    const over = await call(request, tenantA, 'GET', `/api/${accounts()}?filter[slug][in]=${values(201)}`);
    expectError(over, 400, 'INVALID_QUERY');
  });

  test('filter on an unknown field is 400', CONTRACT, async ({ request }) => {
    const reply = await call(request, tenantA, 'GET', `/api/${accounts()}?filter[nope][eq]=1`);
    expect(expectError(reply, 400, 'INVALID_QUERY').source?.pointer).toBe('/data/attributes/nope');
    const shorthand = await call(request, tenantA, 'GET', `/api/${accounts()}?filter[nope]=1`);
    expectError(shorthand, 400, 'INVALID_QUERY');
  });

  test('unknown operator is 400', CONTRACT, async ({ request }) => {
    expectError(await call(request, tenantA, 'GET', `/api/${accounts()}?filter[slug][like]=a`), 400, 'INVALID_QUERY');
    expectError(await call(request, tenantA, 'GET', `/api/${accounts()}?filter[slug][eq][x]=a`), 400, 'INVALID_QUERY');
  });

  test('filter by id and audit fields', CONTRACT, async ({ request }) => {
    expect(await labels(request, `filter[id][eq]=${seed.gamma.id}`)).toEqual(['gamma']);
    expect(await labels(request, `filter[id][in]=${seed.acme.id},${seed.beta.id}`)).toEqual(['acme', 'beta']);

    const creator = String(seed.acme.attributes.createdBy);
    expect(await labels(request, `filter[createdBy][eq]=${creator}`)).toEqual(['acme', 'beta', 'gamma', 'acmelabs']);

    const createdAt = encodeURIComponent(String(seed.acme.attributes.createdAt));
    expect(await labels(request, `filter[createdAt][gt]=${createdAt}`)).toEqual(['beta', 'gamma', 'acmelabs']);
    expect(await labels(request, 'sort=-createdAt')).toEqual(['acmelabs', 'gamma', 'beta', 'acme']);
  });

  test('date filters', CONTRACT, async ({ request }) => {
    expect(await labels(request, 'filter[opened][eq]=2026-03-01')).toEqual(['gamma']);
    expect(await labels(request, 'filter[opened][gte]=2026-02-01')).toEqual(['gamma', 'acmelabs']);
    expect(await labels(request, 'filter[opened][lt]=2026-02-01')).toEqual(['acme']);
    expect(await labels(request, 'sort=opened&filter[opened][isnull]=false')).toEqual(['acme', 'acmelabs', 'gamma']);
  });

  test('date-only value on a date-time filter', CONTRACT, async ({ request }) => {
    // Review 2026-11-01, finding 1 (R17): a date-time filter takes an instant, a local
    // date-time with or without seconds (UTC) or a date (start of that day, UTC), trimmed.
    // The fixture was created after 2026-01-01.
    const all = ['acme', 'beta', 'gamma', 'acmelabs'];
    expect(await labels(request, 'filter[createdAt][gte]=2026-01-01')).toEqual(all);
    expect(await labels(request, 'filter[createdAt][lt]=2000-01-01')).toEqual([]);
    expect(await labels(request, 'filter[createdAt][gte]=2026-01-01T00:00')).toEqual(all);
    expect(await labels(request, 'filter[createdAt][gte]=2026-01-01T00:00:00')).toEqual(all);
    expect(await labels(request, 'filter[createdAt][gte]=%202026-01-01%20')).toEqual(all);
    // A date filter takes an instant as its UTC date.
    expect(await labels(request, 'filter[opened][eq]=2026-03-01T00:00:00Z')).toEqual(['gamma']);
  });

  test('a non-UUID id or reference value matches nothing', CONTRACT, async ({ request }) => {
    // Review 2026-11-01, finding 5 (R17): no 400, as today; `in` drops such values.
    expect(await labels(request, 'filter[id][eq]=not-a-uuid')).toEqual([]);
    expect(await labels(request, 'filter[region][eq]=not-a-uuid')).toEqual([]);
    expect(await labels(request, `filter[id][in]=not-a-uuid,${seed.acme.id}`)).toEqual(['acme']);
    expect(await labels(request, 'filter[region][in]=not-a-uuid')).toEqual([]);
    // neq matches every row that has a value.
    expect(await labels(request, 'filter[region][neq]=not-a-uuid')).toEqual(['acme', 'gamma']);
  });

  test('text sorts and compares in the pinned collation', CONTRACT, async ({ request }) => {
    // Review 2026-11-01, finding 4 (R12, X10): text sorts and compares byte-wise (collation C),
    // so upper case sorts before lower case and an accented letter after every ASCII letter.
    const words = await createUserCollection(request, tenantA, uniqueName('acc_p108c'), [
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

  test('sparse fieldsets', CONTRACT, async ({ request }) => {
    const named = await list(request, `fields[${accounts()}]=name`);
    const rows = resourcesOf(named);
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
      const region = row.relationships?.region;
      expect(region, 'relationship region').toBeUndefined();
    }

    // The plain form, and a reference field kept as a relationship.
    const plain = resourcesOf(await list(request, 'fields=slug,region'));
    const acme = plain.find((row) => row.id === seed.acme.id);
    expect(acme?.attributes.slug).toBe('acme');
    expect(acme?.attributes).not.toHaveProperty('name');
    const region = acme?.relationships?.region;
    expect(isRecord(region) ? region.data : undefined).toMatchObject({ id: seed['reg-1'].id });

    // An unknown name is refused.
    expectError(await call(request, tenantA, 'GET', `/api/${accounts()}?fields[${accounts()}]=nope`), 400, 'INVALID_QUERY');
  });
});
