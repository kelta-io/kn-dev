/**
 * P6.16: member billing return to one admin-approved external customer app.
 *
 * Run only on a distribution with kn-billing 0.6.0 or later. The Phase 6 gate starts
 * stripe-capture.mjs in the runner, and routes kn-billing's test Stripe base through it
 * to the existing stripe-mock. No browser is redirected to the fixture customer origin.
 * All requests are synthetic, including registered app and Stripe customer. The gate
 * verifies provider fields and idempotency without relying on stripe-mock's static
 * response representing the submitted fields.
 */
import type { APIRequestContext } from "@playwright/test";

import { admin, call, create, isRecord, need, platformAdmin, resourceOf, resourcesOf, show,
  tenantB, member, uniqueName, until, type Client, type Resource } from "../support/api";
import { BILLING_ID, CHECKOUT_HOST, PORTAL_HOST, billingUnavailable, checkoutCompleted, createPlan,
  deliver, installBilling, nonMember, proxyBilling, redirectUrlOf, registerBilling, removeBilling,
  stripeEvent, stripeIds, userIdOf, type BillingInstall } from "../support/billing";
import { uiPath } from "../support/browser";
import { readInstall } from "../support/installs";
import { patchSettings } from "../support/invocation";
import { REGISTRY } from "../support/modules";
import { errorCodeOf, routeCall, type RouteAnswer } from "../support/routes";
import { forSlice } from "../support/slices";
import { expect, test } from "../support/test";

const profile = {
  origin: "https://customer.example.com",
  successPath: "/account/paid",
  cancelPath: "/account/cancelled",
  portalPath: "/account/billing",
};
const unknown = "BILLING_RETURN_PROFILE_UNKNOWN";
const invalid = "BILLING_INVALID_REQUEST";
const captureOrigin = process.env.STRIPE_CAPTURE_URL?.replace(/\/+$/, "") ?? "";

interface Captured {
  readonly sequence: number;
  readonly path: string;
  readonly successUrl: string | null;
  readonly cancelUrl: string | null;
  readonly returnUrl: string | null;
  readonly idempotencyKeyDigest: string | null;
  readonly forwarded: boolean;
  readonly status: number;
}

async function captures(request: APIRequestContext): Promise<Captured[]> {
  const response = await request.get(captureOrigin + "/_stripe-capture/records");
  expect(response.status()).toBe(200);
  const body: unknown = await response.json();
  expect(isRecord(body) && Array.isArray(body.records), "capture returns its session evidence").toBe(true);
  return (body as { records: Captured[] }).records;
}

function refused(answer: RouteAnswer, status: number, code: string): void {
  expect(answer.status, answer.body.toString("utf8")).toBe(status);
  expect(errorCodeOf(answer)).toBe(code);
}

function providerRedirect(answer: RouteAnswer, host: string): void {
  expect(answer.status, answer.body.toString("utf8")).toBe(200);
  const value = redirectUrlOf(answer);
  expect(value).not.toBeNull();
  const url = new URL(value as string);
  expect([url.protocol, url.hostname, url.port, url.username, url.password]).toEqual(["https:", host, "", "", ""]);
}

function post(request: APIRequestContext, kind: "checkout-sessions" | "portal-sessions",
  attributes?: Record<string, unknown>, options: { client?: Client; token?: string | null; key?: string } = {}): Promise<RouteAnswer> {
  return routeCall(request, options.client ?? admin, BILLING_ID, "/" + kind, {
    method: "POST",
    headers: {
      "Content-Type": "application/vnd.api+json",
      ...(options.key === undefined ? {} : { "Idempotency-Key": options.key }),
    },
    body: JSON.stringify({ data: { type: kind, ...(attributes === undefined ? {} : { attributes }) } }),
    token: options.token,
  });
}

test.describe("P6.16 external billing return", forSlice("p6/16"), () => {
  test.describe.configure({ mode: "serial" });
  let context: APIRequestContext | null = null;
  let billing: BillingInstall | null = null;
  let app: Resource | null = null;
  let plan: Resource | null = null;
  let armed = false;

  function installed(): BillingInstall {
    expect(billing, "the fixture billing install exists").not.toBeNull();
    return billing as BillingInstall;
  }

  function checkoutPlan(): string {
    expect(plan, "a purchasable plan exists").not.toBeNull();
    return (plan as Resource).id;
  }

  async function saveProfile(request: APIRequestContext, value: typeof profile | null): Promise<void> {
    const saved = await patchSettings(request, admin, installed().installId, { "external-return": value });
    expect(saved.status, show(saved)).toBe(200);
    expect(resourceOf(saved).attributes).toMatchObject({
      settings: { "external-return": value },
      resolvedSettings: { "external-return": value },
    });
    // Read the persisted install through the normal API. Never retry a checkout mutation to
    // wait for config; the single business call then exercises the platform's admission path.
    const read = await readInstall(request, admin, installed().installId);
    expect(read.status, show(read)).toBe(200);
    expect(resourceOf(read).attributes.resolvedSettings).toMatchObject({ "external-return": value });
  }

  async function auditProfileChange(request: APIRequestContext, previous: number): Promise<void> {
    const found = await until(async () => {
      const result = await call(request, admin, "GET",
        `/api/audit-events?filter[eventType]=tenant-module.settings-changed&filter[targetId]=${encodeURIComponent(installed().installId)}&page[size]=100`);
      expect(result.status, show(result)).toBe(200);
      return resourcesOf(result);
    }, (rows) => rows.length > previous, 30_000);
    expect(found.length).toBeGreaterThan(previous);
    const changed = found.find((row) => isRecord(row.attributes.details)
      && Array.isArray(row.attributes.details.keys) && row.attributes.details.keys.includes("external-return"));
    expect(changed, "settings audit names the changed key").toBeDefined();
    expect(changed?.attributes.details).toMatchObject({ moduleId: BILLING_ID, keys: ["external-return"] });
    expect(JSON.stringify(changed?.attributes.details)).not.toContain(profile.origin);
  }

  async function auditCount(request: APIRequestContext): Promise<number> {
    const result = await call(request, admin, "GET",
      `/api/audit-events?filter[eventType]=tenant-module.settings-changed&filter[targetId]=${encodeURIComponent(installed().installId)}&page[size]=100`);
    expect(result.status, show(result)).toBe(200);
    return resourcesOf(result).length;
  }

  test.beforeAll(async ({ playwright, moduleFixture }) => {
    const why = billingUnavailable(moduleFixture, platformAdmin);
    // Formal p6/16 gate never admits a missing fixture or a previous module version.
    expect(why).toBeNull();
    expect(platformAdmin).not.toBeNull();
    expect(captureOrigin, "set STRIPE_CAPTURE_URL to the loopback recorder").toBeTruthy();
    test.setTimeout(180_000);
    context = await playwright.request.newContext();
    const ready = await context.get(captureOrigin + "/_stripe-capture/health");
    expect(ready.status()).toBe(200);
    const versionId = await registerBilling(context, platformAdmin as Client, proxyBilling(moduleFixture));
    const registered = await call(context, platformAdmin as Client, "GET", `${REGISTRY}/${versionId}`);
    expect(registered.status, show(registered)).toBe(200);
    const version = String(resourceOf(registered).attributes.version);
    const match = /^(\d+)\.(\d+)\.\d+$/.exec(version);
    expect(match !== null && (Number(match[1]) > 0 || Number(match[2]) >= 6), `kn-billing ${version} has external returns`).toBe(true);
    billing = await installBilling(context, admin, versionId);
    plan = await createPlan(context, admin);
    const buyer = await userIdOf(context, admin);
    await deliver(context, admin, billing.webhookSecret, stripeEvent("checkout.session.completed", checkoutCompleted(buyer, stripeIds().customer)));
    const armedResult = await context.post(captureOrigin + "/_stripe-capture/records");
    expect(armedResult.status()).toBe(200);
    armed = true;
  });

  test.afterAll(async () => {
    if (context === null) return;
    try {
      if (armed) await context.delete(captureOrigin + "/_stripe-capture/records");
      if (app !== null) await call(context, admin, "DELETE", "/api/connected-apps/" + app.id);
      await removeBilling(context, admin, platformAdmin, billing);
    } finally {
      await context.dispose();
    }
  });

  test("the profile defaults off and the original shell returns reach Stripe unchanged", async ({ request }) => {
    const install = await readInstall(request, admin, installed().installId);
    expect(resourceOf(install).attributes.resolvedSettings).toMatchObject({ "external-return": null });
    const before = (await captures(request)).length;
    refused(await post(request, "checkout-sessions", { plan: checkoutPlan(), returnProfile: "external" }), 422, unknown);
    refused(await post(request, "portal-sessions", { returnProfile: "external" }), 422, unknown);
    expect(await captures(request)).toHaveLength(before);
    providerRedirect(await post(request, "checkout-sessions", { plan: checkoutPlan() }), CHECKOUT_HOST);
    providerRedirect(await post(request, "portal-sessions"), PORTAL_HOST);
    const captured = (await captures(request)).slice(before);
    expect(captured).toHaveLength(2);
    expect(captured[0]).toMatchObject({
      path: "/v1/checkout/sessions", forwarded: true,
      successUrl: uiPath("/m/kn-billing/account") + "?checkout=complete&session={CHECKOUT_SESSION_ID}",
      cancelUrl: uiPath("/m/kn-billing/plans"),
    });
    expect(captured[1]).toMatchObject({
      path: "/v1/billing_portal/sessions", forwarded: true, returnUrl: uiPath("/m/kn-billing/account"),
    });
  });

  test("only an admin writes a schema-validated and audited profile for a reviewed registered app", async ({ request }) => {
    const registered = await create(request, admin, "/api/connected-apps", "connected-apps", {
      name: uniqueName("acc-p616-app"),
      clientType: "public",
      grantTypes: ["authorization_code"],
      scopes: ["openid", "profile", "api"],
      redirectUris: [profile.origin + "/oauth/callback"],
      active: true,
    });
    expect(registered.status, show(registered)).toBe(201);
    app = resourceOf(registered);
    const read = await call(request, admin, "GET", "/api/connected-apps/" + app.id);
    expect(read.status, show(read)).toBe(200);
    expect(resourceOf(read).attributes).toMatchObject({
      clientType: "public", active: true, grantTypes: ["authorization_code"],
      redirectUris: [profile.origin + "/oauth/callback"],
    });
    // Choice A: the authenticated setup admin verifies the registered origin as part of this
    // approved change. No registry read or permission widening is granted to kn-billing.
    const denied = await patchSettings(request, need(member, "needs MEMBER_TOKEN"), installed().installId, { "external-return": profile });
    expect(denied.status, show(denied)).toBe(403);
    for (const value of [
      { ...profile, origin: "http://customer.example.com" },
      { ...profile, origin: "https://Customer.example.com" },
      { ...profile, origin: "https://customer.example.com:443" },
      { ...profile, origin: "https://customer.example.com/" },
      { ...profile, origin: "https://user@customer.example.com" },
      { ...profile, origin: "https://127.0.0.1" },
      { ...profile, origin: "https://0x7f.0x1" },
      { ...profile, origin: "https://[::1]" },
      { ...profile, origin: "https://*.example.com" },
      { ...profile, origin: "https://customer.example.com." },
      { ...profile, origin: "https://%63ustomer.example.com" },
      { ...profile, origin: "https://customer.example.com#bad" },
      { ...profile, origin: "https://customer.example.com\n" },
      { ...profile, successPath: "//evil.example" },
      { ...profile, cancelPath: "/a/../b" },
      { ...profile, portalPath: "/%2e%2e" },
      { ...profile, portalPath: "/a?query=not-plain" },
      { ...profile, portalPath: "/a#fragment" },
      { ...profile, extra: "unknown" },
      { origin: profile.origin, successPath: profile.successPath },
    ]) {
      const failed = await patchSettings(request, admin, installed().installId, { "external-return": value });
      expect(failed.status, show(failed)).toBe(400);
    }
    const previous = await auditCount(request);
    await saveProfile(request, profile);
    await auditProfileChange(request, previous);
  });

  test("approved external selection sends only the configured path returns to Stripe", async ({ request }) => {
    const before = (await captures(request)).length;
    providerRedirect(await post(request, "checkout-sessions", { plan: checkoutPlan(), returnProfile: "external" }), CHECKOUT_HOST);
    providerRedirect(await post(request, "portal-sessions", { returnProfile: "external" }), PORTAL_HOST);
    const captured = (await captures(request)).slice(before);
    expect(captured).toHaveLength(2);
    expect(captured[0]).toMatchObject({
      path: "/v1/checkout/sessions", forwarded: true,
      successUrl: profile.origin + profile.successPath,
      cancelUrl: profile.origin + profile.cancelPath,
    });
    expect(captured[1]).toMatchObject({
      path: "/v1/billing_portal/sessions", forwarded: true, returnUrl: profile.origin + profile.portalPath,
    });
    for (const value of [captured[0].successUrl, captured[0].cancelUrl, captured[1].returnUrl]) {
      const parsed = new URL(value as string);
      expect(parsed.origin).toBe(profile.origin);
      expect([parsed.search, parsed.hash, parsed.username, parsed.password]).toEqual(["", "", "", ""]);
    }
  });

  test("unknown, malformed and legacy caller URL selections never reach the provider", async ({ request }) => {
    const before = (await captures(request)).length;
    for (const value of ["unknown", "shell", "https://evil.example"]) {
      refused(await post(request, "checkout-sessions", { plan: checkoutPlan(), returnProfile: value }), 422, unknown);
      refused(await post(request, "portal-sessions", { returnProfile: value }), 422, unknown);
    }
    for (const value of [null, 1, { origin: "https://evil.example" }]) {
      refused(await post(request, "checkout-sessions", { plan: checkoutPlan(), returnProfile: value }), 400, invalid);
      refused(await post(request, "portal-sessions", { returnProfile: value }), 400, invalid);
    }
    for (const legacy of ["successUrl", "cancelUrl", "returnUrl"]) {
      refused(await post(request, "checkout-sessions", { plan: checkoutPlan(), [legacy]: "https://evil.example" }), 400, invalid);
      refused(await post(request, "portal-sessions", { returnProfile: "external", [legacy]: "https://evil.example" }), 400, invalid);
    }
    expect(await captures(request)).toHaveLength(before);
  });

  test("external selection gives no new member permission, including across tenants", async ({ request }) => {
    const before = (await captures(request)).length;
    const { client, cleanup } = await nonMember(request);
    try {
      for (const kind of ["checkout-sessions", "portal-sessions"] as const) {
        const attributes = kind === "checkout-sessions" ? { plan: checkoutPlan(), returnProfile: "external" } : { returnProfile: "external" };
        expect((await post(request, kind, attributes, { client })).status).toBe(403);
        expect((await post(request, kind, attributes, { token: need(tenantB, "needs tenant B").token })).status).toBe(401);
      }
    } finally {
      await cleanup();
    }
    expect(await captures(request)).toHaveLength(before);
  });

  test("a repeated checkout key cannot create a second session after changing the plan or profile", async ({ request }) => {
    const before = (await captures(request)).length;
    const key = uniqueName("acc-p616-session");
    const first = await post(request, "checkout-sessions", { plan: checkoutPlan(), returnProfile: "external" }, { key });
    providerRedirect(first, CHECKOUT_HOST);
    const repeat = await post(request, "checkout-sessions", { plan: checkoutPlan(), returnProfile: "external" }, { key });
    providerRedirect(repeat, CHECKOUT_HOST);
    expect(redirectUrlOf(repeat)).toBe(redirectUrlOf(first));
    const other = await createPlan(request, admin);
    for (const attributes of [{ plan: other.id, returnProfile: "external" }, { plan: checkoutPlan() }]) {
      const changed = await post(request, "checkout-sessions", attributes, { key });
      if (changed.status === 200) {
        expect(redirectUrlOf(changed)).toBe(redirectUrlOf(first));
      } else {
        expect(changed.status).toBe(424);
        expect(errorCodeOf(changed)).toBe("BILLING_PROVIDER_ERROR");
      }
    }
    const captured = (await captures(request)).slice(before);
    expect(captured.filter((record) => record.forwarded)).toHaveLength(1);
    expect(captured[0].idempotencyKeyDigest).toMatch(/^[a-f0-9]{64}$/);
    expect(captured.every((record) => record.idempotencyKeyDigest === captured[0].idempotencyKeyDigest)).toBe(true);
  });

  test("removing a configured profile stops external returns after the reviewed app disable", async ({ request }) => {
    expect(app).not.toBeNull();
    const previous = await auditCount(request);
    // In choice A the operator retires the setting in the same reviewed app change.
    await saveProfile(request, null);
    const disabled = await call(request, admin, "PATCH", "/api/connected-apps/" + (app as Resource).id, {
      data: { type: "connected-apps", id: (app as Resource).id, attributes: { active: false } },
    });
    expect(disabled.status, show(disabled)).toBe(200);
    await auditProfileChange(request, previous);
    const before = (await captures(request)).length;
    refused(await post(request, "checkout-sessions", { plan: checkoutPlan(), returnProfile: "external" }), 422, unknown);
    refused(await post(request, "portal-sessions", { returnProfile: "external" }), 422, unknown);
    expect(await captures(request)).toHaveLength(before);
    providerRedirect(await post(request, "portal-sessions"), PORTAL_HOST);
    expect((await captures(request)).slice(before)).toMatchObject([{ returnUrl: uiPath("/m/kn-billing/account") }]);
  });
});
