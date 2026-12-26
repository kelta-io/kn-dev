# P4.12 — kn-billing: plans, subscriptions, checkout, the customer portal and the Stripe webhook

> **Status:** ✅ Built (kn-protocol kelta-io/kn-protocol#212, #213, #215, #216; kn-sdk-rust
> kelta-io/kn-sdk-rust#86, v0.37.0; kn-sdk-web kelta-io/kn-sdk-web#85–#87, v0.11.1; kn-shell
> kelta-io/kn-shell#114–#117, v0.12.1; kn-core kelta-io/kn-core#248, in CI when this was written; kn-billing
> kelta-io/kn-billing#1–#4, tag `v0.1.0`, image `ghcr.io/kelta-io/kn-billing:0.1.0`
> (`sha256:07c6d0c0db8d7eeb0d37daeb90091d9d0c447b0900d751cfae8da8ced3c62be2`), 2026-11-13). kn-core's
> part is not yet in a kn-core release, kn-billing is not pinned in `distribution.yaml`, and no
> black-box case has run. What the build changed or left is in §10. Spec reviewed (Craig,
> 2026-11-11: "Auto-approve everything"; drafted 2026-11-13).
> **Security paths it plans** (CLAUDE.md rule 10; the reviewer bot reviews this spec, §9):
>
> - **New in kn-billing:** the Stripe webhook's signature check (`crates/kn-billing/src/webhook/`), its
>   handling of the Stripe credential (`crates/kn-billing/src/stripe/credential.rs`), the member
>   routes (`src/routes/`) and the insecure-HTTP gate (`src/config.rs`). C30 adds them to rule 10
>   and to kn-billing's CODEOWNERS.
> - **Changes to existing security paths:**
>   - the module-route redirect answer and the route claim's `ui` member: kn-sdk-rust
>     `crates/kn-routes/` (`module::check`), `crates/kn-jose/` (the claim), and kn-core
>     `crates/kn-core/src/module_routes.rs` and `module_routes/` (C19, C33);
>   - `writableBy: module`: kn-core `crates/core-authz/` (C32).
> - **New security paths elsewhere:** kn-sdk-web's `kn.module-route-button` host check (C20, C30).
>
> The code PRs merge on green under rule 10's Phase 4 exception, and each PR body names the security
> paths it touches.
>
> **Repos:** kn-billing (new, C27–C31), kn-sdk-rust (`kn-routes`), kn-core (module routes, the
> `kn.module-route-button` catalog entry), kn-shell and kn-sdk-web (the block), kn-protocol
> (`module-routes` schema), kn-dev (`acceptance/modules/`, the compose overlay, `distribution.yaml`).
> **Extractor session:** the p4/12 extractor session, 2026-11-13. **Implementer session:** the p4/12 implementer
> session, 2026-11-13.
> **Reference:** `kelta-io/kelta` at `4d681b2a7`. Trust the code at that SHA over any doc. It shows the
> jobs, not the shapes: Java compatibility is dropped (Craig, 2026-11-02).

Reference paths are relative to the `kelta-io/kelta` checkout:

- `BIL/` = `kelta-modules/billing/`, the Rust module on protocol v1 that every billing tenant has used
  since 2026-10-31 (`BIL/CUTOVER.md`).
- `ARCH/` = `.claude/docs/specs/_archive/consumer-alerting/1-portal-billing.md`.
- `HAR/` = `kelta-test-harness/…/BillingModuleScenarioTest.java`.

"Spec p4/NN" is an earlier Phase 4 slice, and its terms are used as defined there: install, consent,
package, route call, delivery, principal, credential read, `kn-module`, the kit. The README's design
calls 1, 3–7, 9 and 11 apply.

## 1. Scope

Inventory rows: `billing.plans-checkout`, `billing.stripe-webhook`. Slice 13 does
`billing.entitlements-passes`.

Today's billing module lets a tenant sell subscriptions to its own members, usually portal users.
The tenant defines plans, each pointing at a price in the tenant's own Stripe account. A member picks
a plan and pays on Stripe's hosted checkout, then manages or cancels the subscription in Stripe's
hosted customer portal. Stripe tells the module what happened through a signed webhook, and the
module keeps a mirror of each member's subscription. The platform's entitlements are computed from
that mirror, which is slice 13.

This slice builds **kn-billing**, a new repo, as a registered tenant-tier module on `kn-module` (spec
p4/10):

- Its package holds the billing collections, two permissions, the Stripe credential type, its
  routes, settings and event type.
- Its UI is declarative views of catalog blocks (spec p4/08 X4), with one new generic block for
  "open the page a module route answers with" (C20).
- It is tested against `stripe-mock`, Stripe's official API mock, and never against Stripe itself.

**Slice 13 seams** are kept and named, but none is built here:

- the plan kind `pass` and its passes;
- the `entitlements` port;
- plans' entitlement maps;
- quotas.

Each is listed in §5 → Hand-offs.

**Gate suites:** this slice moves none. Its black-box cases are in
`acceptance/modules/tests/billing.spec.ts` (`forSlice('p4/12')`). They skip until kn-billing and
`stripe-mock` run beside the stack (C25). Slice 15 adds them to `acceptance/gate/p4.yaml`, with
kn-billing as a registered version and `kn-conformance` against it.

### Terms

| Term | Meaning |
|---|---|
| member | A user of the tenant who buys a plan. Usually a portal user, but any user may be one. |
| Stripe account | The tenant's own Stripe account, reached with the tenant's `kn-billing-stripe` credential. The platform has no Stripe account (R12). |
| plan | A `kn_billing_plans` record: what a member can buy, pointing at one Stripe Price. |
| mirror | The `kn_billing_customers` and `kn_billing_subscriptions` records the module keeps equal to Stripe's state. |
| ledger | `kn_billing_stripe_events`: one record per Stripe event the webhook accepted. |
| granting status | A subscription status that grants its plan: `active`, `trialing` or `past_due` (R6). |

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A tenant defines plans as local records. Each has a unique `code`, a `name`, an optional `description`, a `kind` (`default`, `subscription`, or the one-time kind), a Stripe Price id, `active` and `sortOrder`. Money, currency, interval and trial live on the Stripe Price. The module never computes an amount it charges. | `BIL/src/manifest.rs` (`billing_plans`); `BIL/src/store.rs`; `ARCH/` → Plans |
| R2 | A `default` plan is the free baseline. It cannot be bought. When several are active, the first by `sortOrder`, then `code`, is the default. | `BIL/src/store.rs` (`default_plan`); `BIL/src/actions.rs` |
| R3 | **Checkout** starts a Stripe Checkout Session for the calling member and returns its URL. The plan must be active, not `default`, and have a price. A `subscription` plan uses mode `subscription`. The session carries the member as `client_reference_id`, the member, tenant and plan in `metadata` (and in `subscription_data.metadata` for a subscription), and the member's Stripe customer when one is known. The call uses a Stripe `Idempotency-Key`. Stripe's error text is logged and never returned. | `BIL/src/actions.rs` (`create_checkout_session`); `BIL/src/stripe.rs` |
| R4 | **The customer portal** starts a Stripe Billing Portal Session for the calling member's Stripe customer and returns its URL. A member with no Stripe customer is refused. Upgrades, downgrades, cancellation and proration happen there; their results arrive by webhook. | `BIL/src/actions.rs` (`create_portal_session`) |
| R5 | Checkout and the portal act only for the calling member, never for another user or a fallback actor. Return URLs must stay on an allowed origin, so neither route is an open redirect. | `BIL/src/lib.rs:124-128`; `BIL/src/actions.rs` (`allowedReturnOrigins`) |
| R6 | The subscription mirror records the Stripe subscription id, customer, plan (by the first item's price), status, `currentPeriodEnd`, `cancelAtPeriodEnd`, `canceledAt` and the time of the last applied event. `active`, `trialing` and `past_due` grant the plan. `canceled` and `incomplete_expired` are terminal: no later event moves a row out of them. | `BIL/src/store.rs`; `BIL/src/webhook.rs` |
| R7 | **The webhook** verifies `Stripe-Signature` (`t=…,v1=…`) as HMAC-SHA256 of `t.body` with the tenant's webhook secret, in constant time. It accepts any matching `v1` (secret rotation) within ±300 s of `t`. A bad or missing signature, or no credential, answers `401` alike, so a caller cannot learn whether a tenant has configured billing. A credential the platform cannot hand over right now fails the call, so Stripe retries. | `BIL/src/webhook.rs`; `BIL/src/stripe.rs:162-172` |
| R8 | The webhook applies these events: `checkout.session.completed` (customer mapping), `customer.subscription.created` and `.updated` (upsert by subscription id), and `customer.subscription.deleted` (mark canceled, creating the row if needed). An event older than the row's last applied event changes nothing. Unknown types and events for another tenant answer `200` and change nothing. | `BIL/src/webhook.rs` |
| R9 | The member is found by `client_reference_id`, then `metadata`, then the stored customer mapping. | `BIL/src/webhook.rs` (`member_of`) |
| R10 | A repeated event converges on the same state: upserts are keyed by Stripe ids. | `BIL/src/webhook.rs`; `BIL/src/store.rs` |
| R11 | Members can list the active plans and read their own subscription. | `BIL/src/lib.rs` routes `plans`, `me` |
| R12 | One Stripe credential per tenant holds the secret key and the webhook secret. The module reads it per request with a purpose. No platform-level Stripe account exists. | `BIL/src/actions.rs`; reference credential schema `stripe.input.json` |
| R13 | Stripe sends receipts and dunning mail. The module sends none. | `BIL/README.md` |

## 3. Deliberate changes

### The module

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **Identity.** The module is id `kn-billing`, `tier: tenant`, runtime `http`, built on `kn-module` (spec p4/10). Its base URL serves the version files (spec p4/10 C7). In production the platform operator registers its version (spec p4/01). A tenant admin installs it from the registry with consent (spec p4/03). The deployment is one service the platform operator runs. Every install is one tenant's, and every tenant brings its own Stripe account (R12). | yes | README Q1 and design calls 2 and 3. The module is the reference's, rebuilt on v2 |
| C2 | **No actions, jobs or hooks in this slice.** Every job is a route (checkout, portal), a webhook, a subscription to its own plans (C11) or a record read through the ordinary API (R11, C16). The reference's `list-plans` and `me` routes and actions are dropped, because plans and subscriptions are records members read with an object grant (C16). Slice 13 adds the entitlements port and the pass-expiry job. | yes | Same jobs, simplest design: a record is already a typed, authorized, filterable read. A route that re-serves it is a second API with its own authorization |
| C3 | **Manifest.** `permissions.objects`: `read`, `create` and `edit` on its four collections (C4); `system: []`. The reference asked for `VIEW_ALL_DATA` for the quota hook, which is slice 13's and needs none (README design call 6). `credentials`: `stripe` of type `kn-billing-stripe`. `egress.hosts`: the host of `KN_BILLING_STRIPE_API_BASE` (C24; `api.stripe.com:443` in production), labelled "declared by the module" (spec p4/04 C26). `subscriptions`: `plans`, the record events of `kn_billing_plans` (C11; spec p4/13 C13 adds `record.deleted`). `events`: `kn-billing.subscription-changed` (C12). Routes come from `module-routes.json` (C13); settings from `module-settings.json` (C14).<br><br>**As built:** The manifest has no `events` member: `manifest.v2` has none, and a module's event type is a package `event-types` row (spec p4/05 C20). The plan lists it under `package.steps`, not under `consent`. | yes (consent) | Spec p4/03: consent lists what the module may do. Nothing beyond what it uses |

### Data

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C4 | **Four collections in the package**, `kind: data`. `kn_billing_plans` is the tenant's to edit. The other three set `writableBy: module` (C32), so only kn-billing's principal writes them. Constraints the reference lost when its tables became collections come back as unique fields (spec p2/05):<br><br>**`kn_billing_plans`:** `code` (text, required, unique, `^[a-z0-9][a-z0-9-]{0,62}$`); `name` (text, required); `description` (text); `kind` (picklist `default` \| `subscription`, required; slice 13 adds `pass`); `stripePriceId` (text, unique); `active` (boolean, default true); `sortOrder` (integer, default 0); and the price fields C11 writes: `amount` (decimal), `currency` (text, ISO 4217 upper case), `interval` (picklist `day` \| `week` \| `month` \| `year` \| none), `intervalCount` (integer), `priceSyncedAt` (datetime), `priceError` (text).<br><br>**`kn_billing_customers`:** `user` (lookup to `users`, required, unique; owner field, `ownerScope: PORTAL`), `stripeCustomerId` (text, required, unique).<br><br>**`kn_billing_subscriptions`:** `user` (lookup to `users`, required; owner field, `ownerScope: PORTAL`), `plan` (lookup to `kn_billing_plans`), `stripeSubscriptionId` (text, required, unique), `stripeCustomerId` (text, required), `status` (picklist of Stripe's eight statuses: `incomplete`, `incomplete_expired`, `trialing`, `active`, `past_due`, `canceled`, `unpaid`, `paused`), `currentPeriodEnd` (datetime), `cancelAtPeriodEnd` (boolean), `canceledAt` (datetime), `lastEventAt` (datetime, the applied event's `created`).<br><br>**`kn_billing_stripe_events`:** `stripeEventId` (text, required, unique), `type` (text, required), `createdAt` (datetime, Stripe's `created`), `outcome` (picklist `received` \| `applied` \| `ignored` \| `failed`), `reason` (text, a code from C9, never Stripe's payload). No collection stores a card, an amount paid, an email or a Stripe payload.<br><br>**As built:** The ledger's `type` and `createdAt` are `eventType` and `stripeCreatedAt`: `type` is a reserved field name and `createdAt` is the audit field every collection has. `amount` is a double: no decimal field type fits every currency's scale. | yes | R1, R6. Lookups instead of the reference's free-text `userId` and `planId` give integrity, display values and owner scope (spec p2/25). The reference stored `email` and `stripeProductId` and never read them (dead fields, §4) |
| C5 | **Owner scope keeps portal members to their own rows** (spec p2/25 R2). Scope `PORTAL` scopes portal callers only, so the module's `SERVICE` principal can write a row owned by any member (spec p2/25 R10), and a portal member with read on `kn_billing_subscriptions` reads only their own (spec p2/25 R3, R5). An internal user is not scoped by `PORTAL`. So the account page also fixes its list to the current user (`user eq {$user: id}`, C16), and the setup page (C17) gives the grants to make:<br><br>- read on `kn_billing_plans` and `kn_billing_subscriptions` for the profiles of members;<br>- create, edit and delete on `kn_billing_plans`, plus read on the other three, for profiles holding `KN_BILLING__MANAGE`.<br><br>The install grants no data to any profile (spec p4/03: consent covers the principal only).<br><br>**Amended 2026-11-23 (Craig, after Phase 5 gate diagnostic 3, run 45204469079):** the package grants the system permission `KN_BILLING__MEMBER`, and nothing else, to every built-in profile a signed-in user holds, by name in its `records/profile-system-permissions.json`: System Administrator, Standard User, Read Only, Marketing User, Contract Manager, Solution Manager, Minimum Access and Portal User; not Guest, which is anonymous and so never reaches a `required` route. This is spec p5/14 C7's package grant, as kn-files grants `KN_FILES__USE` (spec p6/04 C14) and kn-mcp `KN_MCP__USE`: the module host writes the rows, an uninstall removes them, and a built-in profile's system permissions cannot change at runtime (kn-core `core-authz` `BuiltInProfiles`), so without the grant no member on a built-in profile could ever buy. Portal User is included, unlike kn-files, because portal members are billing's buyers (this rule's owner scope). The permission only lets a member start a checkout or open the portal for themselves (C6, C7); what a member sees is still decided by the object grants above, which the tenant makes. A tenant keeps a profile from buying by putting its users on a custom profile without the permission.<br><br>**Amended 2026-11-30 (Craig, after the local Phase 5 gate run):** the package also grants `KN_BILLING__MANAGE` to System Administrator, and to no other built-in profile. C12's event type reads as `KN_BILLING__MANAGE`, so a flow on it needs that permission (`eventNotPermitted` otherwise); a flow's writer needs `MANAGE_WORKFLOWS`, which is admin-grade and held by System Administrator only (spec p3/06 C17), and a built-in profile's system permissions cannot change at runtime. Without the grant no user could start a flow on billing's event. A tenant gives `KN_BILLING__MANAGE` to other profiles of its own for the data grants above.<br><br>The page's filter is a convenience. An internal user's read of another member's subscription is authorized by that user's grant, as for any collection. | yes | R11 without a `me` route: the platform's own row scope answers "my subscription" for portal members |

### Checkout and the portal

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C6 | **`POST /{slug}/modules/kn-billing/checkout-sessions`** (route `checkout-sessions`, `required`, permission `KN_BILLING__MEMBER`, answer `redirect` with hosts `checkout.stripe.com`, C19). The body is `{"data": {"type": "checkout-sessions", "attributes": {"plan": "<plan record id>"}}}`. The module checks, in order:<br><br>(1) the signed caller is a user (`caller.userType` is not `SERVICE`), else `403 BILLING_USER_ONLY`;<br>(2) the plan exists, else `404 BILLING_PLAN_NOT_FOUND`;<br>(3) it is active, of kind `subscription`, and has a `stripePriceId`, else `422 BILLING_PLAN_NOT_PURCHASABLE` (a `default` plan included);<br>(4) the member has no subscription in a granting status, else `409 BILLING_ALREADY_SUBSCRIBED`, so a second subscription goes through the portal (C7);<br>(5) the credential read succeeds, else `422 BILLING_NOT_CONFIGURED` (`CREDENTIAL_UNAVAILABLE`, `CREDENTIAL_NOT_DECLARED` or `409 MODULE_NOT_ACTIVE`), or `503` when the read answered `5xx` or `429`.<br><br>Check (4) is read-then-act: two checkouts at once, or a second one before the first's webhook lands, can both pass. D5 says what that costs.<br><br>It then calls Stripe `POST /v1/checkout/sessions` with these parameters: `mode=subscription`; one line item (`price`, `quantity=1`); `success_url` and `cancel_url` (C8); `client_reference_id` = the member's user id; `metadata[knTenantId]`, `metadata[knUserId]` and `metadata[knPlanCode]`, repeated under `subscription_data[metadata]`; `customer` when the member has a `kn_billing_customers` row. The Stripe `Idempotency-Key` is `kn-billing:checkout:<installId>:<userId>:<the call's Idempotency-Key>`. The block sends a fresh one per click; a call without one gets a random UUIDv4. The answer is `200` `{"data": {"type": "redirects", "id": "<session id>", "attributes": {"url": "<session url>"}}}`. A Stripe `4xx` is `424 BILLING_PROVIDER_ERROR`. A Stripe `5xx`, a `429` or a timeout (`KN_BILLING_STRIPE_TIMEOUT_MS`) is a module `503`, which the caller sees as spec p4/06 C16's `502 MODULE_ERROR` with no module body; the block shows its generic error. Every code a caller must see is a `4xx`, since a module `4xx` passes through with its body (spec p4/06 C16). Stripe's message is logged at `warn` with its `type` and `code` only. Every error body is a JSON:API error document. | yes | R3, R5. The reference allowed several subscriptions per member and resolved the newest (`current_subscription`); one granting subscription per member is the rule its V178 table had (§4) |
| C7 | **`POST /{slug}/modules/kn-billing/portal-sessions`** (route `portal-sessions`, `required`, `KN_BILLING__MEMBER`, answer `redirect` with hosts `billing.stripe.com`). The body is `{"data": {"type": "portal-sessions"}}`. The checks are C6 (1) and (5), then the member's `kn_billing_customers` row, else `404 BILLING_NO_CUSTOMER`. The call is Stripe `POST /v1/billing_portal/sessions` with `customer` and `return_url` (C8). The answer and error mapping are C6's. | yes | R4, R5 |
| C8 | **Return URLs come from the signed route claim, never from the caller.** Core adds a member to the signed route claim (C33): `route.ui`, the tenant's shell base. That is `platform.ui-base-url` (else `platform.public-base-url`) joined with `/{slug}`, the base the member's browser has the shell on. The return URL is `route.ui` joined with the install's setting `success-path`, `cancel-path` or `portal-return-path` (C14). Each setting matches `^(/[A-Za-z0-9_~-][A-Za-z0-9._~-]*)+$`: one or more path segments, so no `//`, no `.` or `..` segment, no query, fragment, scheme or host. A checkout `success_url` appends `?checkout=complete&session={CHECKOUT_SESSION_ID}` (Stripe's placeholder). The reference's `allowedReturnOrigins` list and the caller's `successUrl` and `cancelUrl` are gone.<br><br>**As built:** The settings reach a route in the signed claim too: `route.settings` (C33).<br><br>**Amendment (Craig, 2026-12-25; [p6/16](../p6/16-billing-external-return.md)):** kn-billing 0.6 adds an optional, null-by-default `external-return` setting. A setup administrator verifies and approves one active public connected-app HTTPS origin and three fixed paths. A member selects it with the closed `returnProfile: "external"` command attribute; the signed settings supply the validated exact origin and paths. No caller URL member is allowed (legacy `successUrl`, `cancelUrl` and `returnUrl` are invalid requests). External returns contain no query, session or member identifier. The original signed shell behavior, including its success query, remains the default and remains the node routes’ destination. Missing or invalid external configuration and unknown profiles answer `422 BILLING_RETURN_PROFILE_UNKNOWN`. This amendment does not grant connected-app access to billing or change the provider answer hosts. | yes | R5 with nothing to configure and nothing to forge: the signed claim names the shell base, which the caller cannot choose |

### The webhook

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C9 | **`POST /{slug}/modules/kn-billing/webhooks/stripe`** (route `stripe-webhook`, `public`, `maxBodyBytes` 524288; spec p4/06 C3). The path holds the tenant slug, so the webhook URL the tenant registers in Stripe is `{platform.public-base-url}/{slug}/modules/kn-billing/webhooks/stripe`. The setup page shows it (C17). The handler runs these steps:<br><br>(1) **Check the header before any secret is read.** Parse `Stripe-Signature` (the one header taken from `UntrustedHeaders`, spec p4/10 C17). It needs exactly one `t` (decimal seconds), at least one `v1` of 64 hex digits, and `abs(now − t) ≤ webhookToleranceSeconds` (C14, default 300). Anything else answers `401`, so a forged post without a fresh, well-formed header costs no credential read.<br>(2) **The webhook secret**, from the install's secret cache. This is a `Secret`, one entry per install, held at most 60 s, and refetched at most once per 10 s after a mismatch. A rotation in the vault therefore takes effect within 60 s, or at the first mismatch after 10 s. On a miss the module reads the credential (`purpose: stripe-webhook-verify`). `CREDENTIAL_UNAVAILABLE`, `CREDENTIAL_NOT_DECLARED` and `409 MODULE_NOT_ACTIVE` answer `401`. A `5xx`, `429` or timeout answers a module `503`, which Stripe sees as `502` and retries. Only the webhook secret is cached; checkout and the portal read the secret key per call (C21).<br>(3) **Verify the signature.** Compute `hex(HMAC-SHA256(webhookSecret, t + "." + raw body))` over the raw bytes. Compare it with every `v1` in constant time (`subtle`). Accept when one matches. Every failure answers `401` with no body, the same as a missing credential, and is logged at `info` with a reason code (`no-header`, `bad-header`, `no-match`, `stale`), never the header or body.<br>(4) **Parse** the body as a Stripe event (`id`, `type`, `created`, `data.object`). A body that is not one answers `400`.<br>(5) **Tenant check.** An event whose `data.object.metadata.knTenantId` is present and names another tenant is recorded `ignored` with reason `other-tenant` and answers `200`. This happens when one Stripe account feeds several tenants.<br>(6) **Ledger** (C10), then **apply** (C11).<br><br>The answer is `200` with no body once the event is `applied` or `ignored`. A transient platform failure answers a module `503` (`502` to Stripe), so Stripe retries. Who can tell what apart: a tenant without an active install answers `404` at the edge (spec p4/06 C9), and a credential the platform cannot hand over right now answers `502`. Neither reveals whether a credential is configured or a secret matched. An apply that fails for good is recorded `failed` with its reason and answers `200`, so Stripe stops retrying an event that cannot succeed. | yes | R7–R9. The path carries the slug because a module route is per install (spec p4/06). The verification is the reference's, on the raw body spec p4/06 guarantees. The header check comes first so anonymous posts cannot spend the install's credential-read budget (spec p4/04 C24 (6)) |
| C10 | **The ledger dedupes by event id.** Before applying, the handler creates a `kn_billing_stripe_events` row (`outcome: received`):<br><br>- A unique violation on `stripeEventId` means the event arrived before. If that row is `applied`, `ignored` or `failed`, the answer is `200` with nothing applied.<br>- If it is still `received` (an earlier attempt failed midway), the event is applied again. Every write is an idempotent upsert keyed by Stripe ids, so re-applying converges.<br>- After applying, the row is updated to its outcome.<br><br>The admin sees every event and its outcome in the setup page's Events tab. | yes | R10, plus a record of what arrived. The reference had no event ledger and no way to see what Stripe sent |
| C11 | **What each event does**, as the principal through the API, each step an upsert:<br><br>- **`checkout.session.completed`** with `mode: subscription`: find the member (C9 R9 order: `client_reference_id`, then `metadata.knUserId`). A value that is not a UUID, or not a user of the tenant (the lookup write answers `422`), records `failed` with reason `unknown-member`. Otherwise upsert `kn_billing_customers` by `user` with `stripeCustomerId` = `customer`.<br>- **`customer.subscription.created`, `.updated` and `.deleted`:**<br>&nbsp;&nbsp;- Find the row by `stripeSubscriptionId`. With none, find the member by `metadata.knUserId`, then by the customer mapping. With none, record `failed` with reason `unknown-member`.<br>&nbsp;&nbsp;- Skip as `ignored` with reason `stale` when the row's `lastEventAt` is later than the event's `created`. On equal times, the module fetches the subscription from Stripe (`GET /v1/subscriptions/{id}`) and writes what Stripe holds now, since `created` has one-second resolution.<br>&nbsp;&nbsp;- Skip as `ignored` with reason `terminal` when the row is `canceled` or `incomplete_expired` (R6).<br>&nbsp;&nbsp;- Otherwise write `plan` (the plan whose `stripePriceId` is `items.data[0].price.id`, else null), `status`, `currentPeriodEnd` (the subscription's, else the first item's), `cancelAtPeriodEnd`, `canceledAt`, `stripeCustomerId` and `lastEventAt`. `.deleted` writes `status: canceled`.<br>&nbsp;&nbsp;- Upsert the customer mapping when it is missing.<br>&nbsp;&nbsp;- When `status` or `plan` changed, publish C12's event.<br>- **Every other type** (among them `invoice.*`, `checkout.session.async_payment_*` and a `payment`-mode checkout, whose passes are slice 13's) (spec p4/13 C16 handles the payment-mode ones) is recorded `ignored` with reason `unhandled`. | yes | R6, R8, R9 |
| C12 | **`kn-billing.subscription-changed`**: an `event-types` row the package adds (spec p4/05 C20). Its members are `owner: module:kn-billing`, `producers: ["module:kn-billing"]`, `category: kn-billing`, `scope: tenant`, `stream: KELTA_EVENTS`, `audit: false`, `triggerable: true` and `readPermission: KN_BILLING__MANAGE`. Its `inputSchema` is an object of the payload's members: strings, with `plan`, `previousStatus` and `previousPlan` nullable. The module publishes it after a subscription row changes `status` or `plan`. Its payload is `{subscription, user, plan, planCode, status, previousStatus, previousPlan}` (record ids and codes, nothing from Stripe's payload). The event id is a UUIDv5 of the Stripe event id and the subscription id, so a re-applied event publishes no second event (spec p4/05 C22). Flows start on it (spec p3/09), and other installs may subscribe to it (spec p4/05 C2). kn-billing never subscribes to it itself: spec p4/05 C7 never delivers a module's own published events back to it (an install is not told about its own writes). Slice 13 therefore recomputes the member's entitlements inside the webhook apply, after the subscription write and before the `200` (spec p4/13 C10), not from this event. | yes | README design call 6's seam, and spec p4/05 X5. The reference published nothing after its worker copy went |
| C13 | **`module-routes.json`** (spec p4/06):<br><br>- `checkout-sessions`: `POST /checkout-sessions`, `required`, `KN_BILLING__MEMBER`, `maxBodyBytes` 4096, `answer: {kind: redirect, hosts: ["checkout.stripe.com"]}`.<br>- `portal-sessions`: `POST /portal-sessions`, the same with `billing.stripe.com`.<br>- `stripe-webhook`: `POST /webhooks/stripe`, `public`, `maxBodyBytes` 524288.<br><br>The package's `permissions` rows add `KN_BILLING__MEMBER` ("Buy and manage a billing plan") and `KN_BILLING__MANAGE` ("Manage billing plans and see subscriptions"). Both are `setupGrade: false`, except `KN_BILLING__MANAGE`, which gates the setup page and so is `setupGrade: true` (spec p2/41).<br><br>**As built:** Both permissions are `setupGrade: false`: the setup-grade set is core's embedded catalog (spec p2/41), so a module's permission is never setup-grade, and the setup route lists `VIEW_SETUP` only (C17). | yes | Spec p4/06 X3, with the redirect answer C19 adds. The permission names follow spec p4/03 C7's `<MODULE>__` prefix |
| C14 | **`module-settings.json`** (spec p4/04 C21), per install:<br><br>- `success-path` (default `/m/kn-billing/account`), `cancel-path` (default `/m/kn-billing/plans`) and `portal-return-path` (default `/m/kn-billing/account`), each a string with C8's `pattern` in its JSON Schema, so the platform refuses a bad value at the settings write (spec p4/04 C20) before the module sees it;<br>- `webhook-tolerance-seconds` (integer 60–600, default 300);<br>- `ledger-retention-days` (integer 7–3650, default 90; C35).<br><br>The keys are kebab-case: a module setting key matches `^[a-z][a-z0-9-]*(\.[a-z][a-z0-9-]*){0,3}$` (`kn-module`'s packer and the platform's `module-settings.json` check), so the camelCase keys first written here were refused at pack (found by the build, 2026-11-13). | yes | Rule 1: where the member lands, and how much clock skew the tenant accepts, are the tenant's choices. Stripe's own default tolerance is 300 s |
| C15 | **Plan prices are read from Stripe, never typed in.** The subscription `plans` receives `record.created` and `record.updated` of `kn_billing_plans` (and `record.deleted`, amended by spec p4/13 C13). When a delivery's `changedFields` include `stripePriceId`, or it is a create with one, the module calls Stripe `GET /v1/prices/{id}` and writes `amount` (`unit_amount` in the currency's minor units, as a decimal in major units, by ISO 4217 exponent), `currency`, `interval`, `intervalCount`, `priceSyncedAt` and `priceError: null`.<br><br>A Stripe `404` or an inactive price writes `priceError` (`BILLING_PRICE_NOT_FOUND`, `BILLING_PRICE_INACTIVE`) and clears the price fields. A transient failure answers the delivery `503`, so the delivery retries and dead-letters (spec p4/05). A delivery whose `changedFields` are only the price fields is acknowledged with no call, so the module's own write never loops. | yes | Members need to see what a plan costs (the reference showed no price, §4), and a typed-in amount could disagree with what Stripe charges (R1) |

### UI

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C16 | **Member pages are packaged views** (spec p4/08 C13: names under `kn-billing.`, paths under `/m/kn-billing`, copy as `module.kn-billing.*` messages). App routes, each with permission `KN_BILLING__MEMBER`:<br><br>- **`kn-billing.plans`** (`/m/kn-billing/plans`): a `kn.record-list` of `kn_billing_plans` with fixed filters `active eq true` and `kind eq subscription`, sorted by `sortOrder`, with columns `name`, `description`, `amount`, `currency` and `interval`. A row opens `kn-billing.plan`.<br>- **`kn-billing.plan`** (`/m/kn-billing/plans/:id`): `kn.record-detail` of the plan, with no edit or delete, and a `kn.module-route-button` (C20) labelled "Subscribe" that calls `checkout-sessions` with `{plan: {$route: id}}`.<br>- **`kn-billing.account`** (`/m/kn-billing/account`): a `kn.record-list` of `kn_billing_subscriptions` with the fixed filter `user eq {$user: id}` (owner scope also keeps a portal member to their own rows, C5), with columns `plan`, `status`, `currentPeriodEnd` and `cancelAtPeriodEnd`, and a `kn.module-route-button` labelled "Manage billing" that calls `portal-sessions`.<br><br>The tenant links them from a menu (menus are the tenant's layout, spec p4/08 C13).<br><br>**Copy.** The package's `ui-messages` hold every label, plus one message per module error code: `module.kn-billing.error.BILLING_USER_ONLY`, `…BILLING_PLAN_NOT_FOUND`, `…BILLING_PLAN_NOT_PURCHASABLE`, `…BILLING_ALREADY_SUBSCRIBED`, `…BILLING_NOT_CONFIGURED`, `…BILLING_NO_CUSTOMER` and `…BILLING_PROVIDER_ERROR`. C20 shows them.<br><br>**As built:** A message key holds no underscore, so the error keys are `module.kn-billing.error.<CODE with each "_" replaced by "-">` (`…error.BILLING-USER-ONLY`). The module also answers `400 BILLING_INVALID_REQUEST` for a body that is not the route's document. | yes | R11; README design call 9 and spec p4/08 X4: views of catalog blocks, edited in the view builder, with no bundle |
| C17 | **The setup page** is a packaged setup route `kn-billing.setup` (`/m/kn-billing/setup`, area `setup`, `setupCategory: extensions` from spec p4/09, permissions `KN_BILLING__MANAGE` and `VIEW_SETUP`). It is a `kn.setup-tabs` view with four tabs:<br><br>1. **Plans:** `kn.record-list` and `kn.record-detail` with edit, so the admin creates plans and sees `priceError`.<br>2. **Subscriptions:** read-only list.<br>3. **Customers:** read-only list.<br>4. **Events:** the ledger, newest first, filterable by `outcome`.<br><br>A `kn.card` above the tabs gives the webhook URL (`{origin}/{slug}/modules/kn-billing/webhooks/stripe`, with a copy button), the Stripe events to enable (C11's four), and a link to the credentials page to create the `stripe` credential.<br><br>**As built:** The setup routes list `VIEW_SETUP` only (a setup route lists core setup-grade permissions; `KN_BILLING__MANAGE` gates the data through collection grants and the event type's `readPermission`). The page has no card: `kn.card` has no props and no catalog block renders a text paragraph, so the webhook URL and the events to enable are in kn-billing's `README.md`. The Plans tab's detail, new and edit pages are the setup routes `kn-billing.setup.plan`, `.plan-new` and `.plan-edit`. | yes | The jobs an admin did through generic record pages and Stripe's dashboard, on one page |
| C18 | **The Stripe credential type** `kn-billing-stripe` (spec p4/04 C22: `owner: module:kn-billing`, `scopes: ["tenant"]`, `testable: false`). Its secret schema is `{secretKey: string (^(sk\|rk)_(test\|live)_[A-Za-z0-9]+$), webhookSecret: string (^whsec_[A-Za-z0-9]+$)}`, both required. It has no properties. With no host-valued binding property, the plan shows `CREDENTIAL_UNBOUND` (spec p4/04 C25): the secret opens only for kn-billing's principal, and only after the admin consents. | yes | R12. The reference's `publishableKey` was never read and `allowedReturnOrigins` is replaced by C8 |

### The platform pieces

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C19 | **A redirect answer for module routes** (kn-protocol `module-routes` schema, kn-sdk-rust `kn-routes` `module::check`, kn-core module routes: security paths).<br><br>**The member.** A route may declare `answer: {kind: "redirect", hosts: [<host>, …]}`: 1–8 lower-case DNS names, with no port, no wildcard and no IP literal. Only on a `required` route with methods `POST` only; else `kn_routes::module::check` refuses the file, so the version's fetch answers `422 INVALID_PACKAGE` with `meta.problem: ROUTES` and `pointer` `/routes/<n>/answer` (spec p4/06 C1, C2).<br><br>**What core checks.** For such a route, core reads every module `2xx` answer (at most 16 KiB, else `502 MODULE_ANSWER_REFUSED`). It parses the answer as a JSON:API document whose `data.attributes.url` is an absolute `https` URL with no userinfo, default port, and a host in `hosts`. It then answers `200` with a document it writes itself: `data.type` and `data.id` copied, and `data.attributes.url` re-serialized from the parsed URL (WHATWG serialization). Core and the browser therefore read one string. Anything else is `502 MODULE_ANSWER_REFUSED` with `meta.route`, and the URL is never echoed. A module `4xx` passes through as today.<br><br>**Consent.** The plan lists the hosts under the route. An added host, or a new `redirect` answer, widens (spec p4/06 C6, `kind: capability`).<br><br>**As built:** `answer` is refused on `sse` and `ws` routes too, a host needs two or more labels, and core keeps a route's `answer` in `tenant_module_route.answer` (migration `0084`): the derived edge route does not carry it. | yes | A module must be able to send the member to a page it does not serve (Stripe's checkout), and spec p4/06 C16 refuses `3xx`. A redirect host the admin consented to, checked by core, keeps a module answer from sending the member's browser anywhere else |
| C20 | **`kn.module-route-button`**, a generic catalog block (kn-core `components.json`, kn-shell's catalog, kn-sdk-web's implementation; `bundle: null`, `placements: ["view", "slot"]`, version 1.0.0).<br><br>**Props:** `module` (a module id), `route` (a route key), `label` (≤ 200), `body` (an object of bindable values, sent as `data.attributes`), `type` (the JSON:API `data.type`) and an optional `confirm` (a message key).<br><br>**What it does.** It finds the route in `GET /api/ui/manifest`'s new member `moduleRoutes` (C34) and hides itself when the route is not there. On click it `POST`s `{data: {type, attributes: body}}` to `/{slug}/modules/{module}{path}` with `Content-Type: application/vnd.api+json`, a fresh `Idempotency-Key` and the user's token. On `200` it navigates the window to `data.attributes.url`, only when that is an `https` URL whose host is in the route's declared `hosts`; otherwise it shows a generic error. An error document shows the first error's `detail` from the module's message catalog, else a generic message. The button is disabled while the call is in flight.<br><br>**As built:** The block is 1.0.1: `label` is bindable, so a packaged view binds it with `$message`. An error shows the module's message for its code (C16's key), else the error's `detail` as plain text, else the generic message. The button also needs the route to list `POST`. | yes | The one generic piece a declarative billing UI lacks. Any module with a hosted provider page (checkout, OAuth consent, a signing page) reuses it. The host check repeats core's in the browser, so a block placed on a route without `answer.kind: redirect` never navigates |

### Delivery and tests

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C21 | **The Stripe client** (`crates/kn-billing/src/stripe/`): reqwest with rustls and the webpki roots; no redirect; a deadline of `KN_BILLING_STRIPE_TIMEOUT_MS` (default 20000, 1000–60000); an answer cap of 1 MiB; form-encoded bodies; `Stripe-Version` pinned in code (one version, bumped by a reviewed PR with its fixture changes). The secret key is a `Secret<String>`, read per request (C6, C7, C15) and never cached past the call. The webhook secret alone has C9's bounded cache (spec p4/02 M13's rule for the token applies to the secret too). It sends `Authorization: Bearer <secret>` only to `KN_BILLING_STRIPE_API_BASE`. | no | Rules 5 and 8. A cached secret outlives a rotation the tenant made in the vault |
| C22 | **No state outside the platform but the SDK's install store.** Customers, subscriptions, the ledger and plans are records. The module keeps `kn-module`'s `FileInstallStore` on a volume (`KN_BILLING_STATE_DIR`, default `/var/lib/kn-billing`; spec p4/10 C21) and the default bounded memory answer cache and replay guard. Phase 4 runs one replica. A second replica needs a shared install store (spec p4/10 D3), which is one trait implementation when production needs it (§5 D4). | no | Data belongs to the tenant, under its RLS, field security and audit. The module is stateless but for what M13 requires |
| C23 | **Lifecycle.** `installed` and `upgraded` read nothing and answer `204`; the SDK records the install (spec p4/10 C22). `uninstalled` answers `204`. The uninstall plan keeps the four collections when they have records (spec p4/03 C27 `has-data`), and `removeData` deletes them. A disabled install answers nothing, since the platform sends no call (spec p4/03 C23). Stripe's webhook calls are then refused at the edge: a disabled install serves no route, so an anonymous call is `401 UNAUTHORIZED` (spec [p4/06](06-module-routes.md) C9 (b), D10), and Stripe retries for up to three days. | yes | The tenant's billing history survives an uninstall unless the admin asks otherwise |
| C24 | **Bootstrap config** (`kn_billing::Config::from_env`, rule 6). It takes `kn-module`'s `ModuleConfig` (spec p4/10 C4) plus:<br><br>- `KN_BILLING_STRIPE_API_BASE` (default `https://api.stripe.com`; `https` required unless `KN_BILLING_STRIPE_INSECURE_HTTP=true`, which logs a `warn` at startup and which only the test overlays set, C25);<br>- `KN_BILLING_STRIPE_TIMEOUT_MS`;<br>- `KN_BILLING_STATE_DIR`.<br><br>Any other `KN_BILLING_*` name is refused (`78`). At startup the module packs its manifest (spec p4/10 C6) with `egress.hosts` set to the API base's `host:port`, so the version a platform registers declares the one host this deployment calls. | yes (consent) | Rule 6. The Stripe address is the deployment's, not a tenant's (two tenants cannot want it different), and the manifest must say what the module calls (spec p4/04 C26) |
| C25 | **`stripe-mock` and kn-billing beside the test stacks.**<br><br>**The overlay.** `compose/kn-billing.yaml` (`x-kn-phase: 4`; `compose/modules.yaml` since spec p4/15 C4) is included by `compose/overlays/p4.test.yaml` and `compose/overlays/split.p4.test.yaml`. It defines:<br>- `stripe-mock`: image `stripe/stripe-mock` pinned by digest in `distribution.yaml` `infrastructure`; HTTP on 12111; on the stack's network only; no published port.<br>- `kn-billing`. **Until kn-billing's first release**, the local test overlays build it from the git context `https://github.com/kelta-io/kn-billing.git#${KN_DEV_BILLING_REF:-main}`, as `kn-shell` is built, and the gate cannot run it. **From the first release**, `distribution.yaml` pins it (C29). The gate and split overlays then take `KN_BILLING_IMAGE`, and the local build's default ref is the pinned tag.<br><br>**kn-billing's settings there.** `KN_BILLING_STRIPE_API_BASE=http://stripe-mock:12111`, `KN_BILLING_STRIPE_INSECURE_HTTP=true`, `KN_MODULE_BASE_URL=https://module-fixture:8443/kn-billing`, `KN_MODULE_ISSUER` as the stack's issuer, `KN_MODULE_JWKS_URL` and `KN_MODULE_API_BASE` at the edge on the stack's network (spec p4/10 C4), a state volume, and its port on `127.0.0.1:${KN_DEV_BILLING_PORT:-8091}`.<br><br>**How the stack reaches it.** The stack fetches and calls kn-billing through the module fixture's proxy at `/kn-billing` (spec p4/10 C35), so core trusts no new CA, name or egress entry. The platform never reaches `stripe-mock`; only kn-billing does.<br><br>**What `kn/tests/compose.rs` checks.** Only these overlays set `KN_BILLING_STRIPE_INSECURE_HTTP` or name `stripe-mock`, and `stripe-mock` publishes no port.<br><br>The cases read `KN_BILLING_URL` (kn-billing's own address, for the proxy). In the gate, slice 15 puts kn-billing on the stack's network and registers its version in `fixtures.sh`. | no | README → The gate: "kn-billing, `stripe-mock` and the stub module join both topologies through a Phase 4 overlay". `stripe-mock` is stateless and sends no webhooks, so the cases sign Stripe events themselves with the credential they create (§6) |
| C26 | **kn-billing's own tests and the kit.** Unit and handler tests run on `kn_module::testing::TestPlatform` (spec p4/10 C26) with a `stripe-mock` container in CI (a `services:` container in the CI caller, or `docker run` in a test helper, deadline-bounded). The repo ships `kn-conformance.json` (spec p4/10 X1), whose `stripe-webhook` fixture is a `customer.subscription.updated` event signed `{header: "Stripe-Signature", scheme: "stripe-v1"}` with a test `whsec_` secret. `kn-conformance` adds the scheme `stripe-v1` (`t=<now>,v1=<hex HMAC of "t.body">`) to spec p4/10 C29's `sign.scheme` (kn-protocol fixtures schema). `module-conformance.yml` runs on every PR. | no | Spec p4/10 X1 and README design call 11 |

### The repo

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C27 | **`kelta-io/kn-billing`**, private, created by the implementer with `gh repo create kelta-io/kn-billing --private` before the first PR, with the org's defaults: default branch `main`, squash merge only, auto-merge allowed, delete branch on merge. Branch protection on `main` requires `ci / Quality Gate` and `conformance / Quality Gate`. The licence is the other `kn-*` repos'.<br><br>**As built:** Branch protection requires `ci / Quality Gate` only until the kit image can be pulled in kn-billing's CI (§10). | no | Spec p4/README slice table: "a new repo on `kn-module`" |
| C28 | **Layout.**<br><br>- `Cargo.toml`: a workspace, edition 2024, `[workspace.lints]` with `unsafe_code = "forbid"`.<br>- `rust-toolchain.toml`, pinned as kn-sdk-rust's.<br>- `deny.toml`.<br>- `crates/kn-billing/`, the library and the binary `kn-billing`, with these modules:<br>&nbsp;&nbsp;- `config.rs`<br>&nbsp;&nbsp;- `routes/` (checkout, portal)<br>&nbsp;&nbsp;- `webhook/` (signature, ledger, apply)<br>&nbsp;&nbsp;- `stripe/` (client, credential, types for the fields it reads)<br>&nbsp;&nbsp;- `plans.rs` (C15)<br>&nbsp;&nbsp;- `records.rs` (typed reads and upserts through `PlatformClient`)<br>&nbsp;&nbsp;- `main.rs` (explicit wiring)<br>- `module/kn-module.src.json`, `module/package/` (`records/collections.json`, `fields.json`, `permissions.json`, `credential-types.json`, `event-types.json`, `ui-views.json`, `ui-routes.json`, `ui-messages.json`, `module-routes.json`, `module-settings.json`), embedded at build and packed at startup (C24).<br>- `kn-conformance.json`.<br>- `Dockerfile`: a static musl binary on distroless, as `kn/Dockerfile` does, with a `type=ssh,id=kn-sdk-rust` mount.<br>- `CLAUDE.md` linking kn-dev's guide, `.claude/docs/` (Stripe events, the ledger, the local stack).<br>- `.github/CODEOWNERS`. | no | The kn-notify repo's shape (spec p2/07), minus a database: the module stores records through the API |
| C29 | **CI.**<br><br>- `.github/workflows/ci.yml` calls `kelta-io/kn-dev/.github/workflows/rust-ci.yml@main` with `image: true`, `image-push: tags`, a `push` trigger with `tags: ["v*"]`, and `permissions: {contents: read, packages: write}`. That pushes `ghcr.io/kelta-io/kn-billing:<version>` and `:<sha>` on a `v*` tag.<br>- `.github/workflows/conformance.yml` calls `module-conformance.yml` (spec p4/10 C32) with the image built in the same workflow.<br>- **Secret `KN_DEPLOY_KEYS`:** a read-only deploy key of kn-sdk-rust.<br>- **kn-billing's own deploy key** (read-only) is appended to kn-dev's `KN_GATE_DEPLOY_KEYS`, so `distribution.py check` and the gate read it.<br>- kn-dev's `distribution.yaml` gains the service `kn-billing` (tag, commit and image digest) once it has a release.<br><br>**As built:** kn-dev reads kn-billing through the additive secret `KN_BILLING_DEPLOY_KEY` (as `KN_NOTIFY_DEPLOY_KEY`), not by appending to `KN_GATE_DEPLOY_KEYS`, which cannot be read back. | no | Spec p4/10 C2, C32; CLAUDE.md → CI → Private crates |
| C30 | **Rule 10 and CODEOWNERS.** CLAUDE.md rule 10 gains these paths:<br><br>- kn-billing `crates/kn-billing/src/webhook/` and `crates/kn-billing/src/stripe/credential.rs` (the signature check and the secret's handling);<br>- kn-billing `crates/kn-billing/src/routes/` (acting only for the caller, return URLs);<br>- kn-billing `crates/kn-billing/src/config.rs` (the `KN_BILLING_STRIPE_INSECURE_HTTP` gate);<br>- kn-sdk-web's `kn.module-route-button` (`packages/blocks/src/module-route-button/`, the browser's host check);<br>- kn-core's `writableBy` check (C32) in `crates/core-authz/`, and the route claim's `ui` member (C33).<br><br>The redirect-answer code (C19) and the claim already sit in security paths. kn-billing's `.github/CODEOWNERS` lists them. | no | The webhook is the only thing between the internet and a tenant's subscription records (R7) |
| C31 | **Releases.** kn-billing tags `vX.Y.Z` after a merge, as each repo's guide says (CLAUDE.md → Phase 2 delivery and releases). A tag's image is what a platform operator registers: its version files are served from the running module (spec p4/10 C7). | no | Spec p4/01: a registered version is pinned by `sha256` |
| C32 | **`writableBy: module`, a package collection attribute** (kn-core `core-metadata` and `crates/core-authz/`, a security path). A collection a module package creates may set `writableBy: module`. Then only the owning module's install principals (the `SERVICE` principals of installs of `module:<id>`) may create, edit or delete its records. For every other caller, the Cedar compile clamps the object grant to `read`, whatever a profile or `MODIFY_ALL_DATA` holds, so such a write answers `403 FORBIDDEN`. The tenant may still read, filter and report on the records, and may edit the collection's definition (labels, fields it adds), as any packaged row. The attribute is package-only: a tenant cannot set it, and a tenant edit cannot clear it (`OWNER_IMMUTABLE`-style refusal `WRITABLE_BY_IMMUTABLE`). kn-billing sets it on `kn_billing_customers`, `kn_billing_subscriptions` and `kn_billing_stripe_events`. | yes | Slice 13 grants features from `kn_billing_subscriptions`, so a forged row would be a free plan. "Mirror of the provider" is a generic need: every module that mirrors external state has it |
| C33 | **`route.ui` in the route claim** (spec p4/06 C14; kn-jose `call` claims, kn-core module routes: security paths). Core adds `ui` to a route call's `route` claim: the tenant's shell base, `platform.ui-base-url` (else `platform.public-base-url`) joined with `/{slug}`. `kn-module`'s `RouteCall::route()` exposes it, and `kn-conformance` checks it is present on route calls.<br><br>**As built:** The claim also carries `route.settings`, the install's resolved settings (spec p4/04 C21), present when the version declares settings: a route call has no envelope, so a route had no other way to read them. Core bounds them at 8 KiB serialized, else `503 MODULE_SIGNING_UNAVAILABLE`. `kn-module` exposes `RouteCall::ui()`, `settings()` and `settings_as()`. | yes (modules) | C8 needs the origin the shell is served on, which can differ from the API's (CLAUDE.md → The stack origin), and only a signed claim cannot be chosen by the caller |
| C34 | **`moduleRoutes` in `GET /api/ui/manifest`** (kn-protocol `ui-manifest` schema). This is a list of the tenant's active installs' `required` routes whose permission the user holds. Each entry has `module`, `key`, `path` (the public path below `/{slug}/modules/{module}`), `methods`, and `answer` when present (`{kind, hosts}`). The list holds no `public` route and no route of a disabled install. It is computed from the routes core already serves (spec p4/06 C8) and the user's permissions, cached with the manifest. | yes | C20's data source. The shell already reads the manifest at boot, so no new request is made |
| C35 | **The ledger is kept, and slice 13 prunes it.** Rows of `kn_billing_stripe_events` are kept in this slice. The setting `ledger-retention-days` (C14, integer 7–3650, default 90) is declared now. Slice 13's module job deletes ledger rows older than it, with every other periodic job (X1). | yes | A bounded ledger without a job of its own in this slice. Stripe resends events for at most three days, so 90 days covers every retry and an admin's look-back |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Protocol v1: `/kelta/v1/*`, `GET /.well-known/kelta-module.json`, `/api/modules/kelta-billing/x/*`, `/api/modules/webhooks/{tenantId}/kelta-billing` | Module protocol v2 (specs p4/01–07); Guiding rule 1. Each tenant re-points its Stripe webhook during its Phase 7 move (spec p4/06 X6) | `BIL/src/lib.rs` |
| The actions `create-checkout-session`, `create-portal-session`, `list-plans`, `me`, and the routes `plans`, `me` | C2: checkout and the portal are for a member's browser; plans and subscriptions are records | `BIL/src/manifest.rs:78-83` |
| `allowedReturnOrigins`, and `successUrl`, `cancelUrl`, `returnUrl` supplied by the caller | C8: the origin comes from the signed route claim | `BIL/src/actions.rs` |
| `publishableKey` | Stored, never read | Reference credential schema `stripe.input.json`; `BIL/src/` (no read) |
| `billing_customers.email`, `billing_plans.stripeProductId` | Stored, never read | `BIL/src/store.rs` |
| Several granting subscriptions per member, resolved by "newest wins" | C6 (4): one granting subscription per member, as V178's unique index had | `BIL/src/store.rs` (`current_subscription`) |
| The UI bundle `ui-bundle.js` (`billing-plans` widget) | C16, C17: views. The bundle fetched `/api/billing_plans` with no tenant slug and looks broken | `BIL/ui/ui-bundle.js` |
| The `REFUNDED` pass status; invoice and dispute events | No code path in the reference; Stripe owns refunds and dunning (R13) | `BIL/src/webhook.rs` |
| Per-replica caches cleared by record events (`BILLING_*_CACHE_SECONDS`) | Nothing to cache in this slice: every read is a record read. Slice 13 decides caching for the entitlements port | `BIL/src/cache.rs` |
| `automatic_tax` | The archived Java spec sent it, and the Rust module (production) does not. A tenant that needs tax sets it on its Stripe prices and account. A setting is one line when a tenant asks | `ARCH/`; `BIL/src/stripe.rs` |
| Non-UUID member ids (the one-off email rewrite) | Lookups to `users` (C4); a member is a user id | `BIL/VERIFICATION.md` |

**Reference bugs fixed** (also in §3, and in the parity report):

- The lost unique constraints (C4).
- Several subscriptions per member (C6).
- The missing event ledger (C10).
- No price on a plan (C15).

## 5. Open questions

None for Craig: no product decision is open. Every call below is a design call the implementer may
revisit, with its reason.

- **D1. Records, not routes, for reads** (C2, C5, C16). The platform already authorizes, scopes,
  pages and filters records. A `me` route would re-implement owner scope in the module.
- **D2. Return URLs from the signed route claim** (C8). The reference's origin allowlist was one more
  setting to get wrong, and an empty one refused everything.
- **D3. A redirect answer checked by core** (C19), rather than letting a module answer `3xx`, or
  letting a block follow any URL. The consented host list is the control, and core is the one place
  that sees every module answer.
- **D4. One replica in Phase 4** (C22). A shared install store is a `kn-module` trait implementation
  (spec p4/10 D3). It waits for load that needs it: production has three installs.
- **D5. One granting subscription per member** (C6 (4)). Plan changes go through Stripe's portal,
  which keeps one subscription and prorates. The check is read-then-act, so a race can leave two
  granting rows. Slice 13 must use the newest by `currentPeriodEnd` and tolerate more than one, and
  the admin cancels the extra one in Stripe. A tenant that sells add-ons as separate subscriptions
  would need a plan `group`. That is one field and one check when a tenant asks.
- **D6. The ledger answers `200` on a failed apply** (C9, C10). Stripe retrying an event that cannot
  apply (an unknown member) would only repeat the failure. The admin sees it on the Events tab and
  can fix the member, then resend from Stripe's dashboard.

Hand-offs to other slices:

- **X1. Slice 13.** The following stay out of this slice, each with the seam kept:
  - **Passes:** the plan kind `pass`, the pass duration, `kn_billing_passes`, `mode=payment` checkout,
    and `checkout.session.completed` and `async_payment_succeeded` in payment mode. C11 records those
    `ignored`.
  - **Entitlements:** plan `entitlements` and the `entitlements` port (`provides`).
  - **Pass expiry:** the job type and its schedule.
  - **Quotas:** the member's entitlements, recomputed inside the webhook apply (C11) and from the
    default plan (R2); never from kn-billing's own `kn-billing.subscription-changed`, which spec p4/05
    C7 does not deliver to its publisher (spec p4/13 C10).
  - **Ledger retention:** the pruning job for `ledger-retention-days` (C35).
- **X2. Slice 15** carries kn-billing into the gate: the gate overlays, the version's registration,
  `kn-conformance` against kn-billing as a probe, and `billing.spec.ts` in `acceptance/gate/p4.yaml`.
- **X3. Phase 7** (`kn-migrate-from-kelta`) imports the reference's five collections. It maps
  `userId` and `planId` to lookups, `kind` to the picklist, `ONE_TIME` and `PASS` to slice 13's `pass`,
  and drops the dead fields. Each tenant moves its Stripe webhook endpoint to C9's URL.

## 6. Test map

### Black-box (`acceptance/modules/tests/billing.spec.ts`, `forSlice('p4/12')`)

**Setup.**

- Every case uses one kn-billing install, made in `beforeAll`:
  - the platform admin registers kn-billing's version through the fixture's proxy (C25);
  - tenant A's admin installs it from the registry and creates the credential `stripe` with a fresh
    `webhookSecret`.
- Cases create their own plans and members' rows.
- `afterAll` uninstalls the install with `removeData` and deletes the registered version.
- The file skips without `KN_BILLING_URL`, `PLATFORM_*` and the fixture's proxy (spec p4/10 C35),
  and until slices p4/01–p4/06 are built.

**How webhook events reach kn-billing.** `stripe-mock` sends none. Each case builds a Stripe event,
signs it with the credential's `webhookSecret` exactly as Stripe does, and posts it to the public
route (`support/billing.ts`).

| Rule | Case |
|---|---|
| C1, C3, C13, C18 | `the install's consent lists billing's credential, Stripe host, routes and event type` |
| C4, C13 | `the install adds the billing collections, the two permissions and the credential type` |
| C32 | `the tenant admin can edit plans but cannot write billing's mirrored collections` |
| C5 | `a portal member lists and reads only their own subscription` (needs `PORTAL_TOKEN`, a portal user of tenant A with read on `kn_billing_subscriptions`) |
| C14 | `a return path that is not a plain path is refused at the settings write` |
| C34 | `the UI manifest lists billing's member routes with their redirect hosts` (the caller without the permission is C13's custom-profile user) |
| R3, C6, C19 | `checkout for a subscription plan answers a Stripe checkout URL` |
| C6 | `checkout refuses an unknown plan, a default plan and an inactive plan` |
| C6, C11 | `checkout refuses a member who already has a granting subscription` |
| C13 | `checkout needs the member permission at the edge` (a user on a custom profile with `API_ACCESS` only, made by the case: every built-in profile holds the permission, C5) |
| C6, C18 | `checkout without the Stripe credential says billing is not configured` |
| R4, C7 | `the portal refuses a member with no Stripe customer, then answers a portal URL once the checkout completed` |
| R7, C9 | `a webhook with a valid signature is verified and recorded in the ledger` |
| R7, C9 | `a missing credential and a bad signature answer the same empty 401` |
| C23 | `a disabled install's webhook is refused at the edge and records nothing` |
| R7, C9 | `a webhook with a bad, stale or missing signature is refused with 401 and records nothing` |
| R9, C11 | `checkout.session.completed maps the member to their Stripe customer` |
| R6, R8, C11 | `subscription events create, update and cancel the member's subscription` |
| R6, C11 | `an older event and an event after cancellation change nothing` |
| R10, C10 | `a repeated event is applied once` |
| C9 | `an event for another tenant and an unknown event type are ignored` |
| C12 | `a subscription change publishes subscription-changed and starts a flow` |
| C15 | `a plan's price is read from Stripe when its price id is set` |
| C19 | `core refuses a module redirect answer to a host the route does not declare` |
| C19 | `a redirect answer on a public route or a GET route is refused at fetch` |
| C16, C20 | `(browser) the plans page lists active plans and Get this plan opens Stripe checkout` |
| C16, C20 | `(browser) the account page shows the member's subscription and Manage billing opens the portal` |
| C17 | `(browser) the setup page shows the webhook URL and the event ledger` |

The two C19 cases use a fixture module (spec p4/06's `installRoutesModule`), not kn-billing, so they
also run without `KN_BILLING_URL`.

### Internal (kn-billing)

| Rule | Test |
|---|---|
| R7, C9 | `webhook::signature::tests::valid_v1_accepted`, `::any_of_several_v1_accepted`, `::tolerance_both_sides`, `::tampered_body_refused`, `::missing_t_or_v1_refused`, `::two_t_refused`, `::compare_is_constant_time` (uses `subtle`), `::header_and_body_never_logged` |
| C9 | `webhook::tests::no_credential_and_bad_signature_answer_alike`, `::credential_unavailable_is_503`, `::not_an_event_is_400` |
| C10 | `webhook::ledger::tests::duplicate_applied_is_200_without_apply`, `::duplicate_received_is_applied_again` |
| C11 | `webhook::apply::tests::stale_event_ignored`, `::equal_created_applies`, `::terminal_status_kept`, `::plan_by_first_item_price`, `::period_end_falls_back_to_item`, `::unknown_member_failed`, `::deleted_without_row_creates_canceled` |
| C12 | `webhook::apply::tests::publishes_only_on_status_or_plan_change`, `::event_id_is_stable_per_stripe_event` |
| C6 | `routes::checkout::tests::checks_in_order`, `::service_caller_refused`, `::idempotency_key_has_install_user_and_key`, `::stripe_4xx_is_424`, `::stripe_error_text_never_returned` (request shapes against `stripe-mock`); `::timeout_and_5xx_are_503` (against a scripted stub server, since `stripe-mock` never delays or fails) |
| C9 | `webhook::tests::header_checked_before_any_credential_read`, `::secret_cache_ttl_and_refetch_limit` |
| C8, C14 | `routes::tests::return_urls_from_the_route_claim`, `::settings_paths_rejected` (`//`, `..`, scheme, host) |
| C15 | `plans::tests::minor_units_by_currency_exponent` (`JPY`, `EUR`, `KWD`), `::own_write_does_not_loop`; `::missing_price_writes_price_error`, `::inactive_price_writes_price_error` (scripted stub server: `stripe-mock` answers any price id with an active fixture) |
| C11 | `webhook::apply::tests::equal_created_refetches_the_subscription` |
| C21 | `stripe::tests::no_redirect_and_cap`, `::secret_only_to_the_api_base`, `::secret_not_cached` |
| C24 | `config::tests::insecure_http_needs_the_flag`, `::unknown_variable_refused`, `::egress_is_the_api_base_host` |
| C26 | `kn-conformance run` against kn-billing (every check `passed` but `version.ui` and `version.wasm-components`, `skipped`), in `conformance.yml` |

### Internal (other repos)

| Rule | Test |
|---|---|
| C19 | kn-sdk-rust `kn_routes::module::tests::redirect_answer_rules` (public route, non-`POST`, ports, wildcards, IP literals, more than 8 hosts); kn-core `module_routes::tests::redirect_answer_checked` (every `2xx`, host, scheme, userinfo, port, size, non-JSON), `::redirect_url_reserialized`, `::redirect_url_never_echoed`; `core_modules::plan::tests::redirect_host_widens` |
| C32 | kn-core `core_authz::tests::writable_by_module_clamps_grants_to_read` (profile grant, `MODIFY_ALL_DATA`, another module's principal), `core_metadata::tests::writable_by_is_package_only` |
| C33 | kn-core `module_routes::tests::route_claim_carries_the_ui_base` (ui-base-url set and unset); kn-sdk-rust `kn_module::routes::tests::route_ui_exposed`, `kn_conformance` check `route.ui-claim` |
| C34 | kn-core `ui_manifest::tests::module_routes_by_permission` (no public route, no disabled install) |
| C20 | kn-sdk-web `module-route-button.test.ts` (`posts_jsonapi_with_idempotency_key`, `navigates_only_to_declared_https_hosts`, `hidden_without_route_or_permission`, `disabled_while_in_flight`) |
| C25 | kn-dev `kn/tests/compose.rs › only_the_p4_test_overlays_run_stripe_mock_and_insecure_http` |
| C26 | kn-sdk-rust `kn_conformance::fixtures::tests::stripe_v1_signs_as_stripe` |

## 7. Contracts touched

- kn-protocol:
  - `schemas/module/module-routes.v1.schema.json`: the `answer` member (C19).
  - `schemas/modules/conformance-fixtures.v1.schema.json`: `sign.scheme` gains `stripe-v1` (C26).
  - kn-core's generated `components.json` entry for `kn.module-route-button` (C20), landed in
    kn-protocol first.
  - The error codes `MODULE_ANSWER_REFUSED` (core) and kn-billing's `BILLING_*` (module documentation
    only: they are a module's answers, not the platform's catalog).
  - `schemas/ui/ui-manifest` schema: `moduleRoutes` (C34).
  - The module call claims: `route.ui` (C33), in `module/openapi.yaml` and the claims schema.
  - The `collections` schema: `writableBy` (C32), and the error code `WRITABLE_BY_IMMUTABLE`.
- No new route under `/api/**`. `GET /api/ui/manifest` gains a member.

## 8. Docs to update

- **kn-billing:** `CLAUDE.md`, `.claude/docs/stripe.md` (events, the ledger, `stripe-mock`, signing a
  test event), `README.md` (the tenant admin's setup: credential, webhook URL, plans).
- **kn-dev:**
  - CLAUDE.md rule 10 (C30), → Phase 4 test stacks (C25), → `distribution.yaml` (kn-billing,
    `stripe-mock`);
  - `acceptance/modules/README.md` (`KN_BILLING_URL`, the billing cases);
  - `inventory/features.yaml`: `billing.plans-checkout` and `billing.stripe-webhook` move to
    `complete` when built;
  - `specs/p4/README.md` row 12 and this status line.
- **kn-sdk-rust:** `crates/kn-routes/` docs (the `answer` member), and `crates/kn-conformance/README.md`
  (`stripe-v1`).
- **kn-core:** `docs/` module routes (C19, the redirect answer, and C33, `route.ui`), authz
  (`writableBy: module`, C32) and the UI manifest (`moduleRoutes`, C34).
- **kn-protocol:** the `collections` schema (`writableBy`), the route claim (`route.ui`) and the
  `ui-manifest` schema (`moduleRoutes`).
- **kn-sdk-web:** the block's README entry.

## 9. Review

Amended after merge by spec p4/13's PR: C12 and X1 no longer have kn-billing subscribe to its own `kn-billing.subscription-changed`, which spec p4/05 C7 never delivers to its publisher; entitlements are recomputed inside the webhook apply (spec p4/13 C10).

The reviewer bot reviewed this spec on kelta-io/kn-dev#545 (1 blocker, 7 major, 11 minor). Every
finding is taken.

| # | Finding | Resolution |
|---|---|---|
| 1 | blocker: a module `5xx` becomes `502 MODULE_ERROR`, so `BILLING_PROVIDER_*` never reaches the caller | Every code a caller must see is a `4xx` (`424 BILLING_PROVIDER_ERROR`, `422 BILLING_NOT_CONFIGURED`). Transient failures are a module `503`, shown as the block's generic error (C6, C7, C9) |
| 2 | major: the webhook reads the credential before any signature check | C9 (1) checks the header and the tolerance first; C9 (2) caches the webhook secret per install (60 s, refetch at most once per 10 s) |
| 3 | major: "cannot learn which tenants use billing" cannot hold; `409 MODULE_NOT_ACTIVE` unmapped | The claim is gone. C9 says who can tell what apart, and maps `409 MODULE_NOT_ACTIVE` to `401`. Case `a missing credential and a bad signature answer the same empty 401` |
| 4 | major: `moduleRoutes` in `GET /api/ui/manifest` is undefined | C34 defines it, §7 lists the schema change, and a case checks it |
| 5 | major: the return origin from `route.url` is the API origin, not the shell's | C33 adds `route.ui` to the signed route claim; C8 uses it |
| 6 | major: "written only by the principal" has no enforcement; who grants read on plans | C32 adds `writableBy: module`; C5 names the grants. Case `the tenant admin can edit plans but cannot write billing's mirrored collections` |
| 7 | major: owner scope is untested, and internal members see every subscription | C5 and C16 add the fixed filter `user eq {$user: id}`; case `a portal member lists and reads only their own subscription` |
| 8 | major: rule 10 leaves out `routes/`, `config.rs` and the block's host check | C30 and the status line list them |
| 9 | minor: C19 checks only `200`; the URL is not re-serialized | C19 checks every `2xx` and core re-serializes the URL |
| 10 | minor: "not the platform's own host" cannot be checked in `module::check` | Dropped; the declared hosts are the check (C19) |
| 11 | minor: the idempotency key lacks the user | C6's key holds the install, the user and the call's key |
| 12 | minor: C6 (4) is read-then-act; equal `created` timestamps are ambiguous | C6 notes the race and D5 its cost; C11 refetches the subscription on an equal timestamp |
| 13 | minor: the path settings have no runnable pattern; the refusal is untested | C8 gives the regex, C14 puts it in the schema; case `a return path that is not a plain path is refused at the settings write` |
| 14 | minor: `stripe-mock` cannot time out, `404` or answer an inactive price | §6 runs those internal tests against a scripted stub server; `stripe-mock` checks request shapes only |
| 15 | minor: C12 omits `event-types` members; no error messages for C20 | C12 lists every member; C16 adds `module.kn-billing.error.*` |
| 16 | minor: a title does not match its assertion; no disabled-install or no-credential case | Renamed to `a webhook with a valid signature is verified and recorded in the ledger`; two cases added |
| 17 | minor: the browser cases subscribe the API admin but sign in as `UI_USERNAME` | They skip unless `UI_USERNAME` is the `API_TOKEN` user (`uiUserMismatch`) |
| 18 | minor: the `KN_BILLING_IMAGE` source before the first release is ambiguous | C25 names the local build before the first release and the tag after |
| 19 | minor: the ledger has no retention | C14 `ledgerRetentionDays`, C35, X1: slice 13's job prunes |

## 10. As built

What the build changed or left, each with its reason (2026-11-13). The rules above carry an "As
built" note where their text changed.

Not verified:

- **No black-box case has run.** `billing.spec.ts` typechecks and lists its 28 cases. Nothing has
  gone through a real edge, a running module or a browser; the redirect answer, `route.ui`,
  `route.settings` and `moduleRoutes` have each repo's own tests only.
- **Stripe itself was never called**, as planned (`stripe-mock` and a scripted stub). The TLS path
  to `api.stripe.com` (rustls, the webpki roots) is untested.
- **The portal's `200` is proven only in kn-billing**
  (`routes::portal::tests::portal_session_answers_a_billing_stripe_com_redirect`): `stripe-mock`
  answers a portal session with a URL on a `stripe.me` host, so the stack's portal case asserts
  `404 BILLING_NO_CUSTOMER` and then core's `502 MODULE_ANSWER_REFUSED`, and the account page's
  browser case the button's error.
- **`conformance / Quality Gate` is red in kn-billing's CI.** The repo's pull of
  `ghcr.io/kelta-io/kn-conformance` is denied: the package must grant `kelta-io/kn-billing` Actions
  read access, in the GitHub UI. The same kit checks pass in process in `ci / Rust`
  (`tests/conformance.rs`; `version.ui`, `version.wasm-components`, `route.sse-stream` and
  `route.ws-handshake` skipped). Until then the check is not required (C27).
- **kn-core's real checks, once.** kn-billing `69b7460` (the `v0.1.0` commit) went through kn-core's
  fetch, plan, view check and apply in an uncommitted test: registration `201`; plan `200` with no
  blocker and the warnings `CREDENTIAL_UNBOUND` and `CREDENTIAL_MISSING`; apply `201`. Module calls
  were not exercised there.

Found by the build:

- **The first install is destructive, by spec p2/31 R18 and R21.** A new collection with
  `ownerScope: PORTAL` or `writableBy: module` is an access step, and every access step is
  destructive, by create as by update. The install sends `allowDestructive: true` (the consent
  dialog's checkbox, spec p4/09 C10), else `409 DESTRUCTIVE_NOT_ALLOWED` with the `collections`
  steps; on a PAT, spec p2/31 R32 applies. `writableBy` declares `x-kn-access`, since it changes who
  may write.
- **A route call carried no settings** (C8, C9, C14 read them). The claim's `route.settings` is the
  fix (C33). Without the member kn-billing uses its defaults and warns once per install.
- **Setting keys are kebab-case** (C14), **message keys hold no underscore** (C16), and **a field
  cannot be named `type` or `createdAt`** (C4): the platform's own checks, which the package now
  tests for (`tests/view_catalog.rs`, `tests/package_schemas.rs`, `src/tests.rs`).
- **A setup route lists only core setup-grade permissions** (C13, C17).
- **kn-core refused a package collection whose owner field is a field of the same package**
  (`INVALID_OWNER_FIELD`: the collection row is written before its field). Fixed in kn-core's PR:
  inside an apply the owner field may arrive later, and a field that never arrives leaves the
  collection closed (spec p2/25 C17).
- **`moduleRoutes`** (C34) is computed with each manifest read, under the manifest's version stamp,
  not cached apart.
- **A re-applied `received` ledger event** (C10) publishes `kn-billing.subscription-changed` again
  with the same event id and null `previous*`; the event id dedupes it (C12).
- **Plan price sync** (C15) writes `priceError: BILLING_NOT_CONFIGURED` without a credential and
  `BILLING_PROVIDER_ERROR` on a Stripe refusal other than `404`.
- **`conformance.yml`** pushes a `:conformance-<sha>` image per run, since CI jobs share no Docker
  daemon. Nothing removes those tags yet.

Changed after the build:

- **The package grants `KN_BILLING__MEMBER` to the built-in profiles** (C5, amended 2026-11-23 by
  Craig after Phase 5 gate diagnostic 3: the gate's buyer, tenant A's System Administrator, could
  not hold the permission, and 31 cases per topology failed). kn-billing `v0.3.0` (manifest
  version `0.3.0`) adds `records/profile-system-permissions.json`. The black-box cases that need
  a caller without the permission make a custom-profile user (`support/billing.ts`
  `nonMember`), since the gate's member is on Standard User.

Still to do, by others:

- **The release owner:** a kn-core release with kelta-io/kn-core#248; the kn-identity and kn-notify
  pins to kn-sdk-rust `v0.37.0` (one SDK version across the graph); the `kn` pin;
  `distribution.py pin` with kn-shell `v0.12.1` and the service `kn-billing` (it reads the repo
  through `KN_BILLING_DEPLOY_KEY`).
- **Slice 15:** kn-billing in the gate overlays by `KN_BILLING_IMAGE`, its version's registration in
  `fixtures.sh`, `billing.spec.ts` in `acceptance/gate/p4.yaml`, `kn-conformance` as a probe, and
  the gate's read access to the `kn-billing` package.
- **Craig:** the `kn-conformance` package's Actions access for `kelta-io/kn-billing`; then
  `conformance / Quality Gate` joins kn-billing's branch protection.
