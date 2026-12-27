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
 *   Every quota counts only its case's own `label` (`where`), so no case sees another's rows.
 * - **kn-billing.** As in billing.spec.ts: the platform admin registers kn-billing through the
 *   module fixture's proxy and tenant A's admin installs it in `beforeAll`. The buyer is tenant A's
 *   admin. Stripe events are signed by the case (support/billing.ts). They skip without
 *   `KN_BILLING_URL`, `PLATFORM_*` and the fixture's proxy. `beforeAll` turns the packaged
 *   maintenance schedule off, so only the cases run it. The cases that need a member with no pass
 *   run first; passes last 30 days and outlive their case, so later cases use keys of their own.
 *
 * Status (2026-11-13): written with the spec, not yet run; every case skips until slice p4/13 is
 * built.
 */
import type { APIRequestContext } from '@playwright/test';

import { admin, call, create, expectError, platformAdmin, resourceOf, show, type Client, type Resource } from '../support/api';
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
  postEntitledPlan,
  postMemberQuota,
  runMaintenance,
  setMaintenanceActive,
  valuesOf,
  writeEntitlements,
} from '../support/entitlements';
import {
  APPLIES,
  blockersOf,
  dropVersionQuietly,
  installFixtureModule,
  permissionsOf,
  planAndApply,
  planOf,
  publishWithBaseUrl,
  readInstall,
  relatedId,
  setInstallEnabled,
  storeVersion,
  uninstallModule,
  type FixtureInstall,
} from '../support/installs';
import { callPort, installPorts, outcomeOf, principalFor } from '../support/ports';
import { dropScratch, scratchCollection, type Scratch } from '../support/principals';
import { forSlice, sliceBuilt } from '../support/slices';
import { expect, test } from '../support/test';
import { storedId } from '../../support/wire';

const BUILT = ['p4/01', 'p4/02', 'p4/03', 'p4/04', 'p4/05', 'p4/13'];

const WRITER_GRANTS = [{ collection: USER_ENTITLEMENTS, actions: ['read', 'create', 'edit', 'delete'] as const }];

/** The default of `quotas.member.max-per-collection` (spec C20). */
const MAX_MEMBER_QUOTAS_PER_COLLECTION = 20;

test.describe('P4.13 entitlements: core', forSlice('p4/13'), () => {
  test.describe.configure({ mode: 'serial' });
  test.skip(!BUILT.every(sliceBuilt), 'needs slices p4/01–p4/05 and p4/13: the writer is an install');

  let scratch: Scratch | null = null;
  let owner = '';
  const quotas: string[] = [];

  test.beforeAll(async ({ playwright }) => {
    const context = await playwright.request.newContext();
    scratch = await scratchCollection(context, admin, { canRead: true, canCreate: true, canDelete: true });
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

  /** A fresh label: a quota made with it counts only the rows the case adds with it. */
  function freshLabel(): string {
    return `acc-${entitlementKey()}`;
  }

  /** A member quota on the scratch collection that counts only rows labelled `label`. */
  async function quota(
    request: APIRequestContext,
    label: string,
    entitlement: string,
    limit: number | null,
    extra: Partial<Parameters<typeof createMemberQuota>[2]> = {},
  ): Promise<Resource> {
    const made = await createMemberQuota(request, admin, { collection: counted().name, entitlement, default: limit, where: { label: [label] }, ...extra });
    quotas.push(made.id);
    return made;
  }

  /** Adds one row labelled `label`; asserts 201. */
  async function add(request: APIRequestContext, label: string): Promise<string> {
    const made = await addRow(request, admin, counted(), label);
    expect(made.status, show(made)).toBe(201);
    return resourceOf(made).id;
  }

  async function addN(request: APIRequestContext, label: string, n: number): Promise<void> {
    for (let i = 0; i < n; i += 1) await add(request, label);
  }

  /** Deletes every member quota this group made. */
  async function retire(request: APIRequestContext): Promise<void> {
    for (const id of quotas.splice(0)) await dropRow(request, admin, MEMBER_QUOTAS, id);
  }

  async function writer(request: APIRequestContext, moduleFixture: Parameters<typeof installFixtureModule>[2], label = 'p413-writer'): Promise<{ install: FixtureInstall; principal: Client }> {
    const space = moduleFixture.space(label);
    const install = await installFixtureModule(request, admin, moduleFixture, { space, grants: WRITER_GRANTS });
    const principal = await principalFor(admin, space);
    return { install, principal };
  }

  test('a member quota on a system or writableBy collection, with a bad where or a bad key, is refused', async ({ request }) => {
    const key = entitlementKey();
    expectError(await postMemberQuota(request, admin, { collection: 'users', entitlement: key, default: 1 }), 422, 'MEMBER_QUOTA_COLLECTION_INVALID', '/data/attributes/collection');
    // `user-entitlements` is `writableBy: modules` (spec C2).
    expectError(await postMemberQuota(request, admin, { collection: USER_ENTITLEMENTS, entitlement: key, default: 1 }), 422, 'MEMBER_QUOTA_COLLECTION_INVALID', '/data/attributes/collection');
    expectError(await postMemberQuota(request, admin, { collection: 'acc_no_such_collection', entitlement: key, default: 1 }), 422, 'MEMBER_QUOTA_COLLECTION_INVALID', '/data/attributes/collection');
    expectError(await postMemberQuota(request, admin, { collection: counted().name, entitlement: key, default: 1, where: { noSuchField: ['x'] } }), 422, 'MEMBER_QUOTA_WHERE_INVALID');
    expectError(await postMemberQuota(request, admin, { collection: counted().name, entitlement: key, default: 1, where: { label: [] } }), 422, 'MEMBER_QUOTA_WHERE_INVALID');
    expectError(await postMemberQuota(request, admin, { collection: counted().name, entitlement: 'Not A Key', default: 1 }), 400, 'pattern', '/data/attributes/entitlement');
  });

  test('more member quotas on one collection than the setting allows are refused', async ({ request }) => {
    test.setTimeout(120_000);
    try {
      for (let i = 0; i < MAX_MEMBER_QUOTAS_PER_COLLECTION; i += 1) await quota(request, freshLabel(), entitlementKey(), null);
      expectError(
        await postMemberQuota(request, admin, { collection: counted().name, entitlement: entitlementKey(), default: null, where: { label: [freshLabel()] } }),
        422,
        'MEMBER_QUOTA_LIMIT',
      );
    } finally {
      await retire(request);
    }
  });

  test('with no entitlement row, a member quota caps each owner at its default', async ({ request }) => {
    const message = 'Your plan allows two of these.';
    const label = freshLabel();
    try {
      const made = await quota(request, label, entitlementKey(), 2, { message });
      await addN(request, label, 2);
      expectMemberQuotaExceeded(await addRow(request, admin, counted(), label), made, 2, 2, message);
      // `null` means no limit (spec C4): the same owner is no longer capped.
      await patchMemberQuota(request, admin, made.id, { default: null });
      await add(request, label);
      // `0` refuses the first row of a fresh quota; a row outside `where` is not counted.
      const shut = freshLabel();
      const none = await quota(request, shut, entitlementKey(), 0);
      expectMemberQuotaExceeded(await addRow(request, admin, counted(), shut), none, 0, 0);
      await add(request, freshLabel());
    } finally {
      await retire(request);
    }
  });

  test('a member quota for portal owners does not cap an internal owner', async ({ request }) => {
    const label = freshLabel();
    try {
      await quota(request, label, entitlementKey(), 0, { appliesTo: ['PORTAL'] });
      await add(request, label);
    } finally {
      await retire(request);
    }
  });

  test('a delete frees room, and lowering the default removes nothing', async ({ request }) => {
    const label = freshLabel();
    try {
      const made = await quota(request, label, entitlementKey(), 2);
      const first = await add(request, label);
      await add(request, label);
      expectMemberQuotaExceeded(await addRow(request, admin, counted(), label), made, 2, 2);
      expect((await call(request, admin, 'DELETE', `/api/${counted().name}/${first}`)).status).toBe(204);
      await add(request, label);
      await patchMemberQuota(request, admin, made.id, { default: 1 });
      const kept = await call(request, admin, 'GET', `/api/${counted().name}?filter[label][eq]=${label}`);
      expect(kept.status).toBe(200);
      expect((kept.body as { data: unknown[] }).data.length, 'lowering a limit removes nothing (R10)').toBe(2);
      expectMemberQuotaExceeded(await addRow(request, admin, counted(), label), made, 1, 2);
    } finally {
      await retire(request);
    }
  });

  test('the tenant admin reads user-entitlements but cannot write them', async ({ request }) => {
    const read = await call(request, admin, 'GET', `/api/${USER_ENTITLEMENTS}?page[size]=1`);
    expect(read.status, show(read)).toBe(200);
    expectError(await writeEntitlements(request, admin, owner, { anything: 5 }), 403, 'FORBIDDEN');
    expectError(await writeEntitlements(request, admin, null, { anything: 5 }), 403, 'FORBIDDEN');
  });

  test("the writer's row sets the owner's cap, and the default row covers owners without one", async ({ request, moduleFixture }) => {
    const key = entitlementKey();
    const label = freshLabel();
    const { install, principal } = await writer(request, moduleFixture);
    try {
      const made = await quota(request, label, key, 0);
      // The default row: every owner without a row of their own gets 1.
      const fallback = await writeEntitlements(request, principal, null, { [key]: 1 });
      expect(fallback.status, show(fallback)).toBe(201);
      await add(request, label);
      expectMemberQuotaExceeded(await addRow(request, admin, counted(), label), made, 1, 1);
      // The owner's own row replaces the default row whole.
      const own = await writeEntitlements(request, principal, owner, { [key]: 3 });
      expect(own.status, show(own)).toBe(201);
      expect(resourceOf(own).attributes.provider, 'core stamps the writer').toBe(install.moduleId);
      await addN(request, label, 2);
      expectMemberQuotaExceeded(await addRow(request, admin, counted(), label), made, 3, 3);
      // `true` is no limit; `false` is 0; a list is no cap value, so the quota's default (0) applies.
      const ownId = resourceOf(own).id;
      const setValue = async (value: unknown): Promise<void> => {
        const patched = await call(request, principal, 'PATCH', `/api/${USER_ENTITLEMENTS}/${ownId}`, {
          data: { type: USER_ENTITLEMENTS, id: ownId, attributes: { values: { [key]: value } } },
        });
        expect(patched.status, show(patched)).toBe(200);
      };
      await setValue(true);
      await add(request, label);
      await setValue(false);
      expectMemberQuotaExceeded(await addRow(request, admin, counted(), label), made, 0, 4);
      await setValue(['a']);
      expectMemberQuotaExceeded(await addRow(request, admin, counted(), label), made, 0, 4);
    } finally {
      await retire(request);
      await uninstallModule(request, admin, install);
    }
  });

  test('entitlement values outside the schema are refused', async ({ request, moduleFixture }) => {
    const { install, principal } = await writer(request, moduleFixture);
    try {
      const tooMany = Object.fromEntries(Array.from({ length: 201 }, (_, i) => [`k${i}`, 1]));
      const longList = Array.from({ length: 101 }, (_, i) => `v${i}`);
      for (const values of [
        { 'Bad Key': 1 },
        { [entitlementKey()]: -1 },
        { [entitlementKey()]: 1.5 },
        { [entitlementKey()]: 1_000_000_001 },
        { [entitlementKey()]: { nested: true } },
        { [entitlementKey()]: [1, 2] },
        { [entitlementKey()]: ['a', 'a'] },
        { [entitlementKey()]: longList },
        { [entitlementKey()]: ['x'.repeat(201)] },
        tooMany,
      ]) {
        const written = await writeEntitlements(request, principal, owner, values);
        expect(written.status, JSON.stringify(values).slice(0, 200)).toBe(400);
      }
    } finally {
      await uninstallModule(request, admin, install);
    }
  });

  test('a second install that would write user-entitlements is blocked at plan, even while the first is disabled', async ({ request, moduleFixture }) => {
    const { install } = await writer(request, moduleFixture);
    let second: string | null = null;
    try {
      const space = moduleFixture.space('p413-second-writer');
      const published = publishWithBaseUrl(moduleFixture, space, {
        manifest: (manifest) => ({ ...manifest, permissions: permissionsOf(WRITER_GRANTS) }),
      });
      second = await storeVersion(request, admin, published);
      for (const enabled of [true, false]) {
        await setInstallEnabled(request, admin, install, enabled);
        const plan = await planOf(request, admin, { operation: 'install', versionId: second });
        expect(plan.status, show(plan)).toBe(200);
        const blocker = blockersOf(plan).find((finding) => finding.code === 'ENTITLEMENTS_WRITER_CONFLICT');
        expect(blocker, `writer enabled: ${enabled}; ${JSON.stringify(blockersOf(plan))}`).toBeDefined();
        expect(blocker?.meta?.writer).toBe(install.moduleId);
      }
    } finally {
      await dropVersionQuietly(request, admin, second);
      await uninstallModule(request, admin, install);
    }
  });

  test("uninstalling the writer deletes its rows, and owners fall back to the quota's default", async ({ request, moduleFixture }) => {
    const key = entitlementKey();
    const label = freshLabel();
    const { install, principal } = await writer(request, moduleFixture);
    let removed = false;
    try {
      const made = await quota(request, label, key, 0);
      expect((await writeEntitlements(request, principal, owner, { [key]: null })).status).toBe(201);
      await add(request, label);
      await uninstallModule(request, admin, install);
      removed = true;
      expect(await entitlementRowOf(request, admin, owner), "the writer's row went with it").toBeNull();
      expectMemberQuotaExceeded(await addRow(request, admin, counted(), label), made, 0, 1);
    } finally {
      await retire(request);
      if (!removed) await uninstallModule(request, admin, install);
    }
  });

  test("an upgrade that drops the writer's grant deletes its rows", async ({ request, moduleFixture }) => {
    const { install, principal } = await writer(request, moduleFixture, 'p413-narrowing');
    let upgradeVersion: string | null = null;
    try {
      expect((await writeEntitlements(request, principal, owner, { [entitlementKey()]: 2 })).status).toBe(201);
      const narrowed = publishWithBaseUrl(moduleFixture, install.space, {
        id: install.moduleId,
        version: '1.1.0',
        manifest: (manifest) => ({ ...manifest, permissions: permissionsOf([{ collection: USER_ENTITLEMENTS, actions: ['read'] as const }]) }),
      });
      upgradeVersion = await storeVersion(request, admin, narrowed);
      await planAndApply(request, admin, { operation: 'upgrade', installId: install.installId, versionId: upgradeVersion }, true);
      expect(await entitlementRowOf(request, admin, owner), "the writer's row went with its grant").toBeNull();
    } finally {
      await uninstallModule(request, admin, install);
      await dropVersionQuietly(request, admin, upgradeVersion);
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
  /** The default plan's entitlements as the cases last set them. */
  let defaultValues: Record<string, unknown> = { seats: 1, 'exports.pdf': false };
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
    // Only the cases run maintenance, so a scheduled run never races an assertion.
    await setMaintenanceActive(context, admin, false);
    // The tenant's default plan comes first by sortOrder (spec p4/12 R2).
    defaultPlan = await createEntitledPlan(context, admin, { kind: 'default', stripePriceId: null, sortOrder: -1_000_000, entitlements: defaultValues });
    plans.push(defaultPlan.id);
  });

  test.afterAll(async () => {
    if (context === null) return;
    for (const id of plans) await call(context, admin, 'PATCH', `/api/kn_billing_plans/${id}`, { data: { type: 'kn_billing_plans', id, attributes: { active: false } } });
    if (billing !== null) await setMaintenanceActive(context, admin, true);
    await removeBilling(context, admin, platformAdmin, billing);
    await context.dispose();
  });

  function installed(): BillingInstall {
    expect(billing, 'kn-billing is installed').not.toBeNull();
    return billing as BillingInstall;
  }

  function theDefault(): Resource {
    expect(defaultPlan, 'the default plan exists').not.toBeNull();
    return defaultPlan as Resource;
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
      // One second after the create: an event no newer than the last applied one is an older
      // event and changes nothing (spec p4/12), and the create may have been sent this second.
      stripeEvent('customer.subscription.deleted', subscriptionObject({ id: ids.subscription, customer: ids.customer, status: 'canceled', price: String(from.attributes.stripePriceId), user: buyer }), Math.floor(Date.now() / 1000) + 1),
    );
    await awaitRecords(request, admin, SUBSCRIPTIONS, 'stripeSubscriptionId', ids.subscription, (rows) => rows[0]?.attributes.status === 'canceled');
  }

  /** Grants the buyer a pass of `of` through the webhook, paid at `paidAt` (seconds; default now). */
  async function buyPass(request: APIRequestContext, of: Resource, paidAt?: number): Promise<{ session: string; event: string }> {
    const session = passSession({ user: buyer, plan: of });
    const event = stripeEvent('checkout.session.completed', session, paidAt);
    await deliver(request, admin, installed().webhookSecret, event);
    return { session: String(session.id), event: event.id };
  }

  test("billing's consent lists the entitlements port, the maintenance job and its new grants", async ({ request }) => {
    const install = resourceOf(await readInstall(request, admin, installed().installId));
    const applyId = relatedId(install, 'lastApply');
    expect(applyId, 'the install names its apply').not.toBeNull();
    const apply = await call(request, admin, 'GET', `${APPLIES}/${applyId}`);
    expect(apply.status, show(apply)).toBe(200);
    // The record holds what was consented to as its own attributes (`grants`, `egress`,
    // `credentials`, `capabilities`; kn-protocol `tenant-module-apply.v1`), not under a `consent`
    // member. A provided port is the capability `{kind: "port", key: <port name>}` and a job
    // `{kind: "job", key: <manifest key>}` (the p4/07 and p4/04 capability kinds).
    const consented = resourceOf(apply).attributes;
    const capabilities = Array.isArray(consented.capabilities) ? consented.capabilities : [];
    expect(capabilities, 'the entitlements port is a consented capability').toContainEqual({ kind: 'port', key: ENTITLEMENTS_PORT });
    expect(capabilities, 'the maintenance job is a consented capability').toContainEqual({ kind: 'job', key: MAINTENANCE_TYPE.split('.')[1] });
    const grants = consented.grants as { system?: string[]; objects?: { collection: string; actions: string[] }[] };
    const objects = grants.objects ?? [];
    const actionsOn = (collection: string): string[] => objects.find((grant) => grant.collection === collection)?.actions ?? [];
    expect(actionsOn(USER_ENTITLEMENTS), 'the writer grants on user-entitlements (spec C19)').toEqual(expect.arrayContaining(['read', 'create', 'edit', 'delete']));
    expect(actionsOn(PASSES), 'read, create and edit on the passes (spec C19)').toEqual(expect.arrayContaining(['read', 'create', 'edit']));
    // The ledger's prune (spec C17 step 5) needs delete on it (spec C19).
    expect(actionsOn('kn_billing_stripe_events'), 'delete on the ledger').toContain('delete');
    expect(JSON.stringify(consented), 'no VIEW_ALL_DATA: core counts (spec C7)').not.toContain('VIEW_ALL_DATA');
    // The install creates collections with access attributes, so the admin allowed the
    // destructive steps (spec p2/31 R18, R21).
    expect(consented.allowDestructive).toBe(true);
  });

  test("a canceled subscription deletes the member's row and the default row applies", async ({ request }) => {
    // This case runs before any pass, so the member has nothing once the subscription ends.
    const key = entitlementKey();
    const sub = await plan(request, 'subscription', { [key]: 7 });
    const ids = await subscribe(request, sub);
    const row = await awaitEntitlements(request, admin, buyer, (r) => valuesOf(r)[key] === 7);
    expect(row?.attributes).toMatchObject({ source: 'subscription', planCode: sub.attributes.code, subscriptionStatus: 'active' });
    await cancel(request, sub, ids);
    await awaitEntitlements(request, admin, buyer, (r) => r === null);
    const fallback = await awaitEntitlements(request, admin, null, (r) => r !== null);
    expect(fallback?.attributes).toMatchObject({ source: 'default', planCode: theDefault().attributes.code });
  });

  test('the default plan is the default row, and a change to it is seen at once', async ({ request }) => {
    await awaitEntitlements(request, admin, null, (r) => r?.attributes.planCode === theDefault().attributes.code);
    defaultValues = { seats: 2, 'exports.pdf': false };
    await patchPlan(request, admin, theDefault().id, { entitlements: defaultValues });
    const row = await awaitEntitlements(request, admin, null, (r) => valuesOf(r).seats === 2);
    expect(row?.attributes.source).toBe('default');
  });

  test("a plan's entitlements outside the schema are refused", async ({ request }) => {
    for (const entitlements of [{ 'Bad Key': 1 }, { [entitlementKey()]: -1 }, { [entitlementKey()]: { nested: true } }]) {
      const refused = await postEntitledPlan(request, admin, { kind: 'subscription', entitlements });
      expect(refused.status, JSON.stringify(entitlements)).toBe(400);
    }
  });

  test('the tenant admin cannot write passes, and no member quota may count them', async ({ request }) => {
    const pass = await plan(request, 'pass', { [entitlementKey()]: true }, 30);
    const forged = await create(request, admin, `/api/${PASSES}`, PASSES, {
      stripeCheckoutSessionId: `cs_test_forged_${entitlementKey()}`,
      status: 'active',
      startsAt: new Date().toISOString(),
    }, {
      user: { data: { type: 'users', id: buyer } },
      plan: { data: { type: 'kn_billing_plans', id: pass.id } },
    });
    expectError(forged, 403, 'FORBIDDEN');
    expectError(await postMemberQuota(request, admin, { collection: PASSES, entitlement: entitlementKey(), default: 1 }), 422, 'MEMBER_QUOTA_COLLECTION_INVALID', '/data/attributes/collection');
  });

  test('checkout for a pass plan answers a Stripe checkout URL, even beside a granting subscription', async ({ request }) => {
    const sub = await plan(request, 'subscription', { [entitlementKey()]: 5 });
    const pass = await plan(request, 'pass', { [entitlementKey()]: 2 }, 30);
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

  // From here on, passes of 30 days outlive their case: every case uses keys of its own.

  test('a paid pass checkout grants a pass and merges it on the default plan', async ({ request }) => {
    const [count, flag] = [entitlementKey(), entitlementKey()];
    const pass = await plan(request, 'pass', { [count]: 4, [flag]: true }, 30);
    const paidAt = Math.floor(Date.now() / 1000) - 60;
    const { session } = await buyPass(request, pass, paidAt);
    const [granted] = await passesOf(request, admin, session);
    expect(granted?.attributes.status).toBe('active');
    expect(Date.parse(String(granted?.attributes.startsAt)), 'a pass starts at the granting event (spec C16)').toBe(paidAt * 1000);
    const days = (Date.parse(String(granted?.attributes.expiresAt)) - Date.parse(String(granted?.attributes.startsAt))) / 86_400_000;
    expect(days).toBe(30);
    // No subscription: the pass merges on the default plan (spec C11 step 1).
    const row = await awaitEntitlements(request, admin, buyer, (r) => valuesOf(r)[count] === 4);
    expect(row?.attributes).toMatchObject({ source: 'pass', planCode: theDefault().attributes.code });
    expect(valuesOf(row)[flag]).toBe(true);
    expect(valuesOf(row).seats, "the default plan's keys are kept").toBe(defaultValues.seats);
    expect(Date.parse(String(row?.attributes.validUntil))).toBeLessThanOrEqual(Date.parse(String(granted?.attributes.expiresAt)));
  });

  test('an unpaid checkout and a failed async payment grant nothing', async ({ request }) => {
    const pass = await plan(request, 'pass', { [entitlementKey()]: 9 }, 30);
    const unpaid = passSession({ user: buyer, plan: pass, paymentStatus: 'unpaid' });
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
    const session = passSession({ user: buyer, plan: pass });
    await deliver(request, admin, installed().webhookSecret, stripeEvent('checkout.session.completed', session));
    const first = await passesOf(request, admin, String(session.id));
    expect(first.length).toBe(1);
    await deliver(request, admin, installed().webhookSecret, stripeEvent('checkout.session.async_payment_succeeded', session));
    const second = await passesOf(request, admin, String(session.id));
    expect(second.length).toBe(1);
    expect(second[0].id).toBe(first[0].id);
    expect(second[0].attributes.expiresAt, 'a second event never lengthens the pass').toBe(first[0].attributes.expiresAt);
  });

  test('a pass paid longer ago than its duration is recorded expired and grants nothing', async ({ request }) => {
    const key = entitlementKey();
    const pass = await plan(request, 'pass', { [key]: true }, 1);
    const { session, event } = await buyPass(request, pass, Math.floor(Date.now() / 1000) - 2 * 86_400);
    expect((await ledgerOf(request, admin, event))?.attributes.outcome, 'the grant applied').toBe('applied');
    const [granted] = await passesOf(request, admin, session);
    expect(granted?.attributes.status).toBe('expired');
    const row = await entitlementRowOf(request, admin, buyer);
    expect(valuesOf(row)[key]).toBeUndefined();
  });

  test('a subscription and two passes merge by meaning: caps add, booleans or, lists union, nothing is taken away', async ({ request }) => {
    const [seats, pdf, regions, api, onlyA, mixed, listVsCap] = Array.from({ length: 7 }, () => entitlementKey());
    const sub = await plan(request, 'subscription', { [seats]: 5, [pdf]: false, [regions]: ['eu'], [api]: null, [mixed]: true, [listVsCap]: ['a'] });
    const passA = await plan(request, 'pass', { [seats]: 2, [pdf]: true, [regions]: ['us', 'eu'], [onlyA]: true, [mixed]: 3 }, 30);
    const passB = await plan(request, 'pass', { [seats]: 3, [regions]: ['ap'], [api]: 10, [listVsCap]: 5 }, 30);
    const ids = await subscribe(request, sub);
    try {
      // Distinct payment times fix the merge order (spec C11 step 2).
      const now = Math.floor(Date.now() / 1000);
      await buyPass(request, passA, now - 20);
      await buyPass(request, passB, now - 10);
      const row = await awaitEntitlements(request, admin, buyer, (r) => valuesOf(r)[seats] === 10);
      expect(row?.attributes).toMatchObject({ source: 'subscription', planCode: sub.attributes.code, subscriptionStatus: 'active' });
      const values = valuesOf(row);
      expect(values[pdf], 'booleans OR').toBe(true);
      expect(values[regions], 'lists union in first-seen order').toEqual(['eu', 'us', 'ap']);
      expect(values[api], 'no limit absorbs a number').toBeNull();
      expect(values[onlyA]).toBe(true);
      expect(values[mixed], 'true plus a number is still no limit').toBeNull();
      expect(values[listVsCap], 'a cap never replaces a list').toEqual(['a']);
    } finally {
      await cancel(request, sub, ids);
    }
  });

  test("a member's plan caps their records, enforced by core", async ({ request }) => {
    const key = entitlementKey();
    const scratch = await scratchCollection(request, admin, { canRead: true, canCreate: true });
    let quota: Resource | null = null;
    let ids: { subscription: string; customer: string } | null = null;
    const sub = await plan(request, 'subscription', { [key]: 2 });
    try {
      quota = await createMemberQuota(request, admin, { collection: scratch.name, entitlement: key, default: 0 });
      expectMemberQuotaExceeded(await addRow(request, admin, scratch), quota, 0, 0);
      ids = await subscribe(request, sub);
      await awaitEntitlements(request, admin, buyer, (r) => valuesOf(r)[key] === 2);
      await addRows(request, admin, scratch, 2);
      expectMemberQuotaExceeded(await addRow(request, admin, scratch), quota, 2, 2);
    } finally {
      if (ids !== null) await cancel(request, sub, ids);
      await dropRow(request, admin, MEMBER_QUOTAS, quota?.id ?? null);
      await dropScratch(request, admin, scratch);
    }
  });

  test('an expired pass stops granting at the next maintenance run', async ({ request }) => {
    test.setTimeout(240_000);
    const key = entitlementKey();
    const pass = await plan(request, 'pass', { [key]: true }, 1);
    // Paid just under a day ago: it ends in 20 seconds.
    const { session } = await buyPass(request, pass, Math.floor(Date.now() / 1000) - 86_400 + 20);
    await awaitEntitlements(request, admin, buyer, (r) => valuesOf(r)[key] === true);
    await new Promise((resolve) => setTimeout(resolve, 25_000));
    await runMaintenance(request, admin);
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
    let requirer: FixtureInstall | null = null;
    let ids: { subscription: string; customer: string } | null = null;
    let sub: Resource | null = null;
    try {
      sub = await plan(request, 'subscription', { [key]: 3 });
      const pass = await plan(request, 'pass', { [key]: 1 }, 30);
      ids = await subscribe(request, sub);
      const space = moduleFixture.space('p413-requirer');
      requirer = await installPorts(request, admin, moduleFixture, { space, requires: [{ port: ENTITLEMENTS_PORT, version: 1 }] });
      await buyPass(request, pass);
      const principal = await principalFor(admin, space);
      // Port v1 explicitly uses UUIDs (kn-billing.entitlements.v1 schema).
      const portUser = storedId('usr', buyer);
      const resolved = outcomeOf(await callPort(request, principal, { port: ENTITLEMENTS_PORT, op: 'resolve', input: { user: portUser } }));
      expect(resolved.provider, 'a registered kn- module is served by the tenant install (spec C8)').toBe('kn-billing');
      expect(resolved.outcome).toBe('output');
      const output = resolved.output as Record<string, unknown>;
      expect(output).toMatchObject({ user: portUser, source: 'subscription', planCode: sub.attributes.code, subscriptionStatus: 'active' });
      expect((output.values as Record<string, unknown>)[key]).toBe(4);
      expect(JSON.stringify(output.passes)).toContain(String(pass.attributes.code));
      // An id that is no member answers like a member with nothing (spec C18).
      const missingUser = '00000000-0000-7000-8000-000000000000'; // internal port v1 UUID
      const unknown = outcomeOf(await callPort(request, principal, { port: ENTITLEMENTS_PORT, op: 'resolve', input: { user: missingUser } }));
      expect(unknown.outcome).toBe('output');
      expect(unknown.output).toMatchObject({ source: 'default', planCode: theDefault().attributes.code, values: defaultValues });
    } finally {
      await uninstallModule(request, admin, requirer);
      if (sub !== null && ids !== null) await cancel(request, sub, ids);
    }
  });
});
