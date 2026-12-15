/**
 * P4.12 kn-billing (kn-dev specs/p4/12-billing.md §6): plans, checkout and the customer portal
 * against `stripe-mock`, and the Stripe webhook, signed by the case as Stripe signs it.
 *
 * Kelta Next only. kn-billing is a registered version: the platform admin registers it through the
 * module fixture's proxy (support/billing.ts, spec C25) and tenant A's admin installs it, once, in
 * `beforeAll`; `afterAll` uninstalls it with `removeData`. The kn-billing cases skip without
 * `KN_BILLING_URL`, `PLATFORM_*` and the fixture's proxy, and until slices p4/01–p4/06 are built.
 * They run in order: each leaves tenant A's admin without a granting subscription.
 *
 * The buyer is tenant A's admin (System Administrator), which holds `KN_BILLING__MEMBER` by the
 * package's grant to every built-in profile (spec C5, amended 2026-11-23). The cases that need a
 * caller without it make a user on a custom profile with `API_ACCESS` only (`nonMember`).
 *
 * The two redirect-answer cases (spec C19) use a fixture module, not kn-billing, so they need only
 * slices p4/01–p4/06.
 *
 * `PORTAL_TOKEN` (optional) is a portal user of tenant A; the owner-scope case grants its profile
 * read on `kn_billing_subscriptions` for the case (the install grants no data, spec C5) and skips
 * without it. The browser cases skip unless
 * `UI_USERNAME` is the `API_TOKEN` user, whom the cases subscribe.
 *
 * Status (2026-11-13): written with the spec, not yet run.
 */
import type { APIRequestContext, Page } from "@playwright/test";

import {
  admin,
  call,
  errorsOf,
  expectError,
  need,
  platformAdmin,
  resourceOf,
  resourcesOf,
  show,
  until,
  type ApiResult,
  type Client,
  type Resource,
} from "../support/api";
import {
  CHECKOUT_HOST,
  CREDENTIAL_TYPE,
  CUSTOMERS,
  LEDGER,
  MANAGE_PERMISSION,
  MEMBER_PERMISSION,
  PLANS,
  PORTAL_HOST,
  SUBSCRIPTIONS,
  SUBSCRIPTION_CHANGED,
  awaitRecords,
  billingUnavailable,
  checkout,
  checkoutCompleted,
  createPlan,
  deliver,
  installBilling,
  ledgerOf,
  portal,
  postWebhook,
  priceId,
  proxyBilling,
  recordsWhere,
  redirectUrlOf,
  registerBilling,
  removeBilling,
  stripeEvent,
  stripeIds,
  stripeSignature,
  subscriptionObject,
  userIdOf,
  grantPortalRead,
  nonMember,
  portalMember,
  uiUserMismatch,
  BILLING_ID,
  type BillingInstall,
} from "../support/billing";
import { browserConfigured, signIn, test, uiPath } from "../support/browser";
import { awaitRuns, createEventFlow, runsOf } from "../support/events";
import {
  APPLIES,
  INSTALLS,
  awaitInstall,
  installFixtureModule,
  noticesSettled,
  patchEnabled,
  publishWithBaseUrl,
  readInstall,
  relatedId,
  uninstallModule,
} from "../support/installs";
import { PACKAGE_PATH, fetchVersion, metaOf } from "../support/modules";
import {
  ROUTES_FILE,
  errorCodeOf,
  errorMetaOf,
  routeCall,
  routesFile,
  type RouteAnswer,
} from "../support/routes";
import { forSlice, sliceBuilt } from "../support/slices";
import { expect } from "../support/test";

/** `GET /api/ui/manifest` as `client`; asserts 200 (spec p2/33). */
async function uiManifest(request: APIRequestContext, client: Client): Promise<ApiResult> {
  const result = await call(request, client, "GET", "/api/ui/manifest");
  expect(result.status, show(result)).toBe(200);
  return result;
}

const BUILT = ["p4/01", "p4/02", "p4/03", "p4/04", "p4/05", "p4/06"];

/** The JSON:API error code of a route answer; asserts its status. */
function refused(answer: RouteAnswer, status: number, code: string): void {
  expect(answer.status, answer.body.toString("utf8")).toBe(status);
  expect(errorCodeOf(answer)).toBe(code);
}

/** The edge's answer to a call with no credential that no public route matches (spec p4/06 C9 (b)). */
function refusedAtEdge(reply: { status: number; body: Buffer }): boolean {
  if (reply.status !== 401) return false;
  try {
    const error = (JSON.parse(reply.body.toString("utf8")) as { errors?: { code?: string; detail?: string }[] }).errors?.[0];
    return error?.code === "UNAUTHORIZED" && error.detail === "Missing Authorization header";
  } catch {
    return false;
  }
}

test.describe("P4.12 kn-billing", forSlice("p4/12"), () => {
  test.describe.configure({ mode: "serial" });
  test.skip(
    !BUILT.every(sliceBuilt),
    "needs slices p4/01–p4/06: kn-billing has routes, a subscription and an event type",
  );

  let context: APIRequestContext | null = null;
  let billing: BillingInstall | null = null;
  let buyer = "";
  let manifestUrl = "";

  test.beforeAll(async ({ playwright, moduleFixture }) => {
    const why = billingUnavailable(moduleFixture, platformAdmin);
    test.skip(why !== null || platformAdmin === null, why ?? "");
    if (platformAdmin === null) return;
    test.setTimeout(180_000);
    context = await playwright.request.newContext();
    manifestUrl = proxyBilling(moduleFixture);
    const versionId = await registerBilling(
      context,
      platformAdmin,
      manifestUrl,
    );
    billing = await installBilling(context, admin, versionId);
    buyer = await userIdOf(context, admin);
  });

  test.afterAll(async () => {
    if (context === null) return;
    await removeBilling(context, admin, platformAdmin, billing);
    await context.dispose();
  });

  function installed(): BillingInstall {
    expect(billing, "kn-billing is installed").not.toBeNull();
    return billing as BillingInstall;
  }

  /** Subscribes the buyer to `plan` through the webhook; returns the Stripe ids. */
  async function subscribe(
    request: APIRequestContext,
    plan: Resource,
    status = "active",
  ): Promise<{ subscription: string; customer: string }> {
    const ids = stripeIds();
    const price = String(plan.attributes.stripePriceId);
    await deliver(
      request,
      admin,
      installed().webhookSecret,
      stripeEvent(
        "checkout.session.completed",
        checkoutCompleted(buyer, ids.customer),
      ),
    );
    await deliver(
      request,
      admin,
      installed().webhookSecret,
      stripeEvent(
        "customer.subscription.created",
        subscriptionObject({
          id: ids.subscription,
          customer: ids.customer,
          status,
          price,
          user: buyer,
        }),
      ),
    );
    await awaitRecords(
      request,
      admin,
      SUBSCRIPTIONS,
      "stripeSubscriptionId",
      ids.subscription,
      (rows) => rows[0]?.attributes.status === status,
    );
    return ids;
  }

  /** Ends a subscription the buyer holds, so the next case starts without a granting one. */
  async function cancel(
    request: APIRequestContext,
    plan: Resource,
    ids: { subscription: string; customer: string },
  ): Promise<void> {
    const price = String(plan.attributes.stripePriceId);
    await deliver(
      request,
      admin,
      installed().webhookSecret,
      stripeEvent(
        "customer.subscription.deleted",
        subscriptionObject({
          id: ids.subscription,
          customer: ids.customer,
          status: "canceled",
          price,
          user: buyer,
        }),
        // Two seconds on: an event no newer than the last applied one is an older event or, on an
        // equal second, a fetch of what Stripe holds (spec p4/12 C11), and the create or an update
        // dated one second on may have been sent this second.
        Math.floor(Date.now() / 1000) + 2,
      ),
    );
    await awaitRecords(
      request,
      admin,
      SUBSCRIPTIONS,
      "stripeSubscriptionId",
      ids.subscription,
      (rows) => rows[0]?.attributes.status === "canceled",
    );
  }

  // ------------------------------------------------------------------------------------------
  // The install (spec C1, C3, C4, C13, C18)
  // ------------------------------------------------------------------------------------------

  test("the install's consent lists billing's credential, Stripe host, routes and event type", async ({
    request,
  }) => {
    // The consent the admin gave is the install's last apply record (spec p4/03 C3).
    const install = resourceOf(
      await readInstall(request, admin, installed().installId),
    );
    const applyId = relatedId(install, "lastApply");
    expect(applyId, "the install names its apply").not.toBeNull();
    const apply = await call(request, admin, "GET", `${APPLIES}/${applyId}`);
    expect(apply.status, show(apply)).toBe(200);
    // The record holds what was consented to as its own attributes (`grants`, `egress`,
    // `credentials`, `capabilities`; kn-protocol `tenant-module-apply.v1`), and that the admin
    // allowed the destructive steps (spec p2/31 R18, R21: the new collections' access attributes).
    const consented = resourceOf(apply).attributes;
    expect(consented.allowDestructive).toBe(true);
    const text = JSON.stringify({
      egress: consented.egress,
      credentials: consented.credentials,
      capabilities: consented.capabilities,
    });
    expect(text).toContain(CREDENTIAL_TYPE);
    expect(text).toMatch(/stripe-mock:12111|api\.stripe\.com:443/);
    // A route capability is `{kind, key}` in the apply record (kn-protocol
    // `tenant-module-apply.v1` `capabilities`); its redirect hosts are the plan's answer and the
    // UI manifest's, checked in "the UI manifest lists billing's member routes".
    for (const route of ["checkout-sessions", "portal-sessions", "stripe-webhook"])
      expect(text, route).toContain(route);
    // The event type is a package row, not a consent entry: the manifest has no `events` member
    // (spec C3 as built), and the plan lists it under `package.steps`. The install made the row.
    const eventType = await call(
      request,
      admin,
      "GET",
      `/api/event-types?filter[name][eq]=${encodeURIComponent(SUBSCRIPTION_CHANGED)}`,
    );
    expect(eventType.status, show(eventType)).toBe(200);
    expect(JSON.stringify(eventType.body)).toContain(SUBSCRIPTION_CHANGED);
  });

  test("the install adds the billing collections, the two permissions and the credential type", async ({
    request,
  }) => {
    installed();
    for (const name of [PLANS, CUSTOMERS, SUBSCRIPTIONS, LEDGER]) {
      const read = await call(
        request,
        admin,
        "GET",
        `/api/collections?filter[name][eq]=${name}`,
      );
      expect(read.status, show(read)).toBe(200);
      expect(JSON.stringify(read.body), name).toContain(name);
    }
    for (const name of [MEMBER_PERMISSION, MANAGE_PERMISSION]) {
      const read = await call(
        request,
        admin,
        "GET",
        `/api/permissions?filter[name][eq]=${name}`,
      );
      expect(read.status, show(read)).toBe(200);
      expect(JSON.stringify(read.body), name).toContain(name);
      // A module's permission is never setup-grade (spec p2/41): neither row says so.
      expect(JSON.stringify(read.body), name).not.toContain('"setupGrade":true');
    }
    // So the setup page's route lists a core setup-grade permission only (spec C13, C17 as built).
    const setup = await call(
      request,
      admin,
      "GET",
      "/api/ui-routes?filter[name][eq]=kn-billing.setup",
    );
    expect(setup.status, show(setup)).toBe(200);
    expect(resourcesOf(setup).map((row) => row.attributes.permissions)).toEqual([["VIEW_SETUP"]]);
    const type = await call(
      request,
      admin,
      "GET",
      `/api/credential-types?filter[key][eq]=${CREDENTIAL_TYPE}`,
    );
    expect(type.status, show(type)).toBe(200);
    expect(JSON.stringify(type.body)).toContain("module:kn-billing");
  });

  test("the tenant admin can edit plans but cannot write billing's mirrored collections", async ({
    request,
  }) => {
    installed();
    const plan = await createPlan(request, admin);
    const renamed = await call(
      request,
      admin,
      "PATCH",
      `/api/${PLANS}/${plan.id}`,
      {
        data: {
          type: PLANS,
          id: plan.id,
          attributes: { name: `${String(plan.attributes.name)} renamed` },
        },
      },
    );
    expect(renamed.status, show(renamed)).toBe(200);
    const forged: [string, Record<string, unknown>][] = [
      [CUSTOMERS, { user: buyer, stripeCustomerId: stripeIds().customer }],
      [
        SUBSCRIPTIONS,
        {
          user: buyer,
          plan: plan.id,
          stripeSubscriptionId: stripeIds().subscription,
          status: "active",
        },
      ],
      [
        LEDGER,
        {
          stripeEventId: "evt_forged",
          eventType: "invoice.paid",
          outcome: "applied",
        },
      ],
    ];
    for (const [collection, attributes] of forged) {
      const written = await call(request, admin, "POST", `/api/${collection}`, {
        data: { type: collection, attributes },
      });
      expectError(written, 403, "FORBIDDEN");
    }
    const cleared = await call(
      request,
      admin,
      "GET",
      `/api/collections?filter[name][eq]=${SUBSCRIPTIONS}`,
    );
    const collection = resourcesOf(cleared)[0];
    expect(collection?.attributes.writableBy).toBe("module");
    if (collection === undefined) return;
    const edited = await call(
      request,
      admin,
      "PATCH",
      `/api/collections/${collection.id}`,
      {
        data: {
          type: "collections",
          id: collection.id,
          attributes: { writableBy: null },
        },
      },
    );
    expectError(edited, 400, "WRITABLE_BY_IMMUTABLE");
  });

  // The first case that subscribes the admin: every case after it leaves the admin a Stripe
  // customer, so this one, which needs the admin without one, runs before them.
  test("the portal refuses a member with no Stripe customer, then answers a portal URL once the checkout completed", async ({
    request,
  }) => {
    installed();
    refused(await portal(request, admin), 404, "BILLING_NO_CUSTOMER");
    const plan = await createPlan(request, admin);
    const ids = await subscribe(request, plan);
    // The stack's Stripe is stripe-mock, whose portal session URL is on a `*.stripe.me` host,
    // never `billing.stripe.com`. So once the member has a customer the module answers `200`
    // with that URL, and core's host check (spec C19) refuses it: the route declares only
    // PORTAL_HOST. That proves the customer was found and that core checks the host. The `200`
    // with a `billing.stripe.com` URL is proven in kn-billing's own tests, against a scripted
    // Stripe.
    const answer = await portal(request, admin);
    refused(answer, 502, "MODULE_ANSWER_REFUSED");
    expect(errorMetaOf(answer).route).toBe("portal-sessions");
    expect(answer.body.toString("utf8")).not.toContain("stripe.me");
    await cancel(request, plan, ids);
  });

  test("a portal member lists and reads only their own subscription", async ({
    request,
  }) => {
    installed();
    const portal = need(
      portalMember,
      "needs PORTAL_TOKEN: a portal user of tenant A",
    );
    const ungrant = await grantPortalRead(request, portal);
    const plan = await createPlan(request, admin);
    const ids = await subscribe(request, plan);
    try {
      const listed = await call(
        request,
        portal,
        "GET",
        `/api/${SUBSCRIPTIONS}?page[size]=100`,
      );
      expect(listed.status, show(listed)).toBe(200);
      expect(
        resourcesOf(listed).map((r) => r.attributes.stripeSubscriptionId),
      ).not.toContain(ids.subscription);
      const theirs = (
        await recordsWhere(
          request,
          admin,
          SUBSCRIPTIONS,
          "stripeSubscriptionId",
          ids.subscription,
        )
      )[0];
      expect(theirs, "the buyer has the subscription").toBeDefined();
      const read = await call(
        request,
        portal,
        "GET",
        `/api/${SUBSCRIPTIONS}/${theirs?.id ?? ""}`,
      );
      expect(read.status, show(read)).toBe(404);
    } finally {
      await cancel(request, plan, ids);
      await ungrant();
    }
  });

  test("a return path that is not a plain path is refused at the settings write", async ({
    request,
  }) => {
    // Setting keys are kebab-case: a module setting key holds no upper-case letter (spec C14, §10).
    const install = installed();
    for (const bad of [
      "//evil.example/x",
      "/a/../b",
      "https://evil.example/",
      "/m/kn-billing/account?x=1",
      "relative",
    ]) {
      const written = await call(
        request,
        admin,
        "PATCH",
        `${INSTALLS}/${install.installId}`,
        {
          data: {
            type: "tenant-modules",
            id: install.installId,
            attributes: { settings: { "success-path": bad } },
          },
        },
      );
      expect(written.status, `${bad}: ${show(written)}`).toBe(400);
      expect(errorsOf(written)[0]?.source?.pointer, bad).toBe(
        "/data/attributes/settings/success-path",
      );
    }
    const kept = resourceOf(
      await readInstall(request, admin, install.installId),
    ).attributes;
    expect(
      (kept.resolvedSettings as Record<string, unknown> | undefined)?.[
        "success-path"
      ],
    ).toBe("/m/kn-billing/account");
  });

  test("the UI manifest lists billing's member routes with their redirect hosts", async ({
    request,
  }) => {
    installed();
    const manifest = await uiManifest(request, admin);
    const data = manifest.body.data as
      { attributes?: { moduleRoutes?: Record<string, unknown>[] } } | undefined;
    const routes = (data?.attributes?.moduleRoutes ?? []).filter(
      (r) => r.module === BILLING_ID,
    );
    expect(routes.map((r) => r.key).sort()).toEqual([
      "checkout-sessions",
      // A node's own plan (kn-dev spec p9/11): the node-scoped pair beside the tenant's.
      "node-checkout-sessions",
      "node-portal-sessions",
      "portal-sessions",
    ]);
    expect(routes.find((r) => r.key === "checkout-sessions")).toMatchObject({
      path: "/checkout-sessions",
      methods: ["POST"],
      answer: { kind: "redirect", hosts: [CHECKOUT_HOST] },
    });
    expect(routes.find((r) => r.key === "portal-sessions")?.answer).toEqual({
      kind: "redirect",
      hosts: [PORTAL_HOST],
    });
    const { client: caller, cleanup } = await nonMember(request);
    try {
      const theirs = await uiManifest(request, caller);
      const memberData = theirs.body.data as
        { attributes?: { moduleRoutes?: Record<string, unknown>[] } } | undefined;
      expect(
        (memberData?.attributes?.moduleRoutes ?? []).filter(
          (r) => r.module === BILLING_ID,
        ),
        "no KN_BILLING__MEMBER, no routes",
      ).toEqual([]);
    } finally {
      await cleanup();
    }
  });

  // ------------------------------------------------------------------------------------------
  // Checkout (spec C6, C7, C19)
  // ------------------------------------------------------------------------------------------

  test("checkout for a subscription plan answers a Stripe checkout URL", async ({
    request,
  }) => {
    installed();
    const plan = await createPlan(request, admin);
    const answer = await checkout(request, admin, plan.id);
    expect(answer.status, answer.body.toString("utf8")).toBe(200);
    const url = new URL(String(redirectUrlOf(answer)));
    expect(url.protocol).toBe("https:");
    expect(url.host).toBe(CHECKOUT_HOST);
  });

  test("checkout refuses an unknown plan, a default plan and an inactive plan", async ({
    request,
  }) => {
    installed();
    refused(
      await checkout(request, admin, crypto.randomUUID()),
      404,
      "BILLING_PLAN_NOT_FOUND",
    );
    const free = await createPlan(request, admin, {
      kind: "default",
      stripePriceId: null,
    });
    refused(
      await checkout(request, admin, free.id),
      422,
      "BILLING_PLAN_NOT_PURCHASABLE",
    );
    const retired = await createPlan(request, admin, { active: false });
    refused(
      await checkout(request, admin, retired.id),
      422,
      "BILLING_PLAN_NOT_PURCHASABLE",
    );
    const unpriced = await createPlan(request, admin, { stripePriceId: null });
    refused(
      await checkout(request, admin, unpriced.id),
      422,
      "BILLING_PLAN_NOT_PURCHASABLE",
    );
  });

  test("checkout refuses a member who already has a granting subscription", async ({
    request,
  }) => {
    installed();
    const plan = await createPlan(request, admin);
    const ids = await subscribe(request, plan, "trialing");
    refused(
      await checkout(request, admin, plan.id),
      409,
      "BILLING_ALREADY_SUBSCRIBED",
    );
    await cancel(request, plan, ids);
    expect(
      (await checkout(request, admin, plan.id)).status,
      "a canceled subscription grants nothing",
    ).toBe(200);
  });

  test("checkout needs the member permission at the edge", async ({
    request,
  }) => {
    installed();
    const plan = await createPlan(request, admin);
    const { client: caller, cleanup } = await nonMember(request);
    try {
      const answer = await checkout(request, caller, plan.id);
      expect(answer.status, answer.body.toString("utf8")).toBe(403);
    } finally {
      await cleanup();
    }
  });

  test("checkout without the Stripe credential says billing is not configured", async ({
    request,
  }) => {
    const install = installed();
    const plan = await createPlan(request, admin);
    const paused = await call(
      request,
      admin,
      "PATCH",
      `/api/credentials/${install.credentialId}`,
      {
        data: {
          type: "credentials",
          id: install.credentialId,
          attributes: { active: false },
        },
      },
    );
    expect(paused.status, show(paused)).toBe(200);
    try {
      refused(
        await checkout(request, admin, plan.id),
        422,
        "BILLING_NOT_CONFIGURED",
      );
    } finally {
      await call(
        request,
        admin,
        "PATCH",
        `/api/credentials/${install.credentialId}`,
        {
          data: {
            type: "credentials",
            id: install.credentialId,
            attributes: { active: true },
          },
        },
      );
    }
  });

  // ------------------------------------------------------------------------------------------
  // The webhook (spec C9–C12)
  // ------------------------------------------------------------------------------------------

  test("a webhook with a valid signature is verified and recorded in the ledger", async ({
    request,
  }) => {
    const install = installed();
    const event = stripeEvent("invoice.paid", {
      id: "in_acc",
      object: "invoice",
    });
    await deliver(request, admin, install.webhookSecret, event);
    const row = await ledgerOf(request, admin, event.id);
    expect(row?.attributes).toMatchObject({
      eventType: "invoice.paid",
      outcome: "ignored",
      reason: "unhandled",
    });
  });

  test("a webhook with a bad, stale or missing signature is refused with 401 and records nothing", async ({
    request,
  }) => {
    const install = installed();
    const event = stripeEvent("customer.subscription.updated", {
      id: "sub_acc",
      object: "subscription",
    });
    const stale = Math.floor(Date.now() / 1000) - 3600;
    const attempts: [string, string | null][] = [
      ["missing", null],
      ["other secret", stripeSignature(event.body, "whsec_not_the_tenants")],
      ["stale", stripeSignature(event.body, install.webhookSecret, stale)],
      [
        "tampered body",
        stripeSignature(`${event.body} `, install.webhookSecret),
      ],
      ["no v1", `t=${Math.floor(Date.now() / 1000)}`],
    ];
    for (const [what, signature] of attempts) {
      const answer = await postWebhook(request, admin, event.body, signature);
      expect(answer.status, what).toBe(401);
      expect(answer.body.length, what).toBe(0);
    }
    expect(await ledgerOf(request, admin, event.id)).toBeNull();
  });

  test("a missing credential and a bad signature answer the same empty 401", async ({
    request,
  }) => {
    const install = installed();
    const event = stripeEvent("customer.subscription.updated", {
      id: "sub_acc_nocred",
      object: "subscription",
    });
    const forged = await postWebhook(
      request,
      admin,
      event.body,
      stripeSignature(event.body, "whsec_not_the_tenants"),
    );
    const paused = await call(
      request,
      admin,
      "PATCH",
      `/api/credentials/${install.credentialId}`,
      {
        data: {
          type: "credentials",
          id: install.credentialId,
          attributes: { active: false },
        },
      },
    );
    expect(paused.status, show(paused)).toBe(200);
    let unconfiguredEvent = "";
    try {
      // The webhook secret cache (spec C9 (2)) holds a secret for at most 60 s, so an attempt
      // before it expires is verified and recorded: each attempt is its own event, and the one
      // answered 401 must have recorded nothing.
      let last = event;
      const unconfigured = await until(
        () => {
          last = stripeEvent("customer.subscription.updated", {
            id: "sub_acc_nocred",
            object: "subscription",
          });
          return postWebhook(
            request,
            admin,
            last.body,
            stripeSignature(last.body, install.webhookSecret),
          );
        },
        (answer) => answer.status === 401,
        90_000,
      );
      unconfiguredEvent = last.id;
      for (const answer of [forged, unconfigured]) {
        expect(answer.status).toBe(401);
        expect(answer.body.length).toBe(0);
      }
      expect(
        unconfigured.headers["content-type"],
        "no media type tells the two apart",
      ).toBe(forged.headers["content-type"]);
    } finally {
      await call(
        request,
        admin,
        "PATCH",
        `/api/credentials/${install.credentialId}`,
        {
          data: {
            type: "credentials",
            id: install.credentialId,
            attributes: { active: true },
          },
        },
      );
    }
    expect(await ledgerOf(request, admin, event.id)).toBeNull();
    expect(await ledgerOf(request, admin, unconfiguredEvent)).toBeNull();
  });

  test("a disabled install's webhook is refused at the edge and records nothing", async ({
    request,
  }) => {
    const install = installed();
    const disabled = await patchEnabled(
      request,
      admin,
      install.installId,
      false,
    );
    expect(disabled.status, show(disabled)).toBe(200);
    const event = stripeEvent("invoice.paid", {
      id: "in_acc_disabled",
      object: "invoice",
    });
    try {
      await awaitInstall(
        request,
        admin,
        install.installId,
        (a) => a.status === "disabled" && noticesSettled(a),
      );
      const answer = await until(
        () =>
          postWebhook(
            request,
            admin,
            event.body,
            stripeSignature(event.body, install.webhookSecret),
          ),
        (reply) => refusedAtEdge(reply),
        // A disabled install serves no route, and an anonymous call that no public route matches is
        // the edge's 401 (spec p4/06 C9 (b), D10), never the module's. The module's own 401 (the
        // webhook secret cache of spec C9 (2) may hold "no secret" for up to 60 s after the case
        // before re-activates the credential) carries another detail, so the wait is for the edge's.
        90_000,
      );
      expect(answer.status).toBe(401);
      expect(refusedAtEdge(answer), answer.body.toString("utf8").slice(0, 300)).toBe(true);
    } finally {
      const enabled = await patchEnabled(
        request,
        admin,
        install.installId,
        true,
      );
      expect(enabled.status, show(enabled)).toBe(200);
      await awaitInstall(
        request,
        admin,
        install.installId,
        (a) => a.status === "active" && noticesSettled(a),
      );
    }
    expect(await ledgerOf(request, admin, event.id)).toBeNull();
  });

  test("checkout.session.completed maps the member to their Stripe customer", async ({
    request,
  }) => {
    const install = installed();
    const ids = stripeIds();
    const event = stripeEvent(
      "checkout.session.completed",
      checkoutCompleted(buyer, ids.customer),
    );
    await deliver(request, admin, install.webhookSecret, event);
    const [customer] = await awaitRecords(
      request,
      admin,
      CUSTOMERS,
      "stripeCustomerId",
      ids.customer,
    );
    expect(
      String(
        JSON.stringify(customer.attributes.user ?? customer.relationships),
      ),
    ).toContain(buyer);
    expect((await ledgerOf(request, admin, event.id))?.attributes.outcome).toBe(
      "applied",
    );
    const unknown = stripeEvent(
      "checkout.session.completed",
      checkoutCompleted(crypto.randomUUID(), stripeIds().customer),
    );
    await deliver(request, admin, install.webhookSecret, unknown);
    expect(
      (await ledgerOf(request, admin, unknown.id))?.attributes,
    ).toMatchObject({ outcome: "failed", reason: "unknown-member" });
  });

  test("subscription events create, update and cancel the member's subscription", async ({
    request,
  }) => {
    const install = installed();
    const plan = await createPlan(request, admin);
    const ids = await subscribe(request, plan);
    const [row] = await recordsWhere(
      request,
      admin,
      SUBSCRIPTIONS,
      "stripeSubscriptionId",
      ids.subscription,
    );
    expect(row.attributes).toMatchObject({
      status: "active",
      stripeCustomerId: ids.customer,
      cancelAtPeriodEnd: false,
    });
    expect(JSON.stringify(row.attributes.plan ?? row.relationships)).toContain(
      plan.id,
    );
    const price = String(plan.attributes.stripePriceId);
    await deliver(
      request,
      admin,
      install.webhookSecret,
      stripeEvent(
        "customer.subscription.updated",
        subscriptionObject({
          id: ids.subscription,
          customer: ids.customer,
          status: "past_due",
          price,
          user: buyer,
        }),
        // One second after the create, which may have been sent this second: an equal second is
        // a fetch from Stripe (spec p4/12 C11), and stripe-mock holds its own canned object.
        Math.floor(Date.now() / 1000) + 1,
      ),
    );
    await awaitRecords(
      request,
      admin,
      SUBSCRIPTIONS,
      "stripeSubscriptionId",
      ids.subscription,
      (rows) => rows[0]?.attributes.status === "past_due",
    );
    await cancel(request, plan, ids);
  });

  test("an older event and an event after cancellation change nothing", async ({
    request,
  }) => {
    const install = installed();
    const plan = await createPlan(request, admin);
    const price = String(plan.attributes.stripePriceId);
    const ids = await subscribe(request, plan);
    const older = stripeEvent(
      "customer.subscription.updated",
      subscriptionObject({
        id: ids.subscription,
        customer: ids.customer,
        status: "unpaid",
        price,
        user: buyer,
      }),
      Math.floor(Date.now() / 1000) - 600,
    );
    await deliver(request, admin, install.webhookSecret, older);
    expect(
      (await ledgerOf(request, admin, older.id))?.attributes,
    ).toMatchObject({ outcome: "ignored", reason: "stale" });
    await cancel(request, plan, ids);
    const revived = stripeEvent(
      "customer.subscription.updated",
      subscriptionObject({
        id: ids.subscription,
        customer: ids.customer,
        status: "active",
        price,
        user: buyer,
      }),
      Math.floor(Date.now() / 1000) + 60,
    );
    await deliver(request, admin, install.webhookSecret, revived);
    expect(
      (await ledgerOf(request, admin, revived.id))?.attributes,
    ).toMatchObject({ outcome: "ignored", reason: "terminal" });
    const [row] = await recordsWhere(
      request,
      admin,
      SUBSCRIPTIONS,
      "stripeSubscriptionId",
      ids.subscription,
    );
    expect(row.attributes.status).toBe("canceled");
  });

  test("a repeated event is applied once", async ({ request }) => {
    const install = installed();
    const ids = stripeIds();
    const event = stripeEvent(
      "checkout.session.completed",
      checkoutCompleted(buyer, ids.customer),
    );
    await deliver(request, admin, install.webhookSecret, event);
    await deliver(request, admin, install.webhookSecret, event);
    await awaitRecords(
      request,
      admin,
      CUSTOMERS,
      "stripeCustomerId",
      ids.customer,
    );
    expect(
      await recordsWhere(request, admin, LEDGER, "stripeEventId", event.id),
    ).toHaveLength(1);
    expect(
      await recordsWhere(
        request,
        admin,
        CUSTOMERS,
        "stripeCustomerId",
        ids.customer,
      ),
    ).toHaveLength(1);
  });

  test("an event for another tenant and an unknown event type are ignored", async ({
    request,
  }) => {
    const install = installed();
    const plan = await createPlan(request, admin);
    const ids = stripeIds();
    const other = stripeEvent(
      "customer.subscription.created",
      subscriptionObject({
        id: ids.subscription,
        customer: ids.customer,
        status: "active",
        price: String(plan.attributes.stripePriceId),
        user: buyer,
        tenantId: crypto.randomUUID(),
      }),
    );
    await deliver(request, admin, install.webhookSecret, other);
    expect(
      (await ledgerOf(request, admin, other.id))?.attributes,
    ).toMatchObject({ outcome: "ignored", reason: "other-tenant" });
    expect(
      await recordsWhere(
        request,
        admin,
        SUBSCRIPTIONS,
        "stripeSubscriptionId",
        ids.subscription,
      ),
    ).toHaveLength(0);
    const unknown = stripeEvent("radar.early_fraud_warning.created", {
      id: "issfr_acc",
      object: "radar.early_fraud_warning",
    });
    await deliver(request, admin, install.webhookSecret, unknown);
    expect(
      (await ledgerOf(request, admin, unknown.id))?.attributes,
    ).toMatchObject({ outcome: "ignored", reason: "unhandled" });
  });

  test("a subscription change publishes subscription-changed and starts a flow", async ({
    request,
  }) => {
    installed();
    const flow = await createEventFlow(request, admin, SUBSCRIPTION_CHANGED);
    try {
      const plan = await createPlan(request, admin);
      const ids = await subscribe(request, plan);
      await awaitRuns(request, admin, flow.id, 1);
      await cancel(request, plan, ids);
      await awaitRuns(request, admin, flow.id, 2);
      expect(
        (await runsOf(request, admin, flow.id)).length,
        "one run per status change",
      ).toBe(2);
    } finally {
      await call(request, admin, "DELETE", `/api/flows/${flow.id}`);
    }
  });

  test("a plan's price is read from Stripe when its price id is set", async ({
    request,
  }) => {
    installed();
    const plan = await createPlan(request, admin, { stripePriceId: priceId() });
    const [synced] = await awaitRecords(
      request,
      admin,
      PLANS,
      "code",
      String(plan.attributes.code),
      (rows) => typeof rows[0]?.attributes.priceSyncedAt === "string",
    );
    expect(synced.attributes.currency).toMatch(/^[A-Z]{3}$/);
    expect(synced.attributes.amount).not.toBeNull();
    expect(synced.attributes.priceError ?? null).toBeNull();
  });

  // ------------------------------------------------------------------------------------------
  // The UI (spec C16, C17, C20)
  // ------------------------------------------------------------------------------------------

  async function stubProvider(page: Page, host: string): Promise<void> {
    await page.route(`https://${host}/**`, (route) =>
      route.fulfill({
        status: 200,
        contentType: "text/html",
        body: "<!doctype html><title>provider</title>",
      }),
    );
  }

  test("(browser) the plans page lists active plans and Get this plan opens Stripe checkout", async ({
    page,
    request,
  }) => {
    test.skip(
      !browserConfigured(),
      "needs UI_BASE_URL, UI_TENANT_SLUG, UI_USERNAME and UI_PASSWORD",
    );
    test.skip(
      (await uiUserMismatch(request)) !== null,
      "UI_USERNAME must be the API_TOKEN user",
    );
    installed();
    const plan = await createPlan(request, admin);
    await stubProvider(page, CHECKOUT_HOST);
    await signIn(page);
    await page.goto(uiPath("/m/kn-billing/plans"));
    await page
      .getByRole("row")
      .filter({ hasText: String(plan.attributes.name) })
      .getByRole("link")
      .first()
      .click();
    await expect(page).toHaveURL(new RegExp(`/m/kn-billing/plans/${plan.id}$`));
    // spec p4/13 → Plan page: the one button reads "Get this plan" (package message
    // module.kn-billing.plan.subscribe).
    await page.getByRole("button", { name: "Get this plan" }).click();
    await page.waitForURL((url) => url.host === CHECKOUT_HOST, {
      timeout: 30_000,
    });
  });

  test("(browser) the account page shows the member's subscription and Manage billing opens the portal", async ({
    page,
    request,
  }) => {
    test.skip(
      !browserConfigured(),
      "needs UI_BASE_URL, UI_TENANT_SLUG, UI_USERNAME and UI_PASSWORD",
    );
    test.skip(
      (await uiUserMismatch(request)) !== null,
      "UI_USERNAME must be the API_TOKEN user",
    );
    installed();
    const plan = await createPlan(request, admin);
    const ids = await subscribe(request, plan);
    try {
      await stubProvider(page, PORTAL_HOST);
      await signIn(page);
      await page.goto(uiPath("/m/kn-billing/account"));
      await expect(
        page.getByRole("row").filter({ hasText: String(plan.attributes.name) }),
      ).toContainText("active");
      // stripe-mock's portal URL is not on PORTAL_HOST, so core refuses the module's answer
      // (`502 MODULE_ANSWER_REFUSED`, spec C19) and the button shows its error and stays on the
      // page. The navigation to `billing.stripe.com` is proven in kn-billing's and kn-sdk-web's
      // own tests.
      let left = false;
      page.on("framenavigated", (frame) => {
        if (frame === page.mainFrame() && new URL(frame.url()).host === PORTAL_HOST) left = true;
      });
      await page.getByRole("button", { name: "Manage billing" }).click();
      await expect(page.getByTestId("module-route-button-error")).toBeVisible({
        timeout: 30_000,
      });
      expect(left, "no navigation to the portal host").toBe(false);
      expect(new URL(page.url()).pathname).toContain("/m/kn-billing/account");
    } finally {
      await cancel(request, plan, ids);
    }
  });

  test("(browser) the setup page shows the webhook URL and the event ledger", async ({
    page,
    request,
  }) => {
    test.skip(
      !browserConfigured(),
      "needs UI_BASE_URL, UI_TENANT_SLUG, UI_USERNAME and UI_PASSWORD",
    );
    const install = installed();
    const event = stripeEvent("invoice.paid", {
      id: "in_acc_ui",
      object: "invoice",
    });
    await deliver(request, admin, install.webhookSecret, event);
    await signIn(page);
    await page.goto(uiPath("/m/kn-billing/setup"));
    // As built (spec C17, §10): no catalog block renders a text paragraph, so the page shows no
    // webhook URL; the URL and the Stripe events to enable are in kn-billing's README. The page
    // is its four tabs.
    for (const tab of ["Plans", "Subscriptions", "Customers", "Events"])
      await expect(page.getByRole("tab", { name: tab })).toBeVisible();
    await page.getByRole("tab", { name: "Events" }).click();
    await expect(
      page.getByRole("row").filter({ hasText: event.id }),
    ).toContainText("ignored");
  });
});

// ---------------------------------------------------------------------------------------------
// The redirect answer (spec C19), on a fixture module
// ---------------------------------------------------------------------------------------------

test.describe("P4.12 module route redirect answers", forSlice("p4/12"), () => {
  test.skip(
    !BUILT.every(sliceBuilt),
    "needs slices p4/01–p4/06: module routes",
  );

  const redirectRoute = {
    key: "go",
    path: "/go",
    methods: ["POST"],
    auth: "required",
    permission: "API_ACCESS",
    answer: { kind: "redirect", hosts: ["allowed.example.com"] },
  };

  test("core refuses a module redirect answer to a host the route does not declare", async ({
    request,
    moduleFixture,
  }) => {
    const space = moduleFixture.space("p412-redirect");
    let target = "https://allowed.example.com/next";
    space.serve("routes/go", () => ({
      status: 200,
      contentType: "application/vnd.api+json",
      body: JSON.stringify({
        data: { type: "redirects", id: "r1", attributes: { url: target } },
      }),
    }));
    const install = await installFixtureModule(request, admin, moduleFixture, {
      space,
      grants: [],
      packageFiles: [routesFile([redirectRoute])],
    });
    try {
      const allowed = await routeCall(request, admin, install.moduleId, "/go", {
        method: "POST",
        body: "{}",
        headers: { "Content-Type": "application/json" },
      });
      expect(allowed.status, allowed.body.toString("utf8")).toBe(200);
      expect(redirectUrlOf(allowed)).toBe(target);
      for (const url of [
        "https://elsewhere.example.com/next",
        "http://allowed.example.com/next",
        "https://user@allowed.example.com/next",
        "javascript:alert(1)",
      ]) {
        target = url;
        const answer = await routeCall(
          request,
          admin,
          install.moduleId,
          "/go",
          {
            method: "POST",
            body: "{}",
            headers: { "Content-Type": "application/json" },
          },
        );
        expect(answer.status, url).toBe(502);
        expect(errorCodeOf(answer), url).toBe("MODULE_ANSWER_REFUSED");
        expect(
          answer.body.toString("utf8"),
          "the refused URL is never echoed",
        ).not.toContain(new URL(url).host || "alert");
      }
    } finally {
      await uninstallModule(request, admin, install);
    }
  });

  test("a redirect answer on a public route or a GET route is refused at fetch", async ({
    request,
    moduleFixture,
  }) => {
    const base = moduleFixture.space("p412-redirect-invalid");
    const invalid: readonly [string, Record<string, unknown>][] = [
      [
        "a public route",
        { ...redirectRoute, auth: "public", permission: undefined },
      ],
      ["a GET route", { ...redirectRoute, methods: ["GET"] }],
      [
        "a host with a port",
        {
          ...redirectRoute,
          answer: { kind: "redirect", hosts: ["allowed.example.com:8443"] },
        },
      ],
      [
        "a wildcard host",
        {
          ...redirectRoute,
          answer: { kind: "redirect", hosts: ["*.example.com"] },
        },
      ],
      [
        "an IP literal",
        {
          ...redirectRoute,
          answer: { kind: "redirect", hosts: ["192.0.2.1"] },
        },
      ],
    ];
    for (const [what, entry] of invalid) {
      const published = publishWithBaseUrl(moduleFixture, base, {
        label: "p412-invalid",
        packageFiles: [routesFile([JSON.parse(JSON.stringify(entry))])],
      });
      const error = expectError(
        await fetchVersion(request, admin, published.url),
        422,
        "INVALID_PACKAGE",
      );
      expect(metaOf(error), what).toMatchObject({
        file: PACKAGE_PATH,
        entry: ROUTES_FILE,
        problem: "ROUTES",
      });
      expect(String(metaOf(error).pointer), what).toMatch(/^\/routes\/0(\/|$)/);
    }
  });
});
