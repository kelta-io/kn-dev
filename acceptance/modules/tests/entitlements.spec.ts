/**
 * P4.13 entitlements and passes (kn-dev specs/p4/13-billing-entitlements.md §6): core's
 * `user-entitlements` and member quotas, then kn-billing's passes, entitlements, maintenance job and
 * `kn-billing.entitlements` port.
 *
 * Kelta Next only. Two groups, both serial:
 *
 * - **Core.** A fixture module installed by URL, with consent to write `user-entitlements`, stands
 *   in for the writer (spec C3). Its principal token comes from its `installed` notice. Rows of a
 *   scratch collection are counted per owner (`createdBy`): tenant A's admin, an `INTERNAL` user.
 * - **kn-billing.** As in billing.spec.ts: the platform admin registers kn-billing through the
 *   module fixture's proxy and tenant A's admin installs it in `beforeAll`. The buyer is tenant A's
 *   admin. Stripe events are signed by the case (support/billing.ts). They skip without
 *   `KN_BILLING_URL`, `PLATFORM_*` and the fixture's proxy.
 *
 * Status (2026-11-13): written with the spec, not yet run; every case skips until slice p4/13 is
 * built.
 */
import type { APIRequestContext } from '@playwright/test';

import { admin, call, expectError, isRecord, platformAdmin, resourceOf, show, type Client, type Resource } from '../support/api';
import {
  SUBSCRIPTIONS,
  awaitRecords,
  billingUnavailable,
  checkout,
  checkoutCompleted,
  deliver,
  installBilling,
  ledgerOf,
  proxyBilling,
  redirectUrlOf,
  registerBilling,
  removeBilling,
  stripeEvent,
  stripeIds,
  subscriptionObject,
  userIdOf,
  CHECKOUT_HOST,
  type BillingInstall,
} from '../support/billing';
import {
  ENTITLEMENTS_PORT,
  MAINTENANCE_TYPE,
  MEMBER_QUOTAS,
  PASSES,
  USER_ENTITLEMENTS,
  addRow,
  addRows,
  awaitEntitlements,
  createEntitledPlan,
  createMemberQuota,
  dropRow,
  entitlementKey,
  entitlementRowOf,
  expectMemberQuotaExceeded,
  passSession,
  passesOf,
  patchMemberQuota,
  patchPlan,
  postMemberQuota,
  runMaintenance,
  valuesOf,
  writeEntitlements,
} from '../support/entitlements';
import {
  APPLIES,
  blockersOf,
  dropVersionQuietly,
  installFixtureModule,
  permissionsOf,
  planOf,
  publishWithBaseUrl,
  readInstall,
  relatedId,
  storeVersion,
  uninstallModule,
  type FixtureInstall,
} from '../support/installs';
import { callPort, installPorts, outcomeOf, principalFor } from '../support/ports';
import { dropScratch, scratchCollection, type Scratch } from '../support/principals';
import { forSlice, sliceBuilt } from '../support/slices';
import { expect, test } from '../support/test';

const BUILT = ['p4/01', 'p4/02', 'p4/03', 'p4/04', 'p4/05', 'p4/13'];

const WRITER_GRANTS = [{ collection: USER_ENTITLEMENTS, actions: ['read', 'create', 'edit', 'delete'] as const }];

test.describe('P4.13 entitlements: core', forSlice('p4/13'), () => {
  test.describe.configure({ mode: 'serial' });
  test.skip(!BUILT.every(sliceBuilt), 'needs slices p4/01–p4/05 and p4/13: the writer is an install');

  let scratch: Scratch | null = null;
  let owner = '';
  const quotas: string[] = [];

  test.beforeAll(async ({ playwright }) => {
    const context = await playwright.request.newContext();
    scratch = await scratchCollection(context, admin);
    owner = await userIdOf(context, admin);
    await context.dispose();
  });

  test.afterAll(async ({ playwright }) => {
    const context = await playwright.request.newContext();
    for (const id of quotas) await dropRow(context, admin, MEMBER_QUOTAS, id);
    await dropScratch(context, admin, scratch);
    await context.dispose();
  });

  function counted(): Scratch {
    expect(scratch, 'the scratch collection exists').not.toBeNull();
    return scratch as Scratch;
  }

  async function quota(request: APIRequestContext, entitlement: string, limit: number | null, extra: Partial<Parameters<typeof createMemberQuota>[2]> = {}): Promise<Resource> {
    const made = await createMemberQuota(request, admin, { collection: counted().name, entitlement, default: limit, ...extra });
    quotas.push(made.id);
    return made;
  }

  /** Turns every member quota this group made inactive, so the next case counts afresh. */
  async function retire(request: APIRequestContext): Promise<void> {
    for (const id of quotas.splice(0)) await dropRow(request, admin, MEMBER_QUOTAS, id);
  }

  async function writer(request: APIRequestContext, moduleFixture: Parameters<typeof installFixtureModule>[2]): Promise<{ install: FixtureInstall; principal: Client }> {
    const space = moduleFixture.space('p413-writer');
    const install = await installFixtureModule(request, admin, moduleFixture, { space, grants: WRITER_GRANTS });
    const principal = await principalFor(admin, space);
    return { install, principal };
  }

  test('a member quota on a system or module collection, or with a bad where, is refused', async ({ request }) => {
    const key = entitlementKey();
    expectError(await postMemberQuota(request, admin, { collection: 'users', entitlement: key, default: 1 }), 422, 'MEMBER_QUOTA_COLLECTION_INVALID', '/data/attributes/collection');
    expectError(await postMemberQuota(request, admin, { collection: USER_ENTITLEMENTS, entitlement: key, default: 1 }), 422, 'MEMBER_QUOTA_COLLECTION_INVALID', '/data/attributes/collection');
    expectError(await postMemberQuota(request, admin, { collection: 'acc_no_such_collection', entitlement: key, default: 1 }), 422, 'MEMBER_QUOTA_COLLECTION_INVALID', '/data/attributes/collection');
    expectError(
      await postMemberQuota(request, admin, { collection: counted().name, entitlement: key, default: 1, where: { noSuchField: ['x'] } }),
      422,
      'MEMBER_QUOTA_WHERE_INVALID',
    );
    expectError(
      await postMemberQuota(request, admin, { collection: counted().name, entitlement: key, default: 1, where: { label: [] } }),
      422,
      'MEMBER_QUOTA_WHERE_INVALID',
    );
    const badKey = await postMemberQuota(request, admin, { collection: counted().name, entitlement: 'Not A Key', default: 1 });
    expect(badKey.status, show(badKey)).toBe(400);
  });

  test('with no entitlement row, a member quota caps each owner at its default', async ({ request }) => {
    const message = 'Your plan allows two of these.';
    const made = await quota(request, entitlementKey(), 2, { message });
    await addRows(request, admin, counted(), 2);
    expectMemberQuotaExceeded(await addRow(request, admin, counted()), made, 2, 2, message);
    // `null` means no limit (spec C4): the same owner is no longer capped.
    await patchMemberQuota(request, admin, made.id, { default: null });
    const free = await addRow(request, admin, counted());
    expect(free.status, show(free)).toBe(201);
    // `0` refuses the first row of a fresh quota.
    await retire(request);
    const none = await quota(request, entitlementKey(), 0, { where: { label: ['only-this-label'] } });
    expectMemberQuotaExceeded(await addRow(request, admin, counted(), 'only-this-label'), none, 0, 0);
    const other = await addRow(request, admin, counted(), 'another-label');
    expect(other.status, 'a row outside where is not counted').toBe(201);
    await retire(request);
  });

  test('a member quota for portal owners does not cap an internal owner', async ({ request }) => {
    await quota(request, entitlementKey(), 0, { appliesTo: ['PORTAL'] });
    const made = await addRow(request, admin, counted());
    expect(made.status, show(made)).toBe(201);
    await retire(request);
  });

  test('a delete frees room, and lowering the default removes nothing', async ({ request }) => {
    const label = `acc-free-${Date.now()}`;
    const made = await quota(request, entitlementKey(), 2, { where: { label: [label] } });
    const ids: string[] = [];
    for (let i = 0; i < 2; i += 1) {
      const row = await addRow(request, admin, counted(), label);
      expect(row.status, show(row)).toBe(201);
      ids.push(resourceOf(row).id);
    }
    expectMemberQuotaExceeded(await addRow(request, admin, counted(), label), made, 2, 2);
    expect((await call(request, admin, 'DELETE', `/api/${counted().name}/${ids[0]}`)).status).toBe(204);
    const again = await addRow(request, admin, counted(), label);
    expect(again.status, 'a delete frees room').toBe(201);
    await patchMemberQuota(request, admin, made.id, { default: 1 });
    const kept = await call(request, admin, 'GET', `/api/${counted().name}?filter[label][eq]=${label}`);
    expect(kept.status).toBe(200);
    expect((kept.body as { data: unknown[] }).data.length, 'lowering a limit removes nothing (R10)').toBe(2);
    expectMemberQuotaExceeded(await addRow(request, admin, counted(), label), made, 1, 2);
    await retire(request);
  });

  test('the tenant admin reads user-entitlements but cannot write them', async ({ request }) => {
    const read = await call(request, admin, 'GET', `/api/${USER_ENTITLEMENTS}?page[size]=1`);
    expect(read.status, show(read)).toBe(200);
    expectError(await writeEntitlements(request, admin, owner, { anything: 5 }), 403, 'FORBIDDEN');
  });

  test("the writer's row sets the owner's cap, and the default row covers owners without one", async ({ request, moduleFixture }) => {
    const key = entitlementKey();
    const { install, principal } = await writer(request, moduleFixture);
    try {
      const made = await quota(request, key, 0);
      // The default row: every owner without a row of their own gets 1.
      const fallback = await writeEntitlements(request, principal, null, { [key]: 1 });
      expect(fallback.status, show(fallback)).toBe(201);
      await addRows(request, admin, counted(), 1);
      expectMemberQuotaExceeded(await addRow(request, admin, counted()), made, 1, 1);
      // The owner's own row replaces the default row whole.
      const own = await writeEntitlements(request, principal, owner, { [key]: 3 });
      expect(own.status, show(own)).toBe(201);
      expect(resourceOf(own).attributes.provider, 'core stamps the writer').toBe(install.moduleId);
      await addRows(request, admin, counted(), 2);
      expectMemberQuotaExceeded(await addRow(request, admin, counted()), made, 3, 3);
      // `true` is no limit; `false` is 0.
      const ownId = resourceOf(own).id;
      const open = await call(request, principal, 'PATCH', `/api/${USER_ENTITLEMENTS}/${ownId}`, {
        data: { type: USER_ENTITLEMENTS, id: ownId, attributes: { values: { [key]: true } } },
      });
      expect(open.status, show(open)).toBe(200);
      expect((await addRow(request, admin, counted())).status).toBe(201);
      const shut = await call(request, principal, 'PATCH', `/api/${USER_ENTITLEMENTS}/${ownId}`, {
        data: { type: USER_ENTITLEMENTS, id: ownId, attributes: { values: { [key]: false } } },
      });
      expect(shut.status, show(shut)).toBe(200);
      expectMemberQuotaExceeded(await addRow(request, admin, counted()), made, 0, 4);
    } finally {
      await retire(request);
      await uninstallModule(request, admin, install);
    }
  });

  test('entitlement values outside the schema are refused', async ({ request, moduleFixture }) => {
    const { install, principal } = await writer(request, moduleFixture);
    try {
      for (const values of [
        { 'Bad Key': 1 },
        { [entitlementKey()]: -1 },
        { [entitlementKey()]: 1.5 },
        { [entitlementKey()]: { nested: true } },
        { [entitlementKey()]: [1, 2] },
        { [entitlementKey()]: ['a', 'a'] },
      ]) {
        const written = await writeEntitlements(request, principal, owner, values);
        expect(written.status, JSON.stringify(values)).toBe(400);
      }
    } finally {
      await uninstallModule(request, admin, install);
    }
  });

  test('a second install that would write user-entitlements is blocked at plan', async ({ request, moduleFixture }) => {
    const { install } = await writer(request, moduleFixture);
    let second: string | null = null;
    try {
      const space = moduleFixture.space('p413-second-writer');
      const published = publishWithBaseUrl(moduleFixture, space, {
        manifest: (manifest) => ({ ...manifest, permissions: permissionsOf(WRITER_GRANTS) }),
      });
      second = await storeVersion(request, admin, published);
      const plan = await planOf(request, admin, { operation: 'install', versionId: second });
      expect(plan.status, show(plan)).toBe(200);
      const blocker = blockersOf(plan).find((finding) => finding.code === 'ENTITLEMENTS_WRITER_CONFLICT');
      expect(blocker, JSON.stringify(blockersOf(plan))).toBeDefined();
      expect(blocker?.meta?.writer).toBe(install.moduleId);
    } finally {
      await dropVersionQuietly(request, admin, second);
      await uninstallModule(request, admin, install);
    }
  });

  test("uninstalling the writer deletes its rows, and owners fall back to the quota's default", async ({ request, moduleFixture }) => {
    const key = entitlementKey();
    const { install, principal } = await writer(request, moduleFixture);
    let removed = false;
    try {
      const made = await quota(request, key, 0);
      expect((await writeEntitlements(request, principal, owner, { [key]: null })).status).toBe(201);
      expect((await addRow(request, admin, counted())).status, 'null is no limit').toBe(201);
      await uninstallModule(request, admin, install);
      removed = true;
      expect(await entitlementRowOf(request, admin, owner), "the writer's row went with it").toBeNull();
      expectMemberQuotaExceeded(await addRow(request, admin, counted()), made, 0, 1);
    } finally {
      await retire(request);
      if (!removed) await uninstallModule(request, admin, install);
    }
  });
});

test.describe('P4.13 entitlements: kn-billing', forSlice('p4/13'), () => {
  test.describe.configure({ mode: 'serial' });
  test.skip(!BUILT.every(sliceBuilt) || !sliceBuilt('p4/12'), 'needs slices p4/01–p4/05, p4/12 and p4/13');

  let context: APIRequestContext | null = null;
  let billing: BillingInstall | null = null;
  let buyer = '';
  let defaultPlan: Resource | null = null;
  const plans: string[] = [];

  test.beforeAll(async ({ playwright, moduleFixture }) => {
    const why = billingUnavailable(moduleFixture, platformAdmin);
    test.skip(why !== null || platformAdmin === null, why ?? '');
    if (platformAdmin === null) return;
    test.setTimeout(180_000);
    context = await playwright.request.newContext();
    const versionId = await registerBilling(context, platformAdmin, proxyBilling(moduleFixture));
    billing = await installBilling(context, admin, versionId);
    buyer = await userIdOf(context, admin);
    // The tenant's default plan comes first by sortOrder (spec p4/12 R2).
    defaultPlan = await createEntitledPlan(context, admin, { kind: 'default', stripePriceId: null, sortOrder: -1_000_000, entitlements: { seats: 1, 'exports.pdf': false } });
    plans.push(defaultPlan.id);
  });

  test.afterAll(async () => {
    if (context === null) return;
    for (const id of plans) await call(context, admin, 'PATCH', `/api/kn_billing_plans/${id}`, { data: { type: 'kn_billing_plans', id, attributes: { active: false } } });
    await removeBilling(context, admin, platformAdmin, billing);
    await context.dispose();
  });

  function installed(): BillingInstall {
    expect(billing, 'kn-billing is installed').not.toBeNull();
    return billing as BillingInstall;
  }

  async function plan(request: APIRequestContext, kind: 'subscription' | 'pass', entitlements: Record<string, unknown>, passDurationDays?: number): Promise<Resource> {
    const made = await createEntitledPlan(request, admin, { kind, entitlements, ...(passDurationDays === undefined ? {} : { passDurationDays }) });
    plans.push(made.id);
    return made;
  }

  async function subscribe(request: APIRequestContext, to: Resource): Promise<{ subscription: string; customer: string }> {
    const ids = stripeIds();
    const secret = installed().webhookSecret;
    await deliver(request, admin, secret, stripeEvent('checkout.session.completed', checkoutCompleted(buyer, ids.customer)));
    await deliver(
      request,
      admin,
      secret,
      stripeEvent('customer.subscription.created', subscriptionObject({ id: ids.subscription, customer: ids.customer, status: 'active', price: String(to.attributes.stripePriceId), user: buyer })),
    );
    await awaitRecords(request, admin, SUBSCRIPTIONS, 'stripeSubscriptionId', ids.subscription, (rows) => rows[0]?.attributes.status === 'active');
    return ids;
  }

  async function cancel(request: APIRequestContext, from: Resource, ids: { subscription: string; customer: string }): Promise<void> {
    await deliver(
      request,
      admin,
      installed().webhookSecret,
      stripeEvent('customer.subscription.deleted', subscriptionObject({ id: ids.subscription, customer: ids.customer, status: 'canceled', price: String(from.attributes.stripePriceId), user: buyer })),
    );
    await awaitRecords(request, admin, SUBSCRIPTIONS, 'stripeSubscriptionId', ids.subscription, (rows) => rows[0]?.attributes.status === 'canceled');
  }

  /** Grants the buyer a pass of `of` through the webhook; returns the session id. */
  async function buyPass(request: APIRequestContext, of: Resource, created?: number): Promise<string> {
    const session = passSession({ user: buyer, planCode: String(of.attributes.code), ...(created === undefined ? {} : { created }) });
    await deliver(request, admin, installed().webhookSecret, stripeEvent('checkout.session.completed', session));
    return String(session.id);
  }

  test("billing's consent lists the entitlements port, the maintenance job and write access to user-entitlements", async ({ request }) => {
    const install = resourceOf(await readInstall(request, admin, installed().installId));
    const applyId = relatedId(install, 'lastApply');
    expect(applyId, 'the install names its apply').not.toBeNull();
    const apply = await call(request, admin, 'GET', `${APPLIES}/${applyId}`);
    expect(apply.status, show(apply)).toBe(200);
    const text = JSON.stringify(resourceOf(apply).attributes.consent);
    for (const expected of [ENTITLEMENTS_PORT, MAINTENANCE_TYPE.split('.')[1], USER_ENTITLEMENTS, PASSES]) expect(text, expected).toContain(expected);
    expect(text, 'no VIEW_ALL_DATA: core counts (spec C7)').not.toContain('VIEW_ALL_DATA');
  });

  test('checkout for a pass plan answers a Stripe checkout URL, even beside a granting subscription', async ({ request }) => {
    const sub = await plan(request, 'subscription', { seats: 5 });
    const pass = await plan(request, 'pass', { seats: 2 }, 30);
    const ids = await subscribe(request, sub);
    try {
      const answer = await checkout(request, admin, pass.id);
      expect(answer.status, answer.body.toString('utf8')).toBe(200);
      const url = redirectUrlOf(answer);
      expect(url).not.toBeNull();
      expect(new URL(url as string).host).toBe(CHECKOUT_HOST);
      // A second subscription is still refused (spec p4/12 C6 (4)).
      const second = await checkout(request, admin, sub.id);
      expect(second.status).toBe(409);
    } finally {
      await cancel(request, sub, ids);
    }
  });

  // Passes of 30 days outlive their case, so every case uses keys of its own (entitlementKey()).

  test("a paid pass checkout grants a pass and writes the member's entitlements", async ({ request }) => {
    const [count, flag] = [entitlementKey(), entitlementKey()];
    const pass = await plan(request, 'pass', { [count]: 4, [flag]: true }, 30);
    const session = await buyPass(request, pass);
    const [granted] = await passesOf(request, admin, session);
    expect(granted?.attributes.status).toBe('active');
    expect(granted?.attributes.expiresAt).toBeTruthy();
    const days = (Date.parse(String(granted?.attributes.expiresAt)) - Date.parse(String(granted?.attributes.startsAt))) / 86_400_000;
    expect(Math.round(days)).toBe(30);
    // No subscription: the pass merges on an empty base (spec C11), so the default plan's values
    // are not in the member's row.
    const row = await awaitEntitlements(request, admin, buyer, (r) => valuesOf(r)[count] === 4);
    expect(row?.attributes.source).toBe('pass');
    expect(valuesOf(row)[flag]).toBe(true);
    expect(valuesOf(row).seats, 'the default plan is not merged into a row').toBeUndefined();
    const until = Date.parse(String(row?.attributes.validUntil));
    expect(until).toBeLessThanOrEqual(Date.parse(String(granted?.attributes.expiresAt)));
  });

  test('an unpaid checkout and a failed async payment grant nothing', async ({ request }) => {
    const pass = await plan(request, 'pass', { [entitlementKey()]: 9 }, 30);
    const unpaid = passSession({ user: buyer, planCode: String(pass.attributes.code), paymentStatus: 'unpaid' });
    const event = stripeEvent('checkout.session.completed', unpaid);
    await deliver(request, admin, installed().webhookSecret, event);
    expect((await ledgerOf(request, admin, event.id))?.attributes).toMatchObject({ outcome: 'ignored', reason: 'unpaid' });
    const failed = stripeEvent('checkout.session.async_payment_failed', unpaid);
    await deliver(request, admin, installed().webhookSecret, failed);
    expect((await ledgerOf(request, admin, failed.id))?.attributes).toMatchObject({ outcome: 'ignored', reason: 'payment-failed' });
    expect(await passesOf(request, admin, String(unpaid.id))).toEqual([]);
  });

  test('a repeated pass event grants one pass', async ({ request }) => {
    const pass = await plan(request, 'pass', { [entitlementKey()]: 1 }, 30);
    const session = passSession({ user: buyer, planCode: String(pass.attributes.code) });
    await deliver(request, admin, installed().webhookSecret, stripeEvent('checkout.session.completed', session));
    const first = await passesOf(request, admin, String(session.id));
    await deliver(request, admin, installed().webhookSecret, stripeEvent('checkout.session.async_payment_succeeded', session));
    const second = await passesOf(request, admin, String(session.id));
    expect(second.length).toBe(1);
    expect(second[0].id).toBe(first[0].id);
    expect(second[0].attributes.expiresAt, 'a second event never lengthens the pass').toBe(first[0].attributes.expiresAt);
  });

  test('a pass bought longer ago than its duration is recorded expired and grants nothing', async ({ request }) => {
    const pass = await plan(request, 'pass', { 'acc-old-pass': true }, 1);
    const session = await buyPass(request, pass, Math.floor(Date.now() / 1000) - 2 * 86_400);
    const [granted] = await passesOf(request, admin, session);
    expect(granted?.attributes.status).toBe('expired');
    const row = await entitlementRowOf(request, admin, buyer);
    expect(valuesOf(row)['acc-old-pass']).toBeUndefined();
  });

  test('a subscription and two passes merge: numbers add, booleans or, lists union', async ({ request }) => {
    const [seats, pdf, regions, api, onlyA] = [entitlementKey(), entitlementKey(), entitlementKey(), entitlementKey(), entitlementKey()];
    const sub = await plan(request, 'subscription', { [seats]: 5, [pdf]: false, [regions]: ['eu'], [api]: null });
    const passA = await plan(request, 'pass', { [seats]: 2, [pdf]: true, [regions]: ['us', 'eu'], [onlyA]: true }, 30);
    const passB = await plan(request, 'pass', { [seats]: 3, [regions]: ['ap'], [api]: 10 }, 30);
    const ids = await subscribe(request, sub);
    try {
      await buyPass(request, passA);
      await buyPass(request, passB);
      const row = await awaitEntitlements(request, admin, buyer, (r) => valuesOf(r)[seats] === 10);
      expect(row?.attributes).toMatchObject({ source: 'subscription', planCode: sub.attributes.code, subscriptionStatus: 'active' });
      const values = valuesOf(row);
      expect(values[pdf], 'booleans OR').toBe(true);
      expect(values[regions], 'lists union in first-seen order').toEqual(['eu', 'us', 'ap']);
      expect(values[api], 'null absorbs a number').toBeNull();
      expect(values[onlyA]).toBe(true);
    } finally {
      await cancel(request, sub, ids);
    }
  });

  test("a canceled subscription deletes the member's row and the default row applies", async ({ request }) => {
    const key = entitlementKey();
    const sub = await plan(request, 'subscription', { [key]: 7 });
    const ids = await subscribe(request, sub);
    await awaitEntitlements(request, admin, buyer, (r) => valuesOf(r)[key] === 7);
    await cancel(request, sub, ids);
    // Earlier cases' passes may still be live: then the row stays, as `source: pass`, without the
    // subscription's keys. With none, the row is deleted and the default row applies.
    const remaining = await awaitEntitlements(request, admin, buyer, (r) => r === null || (r.attributes.source === 'pass' && valuesOf(r)[key] === undefined));
    if (remaining === null) {
      const fallback = await entitlementRowOf(request, admin, null);
      expect(fallback?.attributes.planCode).toBe(defaultPlan?.attributes.code);
    }
  });

  test('the default plan is the default row, and a change to it is seen at once', async ({ request }) => {
    const current = defaultPlan as Resource;
    await awaitEntitlements(request, admin, null, (r) => r?.attributes.planCode === current.attributes.code);
    await patchPlan(request, admin, current.id, { entitlements: { seats: 2, 'exports.pdf': false } });
    const row = await awaitEntitlements(request, admin, null, (r) => valuesOf(r).seats === 2);
    expect(row?.attributes.source).toBe('default');
  });

  test("a member's plan caps their records, enforced by core with no hook", async ({ request }) => {
    const key = entitlementKey();
    const scratch = await scratchCollection(request, admin);
    const quota = await createMemberQuota(request, admin, { collection: scratch.name, entitlement: key, default: 0 });
    const sub = await plan(request, 'subscription', { [key]: 2 });
    let ids: { subscription: string; customer: string } | null = null;
    try {
      expectMemberQuotaExceeded(await addRow(request, admin, scratch), quota, 0, 0);
      ids = await subscribe(request, sub);
      await awaitEntitlements(request, admin, buyer, (r) => valuesOf(r)[key] === 2);
      await addRows(request, admin, scratch, 2);
      expectMemberQuotaExceeded(await addRow(request, admin, scratch), quota, 2, 2);
      // The module serves no hook: the manifest declares none (spec C7).
      const install = resourceOf(await readInstall(request, admin, installed().installId));
      expect(JSON.stringify(install.attributes)).not.toMatch(/"hooks"\s*:\s*\[\s*\{/);
    } finally {
      if (ids !== null) await cancel(request, sub, ids);
      await dropRow(request, admin, MEMBER_QUOTAS, quota.id);
      await dropScratch(request, admin, scratch);
    }
  });

  test('an expired pass stops granting at the next maintenance run', async ({ request }) => {
    test.setTimeout(240_000);
    const key = entitlementKey();
    const pass = await plan(request, 'pass', { [key]: true }, 1);
    // Bought just under a day ago: it ends in 20 seconds.
    const session = await buyPass(request, pass, Math.floor(Date.now() / 1000) - 86_400 + 20);
    await awaitEntitlements(request, admin, buyer, (r) => valuesOf(r)[key] === true);
    await new Promise((resolve) => setTimeout(resolve, 25_000));
    const run = await runMaintenance(request, admin);
    expect(isRecord(run.attributes.output) && Number(run.attributes.output.expired) >= 1, JSON.stringify(run.attributes.output)).toBe(true);
    const [ended] = await passesOf(request, admin, session);
    expect(ended?.attributes.status).toBe('expired');
    const row = await entitlementRowOf(request, admin, buyer);
    expect(valuesOf(row)[key]).toBeUndefined();
  });

  test("a plan's entitlement change reaches its members at the next maintenance run", async ({ request }) => {
    const key = entitlementKey();
    const sub = await plan(request, 'subscription', { [key]: 1 });
    const ids = await subscribe(request, sub);
    try {
      await awaitEntitlements(request, admin, buyer, (r) => valuesOf(r)[key] === 1);
      await patchPlan(request, admin, sub.id, { entitlements: { [key]: 4 } });
      await awaitRecords(request, admin, 'kn_billing_plans', 'code', String(sub.attributes.code), (rows) => Boolean(rows[0]?.attributes.entitlementsChangedAt));
      await runMaintenance(request, admin);
      const row = await entitlementRowOf(request, admin, buyer);
      expect(valuesOf(row)[key]).toBe(4);
    } finally {
      await cancel(request, sub, ids);
    }
  });

  test("the entitlements port resolves a member's plan, passes and values for a consenting module", async ({ request, moduleFixture }) => {
    const key = entitlementKey();
    const sub = await plan(request, 'subscription', { [key]: 3 });
    const pass = await plan(request, 'pass', { [key]: 1 }, 30);
    const ids = await subscribe(request, sub);
    const space = moduleFixture.space('p413-requirer');
    const requirer = await installPorts(request, admin, moduleFixture, { space, requires: [{ port: ENTITLEMENTS_PORT, version: 1 }] });
    try {
      await buyPass(request, pass);
      const principal = await principalFor(admin, space);
      const resolved = outcomeOf(await callPort(request, principal, { port: ENTITLEMENTS_PORT, op: 'resolve', input: { user: buyer } }));
      expect(resolved.provider, 'a registered kn- module is served by the tenant install (spec C8)').toBe('kn-billing');
      expect(resolved.outcome).toBe('output');
      const output = resolved.output as Record<string, unknown>;
      expect(output).toMatchObject({ user: buyer, source: 'subscription', planCode: sub.attributes.code, subscriptionStatus: 'active' });
      expect((output.values as Record<string, unknown>)[key]).toBe(4);
      expect(JSON.stringify(output.passes)).toContain(String(pass.attributes.code));
      const unknown = outcomeOf(await callPort(request, principal, { port: ENTITLEMENTS_PORT, op: 'resolve', input: { user: '00000000-0000-7000-8000-000000000000' } }));
      expect(unknown.outcome).toBe('error');
      expect((unknown.error as Record<string, unknown>).name).toBe('Billing.UnknownUser');
    } finally {
      await uninstallModule(request, admin, requirer);
      await cancel(request, sub, ids);
    }
  });
});
