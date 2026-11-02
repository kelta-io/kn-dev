/**
 * P2.03 — `include` on list and get: the `included` resources and their `type`/`id` linkage
 * (kn-dev spec p1/08 C33; inventory row `core.query.includes`).
 *
 * Kelta Next suite. The former `@contract` cases of kn-acceptance's api/tests/records/include.spec.ts,
 * ported with Kelta Next's shape only (kn-dev spec ops/acceptance-in-kn-dev.md §4). They check which
 * resources `included` holds, by `type` and `id`, and that each points back at the primary data
 * through its relationship; never the order, a duplicate entry or the attribute set.
 *
 * Kelta Next serves `include` from slice p2/03: the describe takes `forSlice('p2/03')`
 * (../support/slices.ts), which tags every case `@p2-03` and skips it until the stack has built
 * the slice. Until then `include` answers 400 (list-query.spec.ts › include is 400 in Phase 1,
 * which skips exactly when these run). With every case skipped, the hooks do not run either.
 *
 * Fixture (../support/records.ts seedRecordFixture): accounts acme (region reg-1), beta (no
 * region), gamma (reg-2), acmelabs (no region); contacts con-1 and con-2 under acme, con-3 under
 * beta. `include=region` names the LOOKUP field; `include=<contacts collection>` names the
 * collection whose MASTER_DETAIL points at accounts (has-many). Environment: see
 * ../support/records.ts.
 */
import { expect, test, type APIRequestContext } from '@playwright/test';
import {
  call,
  createRecordFixture,
  deleteRecordFixture,
  gateOnRecordSlices,
  isRecord,
  seedRecordFixture,
  show,
  tenantA,
  uniqueName,
  type ApiResult,
  type RecordFixture,
  type Seed,
} from '../support/records';
import { forSlice } from '../support/slices';

/** `type:id` of a resource identifier. */
function keyOf(value: unknown): string {
  return isRecord(value) ? `${String(value.type)}:${String(value.id)}` : String(value);
}

/** The `included` member: an array of resources. */
function includedOf(result: ApiResult): Record<string, unknown>[] {
  const included = result.body.included;
  expect(Array.isArray(included), `included in ${show(result)}`).toBe(true);
  return (included as unknown[]).filter(isRecord);
}

/** The distinct `type:id` keys of `included`, sorted. */
function includedKeys(result: ApiResult): string[] {
  return [...new Set(includedOf(result).map(keyOf))].sort();
}

/** The `{type, id}` a resource's relationship names, as `type:id`, or null. */
function linkOf(resource: Record<string, unknown>, field: string): string | null {
  const relationships = resource.relationships;
  const entry = isRecord(relationships) ? relationships[field] : undefined;
  const data = isRecord(entry) ? entry.data : undefined;
  return isRecord(data) ? keyOf(data) : null;
}

test.describe('P2.03 record include', forSlice('p2/03'), () => {
  gateOnRecordSlices();

  let fx: RecordFixture | null = null;
  let seed: Seed = {};

  test.beforeAll(async ({ playwright }) => {
    test.setTimeout(180_000);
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

  test('list include by field name', async ({ request }) => {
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

  test('list include has-many', async ({ request }) => {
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

  test('get include by field name', async ({ request }) => {
    const f = fixture();
    const reply = await get(request, `/api/${f.accounts.name}/${seed.acme.id}?include=region`);
    expect(includedKeys(reply)).toEqual([key(f.regions.name, 'reg-1')]);
    const data = reply.body.data;
    expect(isRecord(data) ? linkOf(data, 'region') : null).toBe(key(f.regions.name, 'reg-1'));
  });

  test('get include has-many', async ({ request }) => {
    const f = fixture();
    const reply = await get(request, `/api/${f.accounts.name}/${seed.acme.id}?include=${f.contacts.name}`);
    expect(includedKeys(reply)).toEqual([key(f.contacts.name, 'con-1'), key(f.contacts.name, 'con-2')].sort());
    for (const contact of includedOf(reply)) {
      expect(linkOf(contact, 'account'), `account of ${String(contact.id)}`).toBe(key(f.accounts.name, 'acme'));
    }
  });
});
