/**
 * P2.32 — a tenant's search sees only that tenant's records (kn-dev spec specs/p2/32-search.md,
 * R14). Draft contract: not implemented, not runtime evidence.
 *
 * Two tenants hold the same word. Each finds its own record and never the other's. Environment:
 * see support/events.ts; the second tenant is TENANT_B_BASE_URL and TENANT_B_TOKEN.
 */
import { expect, test, type APIRequestContext } from '@playwright/test';
import {
  type Client,
  type Fixture,
  EVENT_TIMEOUT_MS,
  call,
  createFixture,
  createRecord,
  deleteFixture,
  isRecord,
  makeSearchable,
  searchToken,
  tenantA,
  tenantB,
} from '../support/events';
import { forSlice } from '../support/slices';

async function foundIds(request: APIRequestContext, client: Client, term: string): Promise<string[]> {
  const search = await call(request, client, 'GET', `/api/_search?filter[text]=${term}&page[size]=100`);
  expect(search.status, JSON.stringify(search.body).slice(0, 1000)).toBe(200);
  return Array.isArray(search.body.data) ? search.body.data.filter(isRecord).map((hit) => String(hit.id)) : [];
}

async function seed(request: APIRequestContext, client: Client, fixture: Fixture, term: string): Promise<string> {
  const created = await createRecord(request, client, fixture, { name: term, code: term, body: term });
  expect(created.status, JSON.stringify(created.body).slice(0, 1000)).toBe(201);
  const data = created.body.data;
  return isRecord(data) ? String(data.id) : '';
}

test.describe('search isolation', forSlice('p2/32'), () => {
  test("a tenant never finds another tenant's record", async ({ request }) => {
    expect(tenantB, 'needs TENANT_B_BASE_URL/TENANT_B_TOKEN').not.toBeNull();
    const other = tenantB!;
    const [fixtureA, fixtureB] = [await createFixture(request, tenantA), await createFixture(request, other)];
    try {
      const term = searchToken();
      await makeSearchable(request, tenantA, fixtureA, 'name');
      await makeSearchable(request, other, fixtureB, 'name');
      const [idA, idB] = [await seed(request, tenantA, fixtureA, term), await seed(request, other, fixtureB, term)];
      await expect.poll(async () => foundIds(request, tenantA, term), { timeout: EVENT_TIMEOUT_MS }).toEqual([idA]);
      await expect.poll(async () => foundIds(request, other, term), { timeout: EVENT_TIMEOUT_MS }).toEqual([idB]);
      expect(await foundIds(request, tenantA, term)).not.toContain(idB);
    } finally {
      await deleteFixture(request, tenantA, fixtureA);
      await deleteFixture(request, other, fixtureB);
    }
  });
});
