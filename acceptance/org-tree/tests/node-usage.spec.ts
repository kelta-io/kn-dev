/**
 * P9.11 — usage per node (spec: kn-dev/specs/p9/11-node-quotas-and-metering.md → R23–R26).
 * Kelta Next suite, black-box. p9/03's fixture (support/reach.ts): root → A (reseller) → {A1, A2}
 * (customer), and B; a person holding System Administrator at A and at A1.
 * Environment: support/org-tree.ts and support/sign-in.ts (OIDC_ISSUER, OIDC_CLIENT_ID and
 * OIDC_REDIRECT_URI required); MEMBER_TOKEN opens the permission case. USAGE_WAIT_MS (60000)
 * bounds the wait for the edge's usage report.
 */
import { test, expect } from '@playwright/test';

import { call, checkHeadroom, expectError, expectStatus, member, resourcesOf, shapeTypes, sleep } from '../support/org-tree';
import { buildWorld, tearDown, type World } from '../support/reach';
import { createQuota, dropQuotas, dropRecords, fill, meterOf, metersOf, quotaName, readUsage, usageOf } from '../support/node-quotas';
import { issuer, oidcClient, SIGN_IN_WAIT } from '../support/sign-in';
import { forSlice } from '../support/slices';

const USAGE_WAIT_MS = Number(process.env.USAGE_WAIT_MS ?? '60000');

test.describe('P9.11 usage per node', forSlice('p9/11'), () => {
  test.skip(issuer === null || oidcClient === null, SIGN_IN_WAIT);

  let world: World | undefined;
  let quota: string | undefined;
  let quotaKey = '';
  const records: string[] = [];
  const shape = shapeTypes('nu');

  test.beforeAll(async ({ playwright, request }) => {
    test.setTimeout(240_000);
    await checkHeadroom(request);
    world = await buildWorld(playwright, request, 'nu');
    quotaKey = quotaName('u1');
    quota = await createQuota(request, {
      name: quotaKey,
      meter: 'records',
      collection: world.nodeCol.name,
      nodeTypes: [shape.reseller],
      entitlement: 'acc.u1',
      default: 10,
    });
    records.push(...(await fill(request, world.nodeCol, 'u-a1', world.tree.a1, 2)));
    records.push(...(await fill(request, world.nodeCol, 'u-a2', world.tree.a2, 1)));
  });

  test.afterAll(async ({ request }) => {
    if (world !== undefined) await dropRecords(request, world.nodeCol, records);
    if (quota !== undefined) await dropQuotas(request, [quota]);
    await tearDown(request, world);
  });

  function w(): World {
    return world as World;
  }

  test("a node's usage lists its meters", async ({ request }) => {
    // R23: the standard meters in order, then the quota's; a limit only on the capped quota meter;
    // a period only on api-calls and flow-runs
    const usage = await usageOf(request, w().atA, w().tree.a);
    const names = metersOf(usage).map((entry) => entry.meter);
    expect(names.slice(0, 5)).toEqual(['seats', 'portal-seats', 'nodes', 'api-calls', 'flow-runs']);
    expect(names).toContain(`quota:${quotaKey}`);
    const capped = meterOf(usage, `quota:${quotaKey}`);
    expect(capped).toMatchObject({ limit: 10, limitSource: 'default' });
    for (const name of ['seats', 'nodes']) {
      expect(meterOf(usage, name).limit ?? null).toBeNull();
      expect(meterOf(usage, name).periodStart).toBeUndefined();
    }
    for (const name of ['api-calls', 'flow-runs']) {
      expect(typeof meterOf(usage, name).periodStart).toBe('string');
      expect(typeof meterOf(usage, name).periodEnd).toBe('string');
    }
  });

  test('usage rolls up the tree', async ({ request }) => {
    // R2, R11, R23: A's records are A1's two and A2's one; A has none of its own; A has two
    // child nodes; its seats are the person's two assignments (at A and at A1)
    const atA = await usageOf(request, w().atA, w().tree.a);
    expect(meterOf(atA, `quota:${quotaKey}`)).toMatchObject({ used: 3, direct: 0 });
    expect(meterOf(atA, 'nodes')).toMatchObject({ used: 2, direct: 2 });
    expect(meterOf(atA, 'seats')).toMatchObject({ used: 2, direct: 1 });
    const atA1 = await usageOf(request, w().atA, w().tree.a1);
    expect(meterOf(atA1, `quota:${quotaKey}`)).toMatchObject({ used: 2, direct: 2 });
    expect(meterOf(atA1, `quota:${quotaKey}`).limit ?? null, 'a customer is not capped by a reseller quota').toBeNull();
  });

  test('children are listed with filter[parent]', async ({ request }) => {
    // R24: A's children, A1 then A2 (sorted by node name)
    const result = await readUsage(request, w().atA, `?filter[parent][eq]=${w().tree.a}`);
    expectStatus(result, 200);
    expect(resourcesOf(result).map((row) => row.id)).toEqual([w().tree.a1, w().tree.a2]);
  });

  test('usage needs a filter', async ({ request }) => {
    // R24: neither filter, or both, is INVALID_QUERY
    expectError(await readUsage(request, w().atA, ''), 400, 'INVALID_QUERY');
    expectError(await readUsage(request, w().atA, `?filter[orgNode][eq]=${w().tree.a}&filter[parent][eq]=${w().tree.a}`), 400, 'INVALID_QUERY');
  });

  test('usage is read only in reach', async ({ request }) => {
    // R24: bound at A1, A and B are missing; A1 is read; B's children are an empty page
    expectError(await readUsage(request, w().atA1, `?filter[orgNode][eq]=${w().tree.a}`), 404, 'NOT_FOUND');
    expectError(await readUsage(request, w().atA1, `?filter[orgNode][eq]=${w().tree.b}`), 404, 'NOT_FOUND');
    await usageOf(request, w().atA1, w().tree.a1);
    const children = await readUsage(request, w().atA1, `?filter[parent][eq]=${w().tree.b}`);
    expectStatus(children, 200);
    expect(resourcesOf(children)).toEqual([]);
  });

  test("API calls are counted at the caller's node", async ({ request }) => {
    // R26: calls bound at A1 count at A1, and in A's subtree; the edge reports in batches
    test.setTimeout(USAGE_WAIT_MS + 30_000);
    const before = meterOf(await usageOf(request, w().atA, w().tree.a1), 'api-calls').direct;
    for (let n = 0; n < 3; n += 1) {
      expectStatus(await call(request, w().atA1, 'GET', `/api/${w().nodeCol.name}?page[size]=1`), 200);
    }
    const deadline = Date.now() + USAGE_WAIT_MS;
    let seen = before;
    while (Date.now() < deadline) {
      seen = meterOf(await usageOf(request, w().atA, w().tree.a1), 'api-calls').direct;
      if (seen >= before + 3) break;
      await sleep(2_000);
    }
    expect(seen, "A1's direct API calls").toBeGreaterThanOrEqual(before + 3);
    const atA = meterOf(await usageOf(request, w().atA, w().tree.a), 'api-calls');
    expect(atA.used, "A's subtree includes A1's calls").toBeGreaterThanOrEqual(seen);
  });

  test('usage needs VIEW_NODE_USAGE', async ({ request }) => {
    // R25: a Standard User (no VIEW_NODE_USAGE) is refused
    test.skip(member === null, 'MEMBER_TOKEN is not set');
    if (member === null) return;
    expectError(await readUsage(request, member, `?filter[orgNode][eq]=${w().tree.a}`), 403, 'FORBIDDEN');
  });
});
