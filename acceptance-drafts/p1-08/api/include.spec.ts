/**
 * P1.08 — `include` on list and get: the `included` resources and their `type`/`id` linkage
 * (inventory row `core.query.includes`; spec Q1, C33; review 2026-11-01, finding 3).
 *
 * `@contract`: runs on today's Kelta first, then on Kelta Next from `KN_PHASE` 2, when Phase 2
 * builds `include`. In Phase 1 Kelta Next answers `include` with `400` (C33,
 * `kn/api/list-query.spec.ts › include is 400 in Phase 1`), so these cases skip there. Status:
 * not yet run. Destination: kn-acceptance `api/tests/records/` (README.md → Landing).
 *
 * Client-read only (ROADMAP → Acceptance): which resources `included` holds, by `type` and `id`,
 * and that each points back at the primary data through its relationship. Never the order, a
 * duplicate entry (today `include=region,regions` lists a region twice) or the attribute set.
 *
 * Fixture (support.ts `seedRecordFixture`): accounts acme (region reg-1), beta (no region),
 * gamma (reg-2), acmelabs (no region); contacts con-1 and con-2 under acme, con-3 under beta.
 * `include=region` names the LOOKUP field; `include=<contacts collection>` names the collection
 * whose MASTER_DETAIL points at accounts (has-many).
 */
import { expect, test, type APIRequestContext } from '@playwright/test';
import {
  call,
  createRecordFixture,
  deleteRecordFixture,
  HTTP_SLICES,
  isRecord,
  KELTA_NEXT,
  KN_PHASE,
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

/** `type:id` of a resource identifier. */
function keyOf(value: unknown): string {
  return isRecord(value) ? `${String(value.type)}:${String(value.id)}` : String(value);
}

/** The `included` member: an array of resources. */
function includedOf(reply: ApiResult): Record<string, unknown>[] {
  const included = reply.body.included;
  expect(Array.isArray(included), `included in ${show(reply)}`).toBe(true);
  return (included as unknown[]).filter(isRecord);
}

/** The distinct `type:id` keys of `included`, sorted. */
function includedKeys(reply: ApiResult): string[] {
  return [...new Set(includedOf(reply).map(keyOf))].sort();
}

/** The `{type, id}` a resource's relationship names, as `type:id`, or null. */
function linkOf(resource: Record<string, unknown>, field: string): string | null {
  const relationships = resource.relationships;
  const entry = isRecord(relationships) ? relationships[field] : undefined;
  const data = isRecord(entry) ? entry.data : undefined;
  return isRecord(data) ? keyOf(data) : null;
}

test.describe('P1.08 include', () => {
  test.skip(KELTA_NEXT && KN_PHASE < 2, 'Kelta Next serves include from Phase 2 (spec C33)');
  test.skip(!slicesBuilt(...HTTP_SLICES), runsWhen(...HTTP_SLICES));

  let fx: RecordFixture | null = null;
  let seed: Seed = {};

  test.beforeAll(async ({ playwright }) => {
    const context = await playwright.request.newContext();
    try {
      fx = await createRecordFixture(context, tenantA, uniqueName('acc_p108i'));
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

  /** `type:id` of a seeded record of `collection`. */
  function key(collection: string, label: string): string {
    return `${collection}:${seed[label].id}`;
  }

  async function get(request: APIRequestContext, path: string): Promise<ApiResult> {
    const reply = await call(request, tenantA, 'GET', path);
    expect(reply.status, `${path}: ${show(reply)}`).toBe(200);
    return reply;
  }

  test('list include by field name', CONTRACT, async ({ request }) => {
    const f = fixture();
    const reply = await get(request, `/api/${f.accounts.name}?include=region`);
    expect(includedKeys(reply)).toEqual([key(f.regions.name, 'reg-1'), key(f.regions.name, 'reg-2')].sort());

    // Every region an account names is included.
    const included = new Set(includedKeys(reply));
    const data = reply.body.data;
    expect(Array.isArray(data), show(reply)).toBe(true);
    for (const account of (data as unknown[]).filter(isRecord)) {
      const link = linkOf(account, 'region');
      if (link !== null) {
        expect(included.has(link), `${String(account.id)} names ${link}`).toBe(true);
      }
    }
  });

  test('list include has-many', CONTRACT, async ({ request }) => {
    const f = fixture();
    const reply = await get(request, `/api/${f.accounts.name}?include=${f.contacts.name}`);
    expect(includedKeys(reply)).toEqual(
      [key(f.contacts.name, 'con-1'), key(f.contacts.name, 'con-2'), key(f.contacts.name, 'con-3')].sort(),
    );
    // Each included child points at its account.
    const parents = new Map([
      [seed['con-1'].id, key(f.accounts.name, 'acme')],
      [seed['con-2'].id, key(f.accounts.name, 'acme')],
      [seed['con-3'].id, key(f.accounts.name, 'beta')],
    ]);
    for (const contact of includedOf(reply)) {
      expect(linkOf(contact, 'account'), `account of ${String(contact.id)}`).toBe(parents.get(String(contact.id)));
    }
  });

  test('get include by field name', CONTRACT, async ({ request }) => {
    const f = fixture();
    const reply = await get(request, `/api/${f.accounts.name}/${seed.acme.id}?include=region`);
    expect(includedKeys(reply)).toEqual([key(f.regions.name, 'reg-1')]);
    expect(isRecord(reply.body.data) ? linkOf(reply.body.data, 'region') : null).toBe(key(f.regions.name, 'reg-1'));
  });

  test('get include has-many', CONTRACT, async ({ request }) => {
    const f = fixture();
    const reply = await get(request, `/api/${f.accounts.name}/${seed.acme.id}?include=${f.contacts.name}`);
    expect(includedKeys(reply)).toEqual([key(f.contacts.name, 'con-1'), key(f.contacts.name, 'con-2')].sort());
    for (const contact of includedOf(reply)) {
      expect(linkOf(contact, 'account'), `account of ${String(contact.id)}`).toBe(key(f.accounts.name, 'acme'));
    }
  });
});
