/**
 * P9.11 — a node's share of the tenant's request rate (spec:
 * kn-dev/specs/p9/11-node-quotas-and-metering.md → R17, R18, R21, R22). Kelta Next suite,
 * black-box. p9/03's fixture (support/reach.ts): root → A (reseller) → {A1, A2} (customer), and B;
 * a person holding System Administrator at A and at A1.
 * Environment: support/org-tree.ts and support/sign-in.ts (OIDC_*). The admission case also needs
 * PLATFORM_TOKEN and ALLOW_MUTATION=1: it gives tenant A a finite daily budget
 * (`quota.api-calls-per-day` is protected) and puts the old value back.
 */
import { test, expect } from '@playwright/test';

import {
  admin,
  adminSetting,
  ALLOW_MUTATION,
  call,
  checkHeadroom,
  expectError,
  ownTenantId,
  platform,
  restoreTenantValue,
  setTenantValue,
  tenantValue,
  sleep,
  until,
  type ApiResult,
} from '../support/org-tree';
import { buildWorld, tearDown, type World } from '../support/reach';
import { dropValues, postNodeValue, setNodeValue } from '../support/branding';
import { API_CALLS_PER_DAY, NODE_SHARE } from '../support/node-quotas';
import { issuer, oidcClient, SIGN_IN_WAIT } from '../support/sign-in';
import { forSlice } from '../support/slices';

test.describe('P9.11 node rate shares', forSlice('p9/11'), () => {
  test.skip(issuer === null || oidcClient === null, SIGN_IN_WAIT);

  let world: World | undefined;

  test.beforeAll(async ({ playwright, request }) => {
    test.setTimeout(240_000);
    await checkHeadroom(request);
    world = await buildWorld(playwright, request, 'nr');
  });

  test.afterAll(async ({ request }) => {
    await tearDown(request, world);
  });

  function w(): World {
    return world as World;
  }

  test('the node share is an org-node setting, not protected', async ({ request }) => {
    // R17 (spec §10 D1): owner core, category rate (core decides the node key), admin exposure,
    // not protected, default null. Its one scope is org-node: the default is the definition's, so R18's platform
    // refusal is the generic SCOPE_NOT_ALLOWED
    const { resource } = await adminSetting(request, admin, NODE_SHARE);
    const definition = resource.attributes.definition as Record<string, unknown>;
    expect(definition).toMatchObject({ category: 'rate', exposure: 'admin', protected: false, owner: 'core' });
    expect(definition.allowedScopes).toEqual(['org-node']);
    expect(definition.nodeAdminEditable ?? false).toBe(false);
  });

  test('a platform value of the node share is refused', async ({ request }) => {
    // R18: the platform holds only the definition's default; a tenant value is refused the same way
    test.skip(platform === null, 'PLATFORM_TOKEN is not set');
    if (platform === null) return;
    const result = await postNodeValue(request, platform, NODE_SHARE, null, 0.5, 'platform');
    expectError(result, 400, 'SCOPE_NOT_ALLOWED');
    expectError(await postNodeValue(request, admin, NODE_SHARE, null, 0.5, 'tenant'), 400, 'SCOPE_NOT_ALLOWED');
  });

  test('a node share out of range is refused', async ({ request }) => {
    // R17: the schema is user-share's: 0.001 ≤ share < 1, or null
    for (const value of [0, 1, 1.5]) {
      const result = await postNodeValue(request, admin, NODE_SHARE, w().tree.a1, value);
      expect(result.status, `share ${value}: ${JSON.stringify(result.body)}`).toBe(400);
    }
  });

  test("a node's share caps its subtree, not its sibling", async ({ request }) => {
    // R20–R22: with a finite daily budget, A1's share of 0.001 gives its key a burst of one, so
    // the second of three quick calls bound at A1 is a 429; bound at A (no share on its path), the
    // same three pass
    test.skip(platform === null || !ALLOW_MUTATION, 'needs PLATFORM_TOKEN and ALLOW_MUTATION=1');
    if (platform === null) return;
    test.setTimeout(120_000);
    const tenant = await ownTenantId(request, admin);
    const saved = await tenantValue(request, platform, tenant, API_CALLS_PER_DAY);
    const values: string[] = [];
    try {
      // 8 640 000 a day: 100 a second, a tenant burst of 1 000 at the default 10 s
      await setTenantValue(request, platform, tenant, API_CALLS_PER_DAY, 8_640_000);
      values.push(await setNodeValue(request, NODE_SHARE, w().tree.a1, 0.001));
      const path = `/api/${w().nodeCol.name}?page[size]=1`;
      // Past the stale-revision 503 of the budget change (spec p2/18 Admission item 6)
      await until(
        () => call(request, w().atA, 'GET', path),
        (result) => result.status !== 503,
      );
      await sleep(1_000);
      const fromA1: ApiResult[] = [];
      for (let n = 0; n < 3; n += 1) fromA1.push(await call(request, w().atA1, 'GET', path));
      const refused = fromA1.filter((result) => result.status === 429);
      expect(refused.length, `A1's calls: ${fromA1.map((result) => result.status).join(', ')}`).toBeGreaterThanOrEqual(1);
      expectError(refused[0], 429, 'RATE_LIMIT_EXCEEDED');
      for (let n = 0; n < 3; n += 1) {
        const result = await call(request, w().atA, 'GET', path);
        expect(result.status, 'A has no share: the tenant budget alone').toBe(200);
      }
    } finally {
      await dropValues(request, values);
      await restoreTenantValue(request, platform, tenant, API_CALLS_PER_DAY, saved);
    }
  });
});
