/**
 * P9.11 — kn-billing sells plans to nodes (spec: kn-dev/specs/p9/11-node-quotas-and-metering.md →
 * R40, R42, R47; built in kelta-io/kn-billing's own PR). Kelta Next suite, black-box: the refusals
 * a node checkout makes before it calls Stripe. The redirect, the webhook and the entitlements
 * row are kn-billing's own tests (spec §6).
 * Environment: support/org-tree.ts and support/sign-in.ts (OIDC_*), and kn-billing at the version
 * that carries node plans, by one of (support/billing-node.ts, spec p9/14 C17): KN_BILLING_URL
 * (kn-billing's own address: the module fixture proxies it, PLATFORM_TOKEN registers it, and the
 * file installs it in tenant A unless it is there, and removes what it installed), or
 * KN_BILLING_INSTALLED=1 (already installed and enabled in tenant A). Without either every case
 * skips. ADMIN_TOKEN writes `kn_billing_plans` (System Administrator holds `KN_BILLING__MANAGE`)
 * and deletes them again.
 */
import { test, expect, type APIRequestContext } from '@playwright/test';

import { admin, call, checkHeadroom, expectError, resourceOf, RUN, shapeTypes, type ApiResult, type Client } from '../support/org-tree';
import { buildWorld, tearDown, type World } from '../support/reach';
import { issuer, oidcClient, SIGN_IN_WAIT } from '../support/sign-in';
import { forSlice } from '../support/slices';
import { billingInstalled, billingUrl, setUpBilling, tearDownBilling, type BillingSetup } from '../support/billing-node';

const PLANS = 'kn_billing_plans';

function routeCall(request: APIRequestContext, client: Client, route: string, plan: string): Promise<ApiResult> {
  return call(request, client, 'POST', `/modules/kn-billing/${route}`, { data: { type: route, attributes: { plan } } });
}

async function createPlan(request: APIRequestContext, tag: string, attributes: Record<string, unknown>): Promise<string> {
  const code = `acc-node-${tag}-${RUN}`.toLowerCase();
  const result = await call(request, admin, 'POST', `/api/${PLANS}`, {
    data: {
      type: PLANS,
      attributes: { code, name: `Plan ${code}`, kind: 'subscription', active: true, stripePriceId: `price_${tag}_${RUN}`, ...attributes },
    },
  });
  expect(result.status, `create plan ${code}: ${JSON.stringify(result.body)}`).toBe(201);
  return resourceOf(result).id;
}

test.describe('P9.11 node plans', forSlice('p9/11'), () => {
  test.skip(issuer === null || oidcClient === null, SIGN_IN_WAIT);
  test.skip(billingUrl === null && !billingInstalled, 'neither KN_BILLING_URL nor KN_BILLING_INSTALLED=1 is set: kn-billing is not in tenant A');

  let billing: BillingSetup | undefined;

  let world: World | undefined;
  const plans: string[] = [];
  const shape = shapeTypes('nb');
  let customerPlan = '';
  let resellerPlan = '';

  test.beforeAll(async ({ playwright, request }) => {
    test.setTimeout(240_000);
    await checkHeadroom(request);
    billing = await setUpBilling(request);
    test.skip(billing.skip !== null, billing.skip ?? '');
    world = await buildWorld(playwright, request, 'nb');
    customerPlan = await createPlan(request, 'cust', { audience: 'node', nodeTypes: [shape.customer] });
    resellerPlan = await createPlan(request, 'resl', { audience: 'node', nodeTypes: [shape.reseller] });
    plans.push(customerPlan, resellerPlan);
  });

  test.afterAll(async ({ request }) => {
    for (const id of plans) {
      const result = await call(request, admin, 'DELETE', `/api/${PLANS}/${id}`);
      expect([204, 404], `clean up plan ${id}: ${JSON.stringify(result.body)}`).toContain(result.status);
    }
    await tearDown(request, world);
    await tearDownBilling(request, billing);
  });

  function w(): World {
    return world as World;
  }

  test('a node plan needs node types', async ({ request }) => {
    // R40: audience node without nodeTypes is refused by kn-billing's packaged validation rule
    const code = `acc-node-bad-${RUN}`.toLowerCase();
    const result = await call(request, admin, 'POST', `/api/${PLANS}`, {
      data: { type: PLANS, attributes: { code, name: code, kind: 'subscription', active: true, audience: 'node' } },
    });
    expectError(result, 422, 'VALIDATION_RULE_FAILED', '/data/attributes/nodeTypes');
  });

  test('a plan cannot be created below the root', async ({ request }) => {
    // R40: plans are tenant-scoped; bound at A1, even a System Administrator cannot write one
    const code = `acc-node-a1-${RUN}`.toLowerCase();
    const result = await call(request, w().atA1, 'POST', `/api/${PLANS}`, {
      data: { type: PLANS, attributes: { code, name: code, kind: 'subscription', active: true, audience: 'node', nodeTypes: [shape.customer] } },
    });
    if (result.status === 201) plans.push(resourceOf(result).id);
    expectError(result, 403, 'ORG_NODE_READ_ONLY');
  });

  test('a node checkout at the root is refused', async ({ request }) => {
    // R42 (2): tenant A's admin is bound at the root
    expectError(await routeCall(request, admin, 'node-checkout-sessions', customerPlan), 422, 'BILLING_NODE_REQUIRED');
  });

  test('a node checkout for another node type is refused', async ({ request }) => {
    // R42 (4): bound at A1 (a customer), a reseller plan is not purchasable
    expectError(await routeCall(request, w().atA1, 'node-checkout-sessions', resellerPlan), 422, 'BILLING_PLAN_NOT_PURCHASABLE');
  });

  test('the member checkout refuses a node plan', async ({ request }) => {
    // R47: the member route sells member plans only
    expectError(await routeCall(request, admin, 'checkout-sessions', customerPlan), 422, 'BILLING_PLAN_NOT_PURCHASABLE');
  });
});
