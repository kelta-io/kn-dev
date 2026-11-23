/**
 * kn-billing (kn-dev specs/p4/12-billing.md): the billing module, registered by the platform admin
 * and installed by tenant A's admin, beside `stripe-mock` (spec C25).
 *
 * The stack reaches kn-billing through the module fixture's proxy (spec p4/10 C35):
 * `proxy('/kn-billing', upstream)` forwards every request below that prefix, byte for byte, to
 * kn-billing's own address `KN_BILLING_URL`. kn-billing runs with
 * `KN_MODULE_BASE_URL={MODULE_FIXTURE_ORIGIN}/kn-billing` and calls `stripe-mock`, never Stripe.
 *
 * `stripe-mock` is stateless and sends no webhooks, so a case builds a Stripe event, signs it with
 * the credential's `webhookSecret` exactly as Stripe does (`t=<seconds>,v1=<hex HMAC-SHA256 of
 * "t.body">`), and posts it to the public route (spec C9). No case prints a secret: the secrets are
 * registered run secrets.
 */
import { createHmac, randomUUID } from "node:crypto";

import type { APIRequestContext } from "@playwright/test";

import {
  type Client,
  admin,
  call,
  create,
  isRecord,
  resourceOf,
  resourcesOf,
  show,
  uniqueName,
  until,
  type Resource,
} from "./api";
import {
  awaitInstall,
  installVersion,
  noticesSettled,
  relatedId,
  uninstallQuietly,
} from "./installs";
import type { ModuleFixture } from "./module-fixture.mjs";
import { REGISTRY, fetchVersion, storedOf } from "./modules";
import { routeCall, type RouteAnswer } from "./routes";
import { registerSecret } from "./run-secrets";
import { expect } from "./test";

export const BILLING_ID = "kn-billing";
export const BILLING_PREFIX = `/${BILLING_ID}`;
export const PLANS = "kn_billing_plans";
export const CUSTOMERS = "kn_billing_customers";
export const SUBSCRIPTIONS = "kn_billing_subscriptions";
export const LEDGER = "kn_billing_stripe_events";
export const CREDENTIAL = "stripe";
export const CREDENTIAL_TYPE = "kn-billing-stripe";
export const MEMBER_PERMISSION = "KN_BILLING__MEMBER";
export const MANAGE_PERMISSION = "KN_BILLING__MANAGE";
export const SUBSCRIPTION_CHANGED = "kn-billing.subscription-changed";
/** The hosts of `stripe-mock`'s fixture URLs, which C13 declares. */
export const CHECKOUT_HOST = "checkout.stripe.com";
export const PORTAL_HOST = "billing.stripe.com";

/** kn-billing's own address (plain HTTP), or `null`: every kn-billing case skips without it. */
export const billingUrl: string | null =
  process.env.KN_BILLING_URL?.trim() || null;

/** The fixture's proxy (spec p4/10 C35), when this fixture build has it. */
interface ProxyingFixture {
  proxy(prefix: string, upstream: string): string;
}

function hasProxy(
  fixture: ModuleFixture,
): fixture is ModuleFixture & ProxyingFixture {
  return (
    typeof (fixture as unknown as Partial<ProxyingFixture>).proxy === "function"
  );
}

/** Why the kn-billing cases cannot run here, or `null` when they can. */
export function billingUnavailable(
  fixture: ModuleFixture,
  operator: Client | null,
): string | null {
  if (billingUrl === null) return "KN_BILLING_URL is not set (spec p4/12 C25)";
  if (operator === null)
    return "needs PLATFORM_BASE_URL and PLATFORM_TOKEN: kn-billing is a registered version";
  if (!hasProxy(fixture))
    return "the module fixture has no proxy yet (spec p4/10 C35)";
  return null;
}

/** Routes kn-billing's prefix to kn-billing; returns the manifest URL the platform registers. */
export function proxyBilling(fixture: ModuleFixture): string {
  if (billingUrl === null || !hasProxy(fixture))
    throw new Error("kn-billing unavailable");
  const base = fixture.proxy(BILLING_PREFIX, billingUrl);
  return `${base.replace(/\/$/, "")}/.well-known/kn-module.json`;
}

export interface BillingInstall {
  readonly versionId: string;
  readonly installId: string;
  readonly principalId: string;
  readonly credentialId: string;
  /** The credential's webhook secret (a registered run secret). */
  readonly webhookSecret: string;
}

/** Registers kn-billing's version as the platform admin; returns the registry version's id. */
export async function registerBilling(
  request: APIRequestContext,
  operator: Client,
  manifestUrl: string,
): Promise<string> {
  // 200 when a suite before this one left the same version registered (the fetch is idempotent).
  const fetched = await fetchVersion(request, operator, manifestUrl, undefined, REGISTRY);
  return storedOf(fetched, fetched.status === 200 ? 200 : 201).id;
}

/** Creates tenant A's `stripe` credential with fresh test secrets; returns its id and webhook secret. */
export async function createStripeCredential(
  request: APIRequestContext,
  client: Client,
): Promise<{ id: string; webhookSecret: string }> {
  const token = uniqueName("acc").replace(/[^A-Za-z0-9]/g, "");
  const secretKey = registerSecret(`sk_test_${token}`);
  const webhookSecret = registerSecret(`whsec_${token}`);
  const created = await create(
    request,
    client,
    "/api/credentials",
    "credentials",
    {
      name: CREDENTIAL,
      credentialType: CREDENTIAL_TYPE,
      description: "Acceptance: the stripe-mock account",
      properties: {},
      secret: { secretKey, webhookSecret },
    },
  );
  expect(created.status, show(created)).toBe(201);
  return { id: resourceOf(created).id, webhookSecret };
}

/** Installs the registered version for `client`'s tenant and creates its credential. */
export async function installBilling(
  request: APIRequestContext,
  client: Client,
  versionId: string,
): Promise<BillingInstall> {
  // The install consents to its destructive steps: a new collection with `ownerScope: PORTAL` or
  // `writableBy: module` is an access step, and every access step is destructive, by create as
  // by update (spec p2/31 R18, R21).
  const installId = await installVersion(request, client, versionId, true);
  const install = await awaitInstall(
    request,
    client,
    installId,
    (a) => a.status === "active" && noticesSettled(a),
  );
  const principalId = relatedId(install, "principal");
  expect(principalId, `install ${installId} names no principal`).not.toBeNull();
  const credential = await createStripeCredential(request, client);
  return {
    versionId,
    installId,
    principalId: principalId as string,
    credentialId: credential.id,
    webhookSecret: credential.webhookSecret,
  };
}

/** Uninstalls with `removeData`, deletes the credential and the registered version; any outcome. */
export async function removeBilling(
  request: APIRequestContext,
  client: Client,
  operator: Client | null,
  install: BillingInstall | null,
): Promise<void> {
  if (install === null) return;
  // The credential first: while a credential of billing's type exists, the uninstall plan answers
  // the blocker MODULE_ROW_IN_USE (spec p4/03 C18) and billing stays installed.
  await call(
    request,
    client,
    "DELETE",
    `/api/credentials/${install.credentialId}`,
  );
  await uninstallQuietly(request, client, install.installId, true);
  if (operator !== null)
    await call(request, operator, "DELETE", `${REGISTRY}/${install.versionId}`);
}

// ---------------------------------------------------------------------------------------------
// Plans and records
// ---------------------------------------------------------------------------------------------

export interface PlanOptions {
  readonly kind?: "default" | "subscription";
  readonly active?: boolean;
  /** `null` creates the plan without a price. */
  readonly stripePriceId?: string | null;
}

/** A Stripe Price id `stripe-mock` accepts. */
export function priceId(): string {
  return `price_${randomUUID().replace(/-/g, "").slice(0, 24)}`;
}

/** Creates a plan as `client`; asserts 201. */
export async function createPlan(
  request: APIRequestContext,
  client: Client,
  options: PlanOptions = {},
): Promise<Resource> {
  const code = uniqueName("acc-plan").replace(/_/g, "-").toLowerCase();
  const created = await create(request, client, `/api/${PLANS}`, PLANS, {
    code,
    name: `Plan ${code}`,
    kind: options.kind ?? "subscription",
    active: options.active ?? true,
    ...(options.stripePriceId === null
      ? {}
      : { stripePriceId: options.stripePriceId ?? priceId() }),
  });
  expect(created.status, show(created)).toBe(201);
  return resourceOf(created);
}

/** The records of `collection` whose `field` equals `value`; asserts 200. */
export async function recordsWhere(
  request: APIRequestContext,
  client: Client,
  collection: string,
  field: string,
  value: string,
): Promise<Resource[]> {
  const read = await call(
    request,
    client,
    "GET",
    `/api/${collection}?filter[${field}][eq]=${encodeURIComponent(value)}&page[size]=100`,
  );
  expect(read.status, show(read)).toBe(200);
  return resourcesOf(read);
}

/** Reads `collection` where `field` equals `value` until `accept` holds; asserts it. */
export async function awaitRecords(
  request: APIRequestContext,
  client: Client,
  collection: string,
  field: string,
  value: string,
  accept: (rows: Resource[]) => boolean = (rows) => rows.length > 0,
  timeoutMs = 30_000,
): Promise<Resource[]> {
  const found = await until(
    () => recordsWhere(request, client, collection, field, value),
    accept,
    timeoutMs,
  );
  expect(
    accept(found),
    `${collection} ${field}=${value}: ${JSON.stringify(found.map((r) => r.attributes))}`,
  ).toBe(true);
  return found;
}

/** The ledger row of a Stripe event, or `null`. */
export async function ledgerOf(
  request: APIRequestContext,
  client: Client,
  eventId: string,
): Promise<Resource | null> {
  const rows = await recordsWhere(
    request,
    client,
    LEDGER,
    "stripeEventId",
    eventId,
  );
  expect(rows.length, `ledger rows of ${eventId}`).toBeLessThanOrEqual(1);
  return rows[0] ?? null;
}

/** The calling user's id (`GET /api/me`). */
export async function userIdOf(
  request: APIRequestContext,
  client: Client,
): Promise<string> {
  const me = await call(request, client, "GET", "/api/me");
  expect(me.status, show(me)).toBe(200);
  return resourceOf(me).id;
}

/**
 * A portal member of tenant A (`PORTAL_TOKEN`, optional), whose profile reads
 * `kn_billing_subscriptions`; the owner-scope case (spec C5) skips without it.
 */
export const portalMember: Client | null =
  (process.env.PORTAL_TOKEN ?? "").trim() === ""
    ? null
    : {
        label: "tenant A portal member",
        base: admin.base,
        token: (process.env.PORTAL_TOKEN ?? "").trim(),
      };

/**
 * Gives the portal member's profile read on `kn_billing_subscriptions` as tenant A's admin, waits
 * until the member reads the collection, and answers the undo. The install grants no data to any
 * profile (spec p4/12 C5), so the owner-scope case grants the read itself; the owner scope still
 * hides every other member's row.
 */
export async function grantPortalRead(
  request: APIRequestContext,
  portal: Client,
): Promise<() => Promise<void>> {
  const me = await call(request, admin, "GET", `/api/users/${await userIdOf(request, portal)}`);
  expect(me.status, show(me)).toBe(200);
  const profile = resourceOf(me).relationships?.profileId?.data;
  expect(isRecord(profile) && typeof profile.id === "string", `the portal member's profile: ${show(me)}`).toBe(true);
  const collections = await call(
    request,
    admin,
    "GET",
    `/api/collections?filter[name][eq]=${SUBSCRIPTIONS}`,
  );
  expect(collections.status, show(collections)).toBe(200);
  const [collection] = resourcesOf(collections);
  expect(collection, `the ${SUBSCRIPTIONS} collection: ${show(collections)}`).toBeDefined();
  const grant = await call(request, admin, "POST", "/api/profile-object-permissions", {
    data: {
      type: "profile-object-permissions",
      attributes: { canCreate: false, canRead: true, canEdit: false, canDelete: false },
      relationships: {
        profileId: { data: { type: "profiles", id: String((profile as Record<string, unknown>).id) } },
        collectionId: { data: { type: "collections", id: collection.id } },
      },
    },
  });
  expect(grant.status, show(grant)).toBe(201);
  const id = resourceOf(grant).id;
  const reads = await until(
    async () => (await call(request, portal, "GET", `/api/${SUBSCRIPTIONS}?page[size]=1`)).status,
    (status) => status === 200,
    15_000,
  );
  expect(reads, "the portal member reads the subscriptions once the grant lands").toBe(200);
  return async () => {
    await call(request, admin, "DELETE", `/api/profile-object-permissions/${id}`);
  };
}

/**
 * A caller without `KN_BILLING__MEMBER`: an `INTERNAL` user of tenant A on a new profile that holds
 * `API_ACCESS` only, called through a PAT tenant A's admin mints. The package grants the
 * permission to every built-in profile (spec p4/12 C5, amended 2026-11-23), so the stack's
 * `MEMBER_TOKEN` user (Standard User) holds it; a custom profile is the one that does not. Answers
 * the client, once it is admitted (`GET /api/me` answers `200`), and the cleanup.
 */
export async function nonMember(
  request: APIRequestContext,
): Promise<{ client: Client; cleanup: () => Promise<void> }> {
  const profile = await call(request, admin, "POST", "/api/profiles", {
    data: {
      type: "profiles",
      attributes: { name: uniqueName("acc-p412-non-member"), description: "kn-acceptance p4/12: API access only" },
    },
  });
  expect(profile.status, show(profile)).toBe(201);
  const profileId = resourceOf(profile).id;
  const toProfile = { profileId: { data: { type: "profiles", id: profileId } } };
  const grant = await call(request, admin, "POST", "/api/profile-system-permissions", {
    data: {
      type: "profile-system-permissions",
      attributes: { permissionName: "API_ACCESS" },
      relationships: toProfile,
    },
  });
  expect(grant.status, show(grant)).toBe(201);
  const user = await call(request, admin, "POST", "/api/users", {
    data: {
      type: "users",
      attributes: {
        email: `acc-p412-${randomUUID().slice(0, 12)}@example.com`,
        firstName: "Acceptance",
        lastName: "Non-member",
        userType: "INTERNAL",
        status: "ACTIVE",
      },
      relationships: toProfile,
    },
  });
  expect(user.status, show(user)).toBe(201);
  const userId = resourceOf(user).id;
  const minted = await call(request, admin, "POST", `/api/admin/users/${userId}/tokens`, {
    data: {
      type: "personal-access-tokens",
      attributes: { name: uniqueName("acc-p412"), expiresAt: new Date(Date.now() + 86_400_000).toISOString() },
    },
  });
  expect(minted.status, `mint a PAT: ${show(minted)}`).toBe(201);
  const client: Client = {
    label: "tenant A user without KN_BILLING__MEMBER",
    base: admin.base,
    token: String(resourceOf(minted).attributes.token),
  };
  registerSecret(client.token ?? "");
  const admitted = await until(
    async () => (await call(request, client, "GET", "/api/me")).status,
    (status) => status === 200,
    30_000,
  );
  expect(admitted, "the new user is admitted").toBe(200);
  return {
    client,
    cleanup: async () => {
      await call(request, admin, "PATCH", `/api/users/${userId}`, {
        data: { type: "users", id: userId, attributes: { status: "INACTIVE" } },
      });
    },
  };
}

/**
 * Null when the shell's `UI_USERNAME` is the API admin the cases subscribe (support/browser.ts says it
 * must be); else why a browser case skips, since it would see another user's account page.
 */
export async function uiUserMismatch(
  request: APIRequestContext,
): Promise<string | null> {
  const expected = (process.env.UI_USERNAME ?? "").trim().toLowerCase();
  const me = await call(request, admin, "GET", "/api/me");
  expect(me.status, show(me)).toBe(200);
  const attributes = resourceOf(me).attributes;
  const names = [attributes.username, attributes.email]
    .filter((v): v is string => typeof v === "string")
    .map((v) => v.toLowerCase());
  return names.includes(expected)
    ? null
    : "UI_USERNAME is not the API_TOKEN user, so the shell would show another account";
}

// ---------------------------------------------------------------------------------------------
// Stripe events and the webhook (spec C9)
// ---------------------------------------------------------------------------------------------

export interface StripeEvent {
  readonly id: string;
  readonly body: string;
}

/** A Stripe event of `type` over `object`, created at `created` (seconds; default now). */
export function stripeEvent(
  type: string,
  object: Record<string, unknown>,
  created = Math.floor(Date.now() / 1000),
): StripeEvent {
  const id = `evt_${randomUUID().replace(/-/g, "").slice(0, 24)}`;
  const body = JSON.stringify({
    id,
    object: "event",
    type,
    created,
    livemode: false,
    api_version: null,
    data: { object },
  });
  return { id, body };
}

/** The `Stripe-Signature` header Stripe sends for `body` at `t` (seconds). */
export function stripeSignature(
  body: string,
  secret: string,
  t = Math.floor(Date.now() / 1000),
): string {
  const v1 = createHmac("sha256", secret)
    .update(`${t}.${body}`, "utf8")
    .digest("hex");
  return `t=${t},v1=${v1}`;
}

/** Posts `body` to the public webhook route of `client`'s tenant, with `signature` (none when `null`). */
export function postWebhook(
  request: APIRequestContext,
  client: Client,
  body: string,
  signature: string | null,
): Promise<RouteAnswer> {
  return routeCall(request, client, BILLING_ID, "/webhooks/stripe", {
    method: "POST",
    token: null,
    headers: {
      "Content-Type": "application/json",
      ...(signature === null ? {} : { "Stripe-Signature": signature }),
    },
    body,
  });
}

/** Signs and posts `event`; asserts the module answered 200. */
export async function deliver(
  request: APIRequestContext,
  client: Client,
  secret: string,
  event: StripeEvent,
): Promise<void> {
  const answer = await postWebhook(
    request,
    client,
    event.body,
    stripeSignature(event.body, secret),
  );
  expect(
    answer.status,
    `webhook ${event.id}: ${answer.body.toString("utf8")}`,
  ).toBe(200);
}

export interface SubscriptionObject {
  readonly id: string;
  readonly customer: string;
  readonly status: string;
  readonly price: string;
  readonly user: string;
  readonly tenantId?: string;
}

/** A Stripe Subscription object as kn-billing reads it (spec C11). */
export function subscriptionObject(
  s: SubscriptionObject,
): Record<string, unknown> {
  const periodEnd = Math.floor(Date.now() / 1000) + 30 * 86400;
  return {
    id: s.id,
    object: "subscription",
    customer: s.customer,
    status: s.status,
    cancel_at_period_end: false,
    canceled_at: s.status === "canceled" ? Math.floor(Date.now() / 1000) : null,
    current_period_end: periodEnd,
    metadata: {
      knUserId: s.user,
      ...(s.tenantId === undefined ? {} : { knTenantId: s.tenantId }),
    },
    items: {
      object: "list",
      data: [
        {
          id: `si_${s.id.slice(4)}`,
          price: { id: s.price, object: "price" },
          current_period_end: periodEnd,
        },
      ],
    },
  };
}

/** A completed subscription-mode Checkout Session for `user` (spec C11). */
export function checkoutCompleted(
  user: string,
  customer: string,
): Record<string, unknown> {
  return {
    id: `cs_test_${randomUUID().replace(/-/g, "").slice(0, 24)}`,
    object: "checkout.session",
    mode: "subscription",
    status: "complete",
    payment_status: "paid",
    client_reference_id: user,
    customer,
    metadata: { knUserId: user },
  };
}

/** Fresh Stripe ids for one subscription. */
export function stripeIds(): { subscription: string; customer: string } {
  const tail = randomUUID().replace(/-/g, "").slice(0, 24);
  return { subscription: `sub_${tail}`, customer: `cus_${tail}` };
}

// ---------------------------------------------------------------------------------------------
// Checkout and the portal (spec C6, C7)
// ---------------------------------------------------------------------------------------------

/** `POST checkout-sessions` for `plan` as `client`; asserts nothing. */
export function checkout(
  request: APIRequestContext,
  client: Client,
  plan: string,
): Promise<RouteAnswer> {
  return routeCall(request, client, BILLING_ID, "/checkout-sessions", {
    method: "POST",
    headers: {
      "Content-Type": "application/vnd.api+json",
      "Idempotency-Key": randomUUID(),
    },
    body: JSON.stringify({
      data: { type: "checkout-sessions", attributes: { plan } },
    }),
  });
}

/** `POST portal-sessions` as `client`; asserts nothing. */
export function portal(
  request: APIRequestContext,
  client: Client,
): Promise<RouteAnswer> {
  return routeCall(request, client, BILLING_ID, "/portal-sessions", {
    method: "POST",
    headers: {
      "Content-Type": "application/vnd.api+json",
      "Idempotency-Key": randomUUID(),
    },
    body: JSON.stringify({ data: { type: "portal-sessions" } }),
  });
}

/** The `data.attributes.url` of a redirect answer (spec C19), or `null`. */
export function redirectUrlOf(answer: RouteAnswer): string | null {
  try {
    const parsed: unknown = JSON.parse(answer.body.toString("utf8"));
    if (
      !isRecord(parsed) ||
      !isRecord(parsed.data) ||
      !isRecord(parsed.data.attributes)
    )
      return null;
    const url = parsed.data.attributes.url;
    return typeof url === "string" ? url : null;
  } catch {
    return null;
  }
}
