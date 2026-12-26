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
import { wire } from '../../support/wire';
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
  pageOf,
  relatedIdOf,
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
      fx = await createRecordFixture(context, tenantA, prefix, {canRead: true, canCreate: true});
      seed = await seedRecordFixture(context, tenantA, fx);
      texts = await createNamedCollection(context, tenantA, `${prefix}_texts`, [{ name: 'label', type: 'STRING' }], true, {canRead: true, canCreate: true});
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
        await deleteCollection(context, tenantA, texts);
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
    // R8, R9; spec p2/40 D5, D8: paging metadata is `meta.page`, there is no top-level
    // `metadata`, and links are path-absolute with the tenant slug.
    const page2 = await list(request, accounts(), 'page[number]=2&page[size]=2');
    expect(labelsOf(page2, seed)).toEqual(['gamma', 'acmelabs']);
    expect(pageOf(page2)).toMatchObject({ total: 4, number: 2, size: 2, totalPages: 2 });
    expect(page2.body).not.toHaveProperty('metadata');

    const links = linksOf(page2);
    expect(pathOf(links.self)).toMatch(new RegExp(`^/[^/]+/api/${accounts()}$`));
    for (const name of ['first', 'last']) {
      expect(pathOf(links[name]), `links.${name}`).toBe(pathOf(links.self));
    }
    expect(paramsOf(links.self).get('page[number]')).toBe('2');
    expect(paramsOf(links.self).get('page[size]')).toBe('2');
    expect(paramsOf(links.prev).get('page[number]')).toBe('1');
    expect(links.next).toBeNull();

    const page1 = await list(request, accounts(), 'page[number]=1&page[size]=2&filter[score][isnull]=false');
    expect(pageOf(page1)).toMatchObject({ total: 3, number: 1, size: 2, totalPages: 2 });
    const first = linksOf(page1);
    expect(first.prev).toBeNull();
    expect(paramsOf(first.next).get('page[number]')).toBe('2');
    // Links keep the other parameters.
    expect(paramsOf(first.next).get('filter[score][isnull]')).toBe('false');

    // totalPages rounds up; an empty answer has zero pages.
    expect(pageOf(await list(request, accounts(), 'page[size]=3')).totalPages).toBe(2);
    const empty = await list(request, accounts(), 'filter[slug][eq]=nomatch');
    expect(empty.body.data).toEqual([]);
    expect(pageOf(empty)).toMatchObject({ total: 0, totalPages: 0 });
  });

  test('page size is clamped and says so', async ({ request }) => {
    // R9
    const defaults = pageOf(await list(request, accounts(), ''));
    expect(defaults).toMatchObject({ number: 1, size: 20, total: 4 });
    expect(defaults.clamped).toBeUndefined();

    const clamped = pageOf(await list(request, accounts(), 'page[size]=500'));
    expect(clamped).toMatchObject({ size: 200, requestedSize: 500, clamped: true });

    const exact = pageOf(await list(request, accounts(), 'page[size]=200'));
    expect(exact.size).toBe(200);
    expect(exact.clamped).toBeUndefined();
    expect(exact.requestedSize).toBeUndefined();
  });

  test('page parameters out of range fall back', async ({ request }) => {
    // R9
    expect(pageOf(await list(request, accounts(), 'page[number]=0')).number).toBe(1);
    expect(pageOf(await list(request, accounts(), 'page[number]=-3')).number).toBe(1);
    expect(pageOf(await list(request, accounts(), 'page[number]=abc')).number).toBe(1);
    expect(pageOf(await list(request, accounts(), 'page[size]=abc')).size).toBe(20);
    const smallest = await list(request, accounts(), 'page[size]=0');
    expect(pageOf(smallest).size).toBe(1);
    expect(resourcesOf(smallest)).toHaveLength(1);
  });

  test('page number past the end is empty', async ({ request }) => {
    // R9 (review 2026-11-01, finding 19): an empty page, not an error.
    const past = await list(request, accounts(), 'page[number]=9&page[size]=2');
    expect(past.body.data).toEqual([]);
    expect(pageOf(past)).toMatchObject({ number: 9, total: 4 });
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

    const creator = String(relatedIdOf(seed.acme, 'createdBy'));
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

  test('invalid wire ids are refused and absent typed ids preserve filter semantics', async ({ request }) => {
    // P10/09 R23 requires the field's wire id prefix, including every member of an `in` filter.
    const idPrefix = seed.acme.id.slice(0, 3);
    const refPrefix = seed['reg-1'].id.slice(0, 3);
    for (const [field, operator, value, reason, expectedPrefix] of [
      ['id', 'eq', 'not-a-uuid', 'malformed', idPrefix],
      ['region', 'eq', 'not-a-uuid', 'malformed', refPrefix],
      ['id', 'in', `not-a-uuid,${seed.acme.id}`, 'malformed', idPrefix],
      ['region', 'in', 'not-a-uuid', 'malformed', refPrefix],
      ['region', 'neq', 'not-a-uuid', 'malformed', refPrefix],
      ['id', 'eq', crypto.randomUUID(), 'bareUuid', idPrefix],
      ['region', 'eq', seed.acme.id, 'wrongIdPrefix', refPrefix],
    ]) {
      const parameter = `filter[${field}][${operator}]`;
      const reply = await call(request, tenantA, 'GET', `/api/${accounts()}?${parameter}=${value}`);
      const error = expectError(reply, 400, 'INVALID_QUERY');
      expect(error.source?.parameter).toBe(parameter);
      expect(error.meta).toMatchObject({ field, reason, expectedPrefix });
    }
    const absentId = wire(idPrefix, crypto.randomUUID());
    const absentRef = wire(refPrefix, crypto.randomUUID());
    expect(await labels(request, `filter[id][eq]=${absentId}`)).toEqual([]);
    expect(await labels(request, `filter[region][eq]=${absentRef}`)).toEqual([]);
    expect(await labels(request, `filter[id][in]=${absentId},${seed.acme.id}`)).toEqual(['acme']);
    expect(await labels(request, `filter[region][in]=${absentRef}`)).toEqual([]);
    // neq matches every row that has a value.
    expect(await labels(request, `filter[region][neq]=${absentRef}`)).toEqual(['acme', 'gamma']);
  });

  test('sparse fieldsets', async ({ request }) => {
    // R18; spec p2/40 A5, A6: exactly the named fields (no audit fields added); a reference
    // field is named like any other and stays a relationship.
    const rows = resourcesOf(await list(request, accounts(), `fields[${accounts()}]=name`));
    expect(rows).toHaveLength(4);
    for (const row of rows) {
      expect(typeof row.id).toBe('string');
      expect(row.type).toBe(accounts());
      expect(Object.keys(row.attributes)).toEqual(['name']);
      expect(row.relationships?.region, 'relationship region').toBeUndefined();
      expect(row.relationships?.createdBy, 'relationship createdBy').toBeUndefined();
    }

    const withReference = resourcesOf(await list(request, accounts(), `fields[${accounts()}]=slug,region`));
    const acme = withReference.find((row) => row.id === seed.acme.id);
    expect(acme?.attributes).toEqual({ slug: 'acme' });
    expect(acme === undefined ? undefined : relationshipData(acme, 'region')).toMatchObject({ id: seed['reg-1'].id });

    // The plain form `fields` is not a JSON:API parameter (A6).
    const plain = await call(request, tenantA, 'GET', `/api/${accounts()}?fields=slug,region`);
    expect(expectError(plain, 400, 'INVALID_QUERY').source).toEqual({ parameter: 'fields' });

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
  });

  test('a descending sort breaks ties descending', async ({ request }) => {
    // C9 as kn-dev spec ops/db-query-load B3 amends it: the added `id` takes the direction of the
    // last sort key, so `sort=-active` orders equal values by `id` descending.
    const byIdDesc = (labels: string[]) => labels.map((label) => seed[label].id).sort().reverse();
    const descending = idsOf(await list(request, accounts(), 'sort=-active'));
    expect(descending).toEqual([...byIdDesc(['acme', 'gamma']), ...byIdDesc(['beta', 'acmelabs'])]);
    // A descending key before an ascending one keeps the ascending tie.
    const mixed = idsOf(await list(request, accounts(), 'sort=-active,slug'));
    expect(mixed).toHaveLength(4);
  });

  // Cursor pages (kn-dev spec ops/db-query-load C1–C4): `page[after]`, opt-in, keyset.

  /** The `page[after]` value of a cursor page's `links.next`, or null when there is none. */
  function nextCursor(reply: ApiResult): string | null {
    const next = linksOf(reply).next;
    if (next === undefined || next === null) return null;
    expect(pathOf(next)).toBe(pathOf(linksOf(reply).self));
    return paramsOf(next).get('page[after]');
  }

  test('cursor pages read every row once', async ({ request }) => {
    // C1, C2, C4: 1 000 rows in five pages of 200; no repeat, no gap, no `links.next` on the last.
    const rows = await createNamedCollection(request, tenantA, uniqueName('acc_p108k_rows'), [
      { name: 'label', type: 'STRING' },
    ], true, {canRead: true, canCreate: true});
    try {
      const created: string[] = [];
      for (let start = 0; start < 1000; start += 25) {
        const batch = await Promise.all(
          Array.from({ length: 25 }, (_, i) => createRecord(request, tenantA, rows.name, { label: `r${start + i}` })),
        );
        created.push(...batch.map((row) => row.id));
      }
      for (const sort of ['', '&sort=-createdAt', '&sort=id']) {
        const read: string[] = [];
        let after: string | null = '';
        let pages = 0;
        while (after !== null) {
          const reply = await list(request, rows.name, `page[after]=${encodeURIComponent(after)}&page[size]=200${sort}`);
          read.push(...idsOf(reply));
          pages += 1;
          expect(pages, `sort${sort}`).toBeLessThanOrEqual(5);
          after = nextCursor(reply);
        }
        expect(pages, `sort${sort}`).toBe(5);
        expect(new Set(read).size, `sort${sort}`).toBe(1000);
        expect([...read].sort(), `sort${sort}`).toEqual([...created].sort());
        // The cursor order is the offset list's order.
        const offset: string[] = [];
        for (let page = 1; page <= 5; page += 1) {
          offset.push(...idsOf(await list(request, rows.name, `page[number]=${page}&page[size]=200${sort}`)));
        }
        expect(read, `sort${sort}`).toEqual(offset);
      }
    } finally {
      await deleteCollection(request, tenantA, rows);
    }
  });

  test('a cursor page has no total', async ({ request }) => {
    // C3: no `meta.page.total`, no `links.last` or `links.prev`; `links.first` starts over.
    const first = await list(request, accounts(), 'page[after]=&page[size]=2');
    expect(idsOf(first)).toHaveLength(2);
    const page = pageOf(first);
    expect(page).toMatchObject({ size: 2 });
    for (const name of ['total', 'totalPages', 'number']) {
      expect(page[name], `meta.page.${name}`).toBeUndefined();
    }
    const links = linksOf(first);
    expect(links.last).toBeUndefined();
    expect(links.prev).toBeUndefined();
    expect(paramsOf(links.first).get('page[after]')).toBe('');
    const after = nextCursor(first);
    expect(after).not.toBeNull();
    const second = await list(request, accounts(), `page[after]=${encodeURIComponent(after ?? '')}&page[size]=2`);
    expect(idsOf(second)).toHaveLength(2);
    expect(nextCursor(second)).toBeNull();
    // The two pages are the default order, the offset list's.
    expect([...idsOf(first), ...idsOf(second)]).toEqual(idsOf(await list(request, accounts(), '')));
  });

  test('a cursor with another sort is refused', async ({ request }) => {
    // C1: only `createdAt` and `id` keys page by cursor.
    const other = await call(request, tenantA, 'GET', `/api/${accounts()}?page[after]=&sort=slug`);
    expect(expectError(other, 400, 'INVALID_QUERY').source).toEqual({ parameter: 'page[after]' });
    // C3: a cursor made for one sort is refused under another, and a malformed one too.
    const descending = await list(request, accounts(), 'page[after]=&page[size]=1&sort=-createdAt');
    const cursor = nextCursor(descending);
    expect(cursor).not.toBeNull();
    const crossed = await call(request, tenantA, 'GET', `/api/${accounts()}?page[after]=${encodeURIComponent(cursor ?? '')}&page[size]=1`);
    expect(expectError(crossed, 400, 'INVALID_QUERY').source).toEqual({ parameter: 'page[after]' });
    const garbage = await call(request, tenantA, 'GET', `/api/${accounts()}?page[after]=not-a-cursor`);
    expect(expectError(garbage, 400, 'INVALID_QUERY').source).toEqual({ parameter: 'page[after]' });
  });

  test('page[after] with page[number] is refused', async ({ request }) => {
    // C1: one paging family per request.
    const both = await call(request, tenantA, 'GET', `/api/${accounts()}?page[after]=&page[number]=1`);
    expect(expectError(both, 400, 'INVALID_QUERY').source).toEqual({ parameter: 'page[after]' });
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
    // C12, C29: checked before SQL; no sqlState, no PostgreSQL text. Spec p2/40 C15: the error
    // names the parameter only (`source.parameter`), the field in `meta.field`.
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
      expect(error.source, query).toEqual({ parameter: query.slice(0, query.indexOf('=')) });
      expect(error.meta?.field, query).toBe(field);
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
      expect(error.source, query).toEqual({ parameter });
      expect(error.meta?.field, query).toBe(field);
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
    // C14; spec p2/40 C15: `source.parameter` as sent and nothing else in `source` (a GET has no
    // request document to point into); the field, when there is one, is `meta.field`.
    const cases: ReadonlyArray<readonly [string, string, string | undefined]> = [
      ['filter[nope][eq]=1', 'filter[nope][eq]', 'nope'],
      ['filter[nope]=1', 'filter[nope]', 'nope'],
      ['filter[slug][like]=a', 'filter[slug][like]', undefined],
      ['filter[score][eq]=abc', 'filter[score][eq]', 'score'],
      ['sort=slug,-nope', 'sort', 'nope'],
      [`fields[${accounts()}]=nope`, `fields[${accounts()}]`, 'nope'],
    ];
    for (const [query, parameter, field] of cases) {
      const reply = await call(request, tenantA, 'GET', `/api/${accounts()}?${query}`);
      const error = expectError(reply, 400, 'INVALID_QUERY');
      expect(error.source, query).toEqual({ parameter });
      if (field !== undefined) {
        expect(error.meta?.field, query).toBe(field);
      }
      expect(error.meta?.requestId, query).toBeTruthy();
    }
  });

  test('get by id applies sparse fieldsets like the list', async ({ request }) => {
    // C16: today GET by id drops the audit attributes and ignores unknown names. Spec p2/40 A5:
    // exactly the named fields.
    const plain = await call(request, tenantA, 'GET', `/api/${accounts()}/${seed.acme.id}`);
    expect(plain.status, show(plain)).toBe(200);

    const sparse = await call(request, tenantA, 'GET', `/api/${accounts()}/${seed.acme.id}?fields[${accounts()}]=name`);
    expect(sparse.status, show(sparse)).toBe(200);
    expect(Object.keys(resourceOf(sparse).attributes)).toEqual(['name']);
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
    expect(pageOf(first).total).toBe(3);
    const next = linksOf(first).next;
    expect(typeof next, show(first)).toBe('string');
    const params = new URL(String(next), 'http://link.invalid').searchParams;
    expect(params.getAll('filter[slug][in]').sort()).toEqual(['acme', 'beta', 'gamma']);
    expect(params.get('page[number]')).toBe('2');

    // Following the link answers page 2 of the same three records.
    const path = new URL(String(next), 'http://link.invalid');
    const second = await call(request, tenantA, 'GET', `/api/${accounts()}?${path.searchParams.toString()}`);
    expect(second.status, show(second)).toBe(200);
    expect(pageOf(second)).toMatchObject({ total: 3, number: 2 });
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
    ], true, {canRead: true, canCreate: true});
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
      await deleteCollection(request, tenantA, words);
    }
  });
});
