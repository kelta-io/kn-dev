# P4.13 — kn-billing entitlements and passes

> **Status:** 🟡 Spec reviewed (Craig, 2026-11-11: "Auto-approve everything"; drafted 2026-11-13).
> **Security paths it plans** (CLAUDE.md rule 10; the reviewer bot reviews this spec, §9):
>
> - kn-core `crates/core-authz/`: `writableBy: modules` (C2) and the one-writer rule (C3);
> - kn-core `crates/core-modules/`: the port broker's provider lookup (C8);
> - kn-billing `crates/kn-billing/src/webhook/`: the pass grant (C16).
>
> The code PRs merge on green under rule 10's Phase 4 exception, and each PR body names the security
> paths it touches.
>
> **Repos:** kn-core (the two collections, the quota stage, the broker), kn-protocol (schemas, the
> port contract), kn-billing (passes, entitlements, the port, the job), kn-dev (`acceptance/modules/`).
> **Extractor session:** the p4/13 extractor session, 2026-11-13. **Implementer session:** none yet.
> **Reference:** `kelta-io/kelta` at `4d681b2a7`. Trust the code at that SHA over any doc. It shows the
> jobs, not the shapes: Java compatibility is dropped (Craig, 2026-11-02).

Reference paths are relative to the `kelta-io/kelta` checkout:

- `BIL/` = `kelta-modules/billing/`, the Rust module on protocol v1 that every billing tenant has used
  since 2026-10-31.
- `W/` = `kelta-worker/src/main/java/io/kelta/worker/`.
- `ARCH/` = `.claude/docs/specs/_archive/consumer-alerting/1-portal-billing.md`.

"Spec p4/12" is [`12-billing.md`](12-billing.md); its terms (member, plan, mirror, ledger, granting
status) are used as defined there. "Spec p2/06" is [`../p2/06-quotas-tiers.md`](../p2/06-quotas-tiers.md).

## 1. Scope

Inventory row: `billing.entitlements-passes`.

A tenant sells plans to its members (spec p4/12). A plan also says what its buyer gets: features on or
off, caps on how many records of a kind the member may own, lists of allowed options. A member can
also buy a **pass**: a one-time payment for a plan that lasts a fixed number of days and stacks on
top of whatever the member already has. Today the billing module computes a member's entitlements on
request, and a wildcard before-create hook calls it on every create in the tenant to enforce per-member
caps. That hook fails open, races, needs `VIEW_ALL_DATA` and puts a remote call inside every write.

This slice does the same jobs with no hook:

- **Entitlements are data.** kn-billing computes each member's entitlements when something changes
  (a subscription event, a pass, a plan edit, a pass expiring) and writes them to a core collection,
  `user-entitlements` (C1).
- **Plan limits are spec p2/06 quotas.** A tenant admin defines **member quotas** (`member-quotas`,
  C5): spec p2/06 `count` quotas counted per owner, whose limit for each owner is read from that
  owner's entitlements, inside the create's own transaction, under spec p2/06's lock (C6). Nothing
  remote runs on a write.
- **Passes** are a plan kind sold through Stripe's payment mode, granted by the webhook, expired by a
  module schedule (C14–C17).
- **The `entitlements` port** (`kn-billing.entitlements`, `provides`) answers a member's live
  entitlements to any module that requires it (C18).

README design call 6 says billing "sets the tenant's limits when a subscription changes". The job
today is per member, not per tenant: a member's plan caps that member's records (`BIL/src/quota.rs`).
This spec keeps that job. The limits are spec p2/06 quotas, and billing sets them for each member
(D1).

**Gate suites:** this slice moves none of the earlier ones. Its black-box cases are in
`acceptance/modules/tests/entitlements.spec.ts` (`forSlice('p4/13')`), which `acceptance/gate/p4.yaml`'s
`kn-modules` entry runs. The core cases need slices p4/01–p4/05 and this slice's core half. The
kn-billing cases also need kn-billing beside the stack (spec p4/12 C25).

### Terms

| Term | Meaning |
|---|---|
| entitlement key | A name a plan gives a value to, e.g. `projects` or `exports.pdf` (C4). |
| entitlements | One member's resolved map of keys to values (C4). |
| entitlement row | A `user-entitlements` record: one member's entitlements, or the tenant's default (C1). |
| default row | The entitlement row with no `user`: what a member without a row of their own gets (C12). |
| member quota | A `member-quotas` record: a spec p2/06 `count` quota whose limit is per owner and comes from the owner's entitlements (C5). |
| owner | The user a counted row belongs to: the collection's `ownerField`, else `createdBy` (spec p2/25). |
| pass | A `kn_billing_passes` record: a plan granted for a time by a one-time payment (C14). |
| live pass | A pass with `status: active` whose `expiresAt` is empty or later than now. |
| writer | The one install allowed to write a tenant's `user-entitlements` (C3). |

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A plan carries an entitlement map the tenant writes. Values are booleans (a feature on or off), numbers (a cap) or lists (allowed options). The platform does not interpret the keys. | `BIL/src/manifest.rs` (`billing_plans.entitlements`); V178 comment; `ARCH/` → Entitlements |
| R2 | A member's base entitlements are their granting subscription's plan (`active`, `trialing`, `past_due`), else the tenant's default plan (first active `default` plan by `sortOrder`, then `code`). | `BIL/src/entitlements.rs` (`resolve`) |
| R3 | With several granting subscriptions, the newest by `currentPeriodEnd` (then `createdAt`) is the base. | `BIL/src/entitlements.rs`; `BIL/src/store.rs` (`current_subscription`) |
| R4 | Every live pass's plan merges on top of the base: numbers add, booleans OR, lists union. A pass never takes away what the base grants. | `BIL/src/entitlements.rs:86` (`merge_into`) |
| R5 | A pass is a one-time purchase of a pass plan, paid on Stripe Checkout in payment mode. | `BIL/src/actions.rs:115-139` |
| R6 | A pass is granted on `checkout.session.completed` or `checkout.session.async_payment_succeeded` when `payment_status` is `paid` or `no_payment_required`. `async_payment_failed` grants nothing. One checkout grants at most one pass. | `BIL/src/webhook.rs:125-175` |
| R7 | A pass lasts the plan's `passDurationDays`. A plan without one grants a pass with no end. | `BIL/src/webhook.rs` |
| R8 | An expired pass grants nothing. An hourly module schedule marks due passes expired. | `BIL/src/entitlements.rs` (`live_passes`); `BIL/src/manifest.rs` (`expire-passes`) |
| R9 | A rule caps how many rows of one collection a member owns, by one entitlement key, with an optional filter on which rows count. It can hold for portal members only or for everyone. A number caps the count, `false` refuses every create, and a refusal shows the rule's message. | `BIL/src/quota.rs` |
| R10 | Lowering a cap or losing a plan removes nothing. Only the next create is refused. | `BIL/src/quota.rs` (create only) |
| R11 | Other services ask for a member's entitlements: their plan code, subscription status and values. A provider that cannot answer is "unavailable", and the caller decides what that means. | `W/service/entitlement/RemoteEntitlementProvider.java`; spec p4/07 R3 |
| R12 | A member can read their own entitlements. | `BIL/src/lib.rs` route `me` |

## 3. Deliberate changes

### Core: entitlements as data

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **`user-entitlements`**, a core-package collection (`kind: data`, tenancy `tenant`, `systemCollection: true`, route `/api/user-entitlements`). Fields: `user` (lookup to `users`, optional; owner field, `ownerScope: PORTAL`), `values` (`json` with C4's schema, required), `planCode` (text ≤ 64), `source` (picklist `subscription` \| `pass` \| `default`), `subscriptionStatus` (text ≤ 32), `validUntil` (datetime), `provider` (text, the writer's module id, set by core, read-only), `computedAt` (datetime, required). A unique index on `(tenant_id, coalesce(user, nil UUID))` holds one row per member and at most one default row. An admin reads it with an object grant; a portal member with read on it reads only their own row (spec p2/25 R3). | yes | R12 without a `me` route. The quota stage (C6) reads it in the create's own transaction, so it must be local data, not a remote answer. It is per-member data that changes on every purchase, so it is not a setting: a setting change broadcasts to every replica's cache (rule 3), and a tenant can have thousands of members |
| C2 | **`writableBy: modules`** (kn-core `core-metadata` and `crates/core-authz/`, a security path). Spec p4/12 C32's attribute gains a second value for core-package collections: only install principals (`SERVICE` users of installs) may create, edit or delete the records, and only under the object grants their consent holds. For every other caller the Cedar compile clamps the grant to `read`, whatever a profile or `MODIFY_ALL_DATA` holds, so their write answers `403 FORBIDDEN`. `Actor::Platform` (migrate, the Phase 7 converter) is not clamped. Like `module`, it is package-only (`WRITABLE_BY_IMMUTABLE`). `user-entitlements` sets it. | yes | A tenant admin could otherwise give a member any cap by hand, and the writer would silently overwrite it at the next recompute. Today the reference has no manual grant either (§4) |
| C3 | **One writer per tenant** (`crates/core-authz/` and the `permissions` contributor of spec p4/03). An install's consent may hold `create`, `edit` or `delete` on `user-entitlements` only when no other enabled install of the tenant does. Otherwise the plan shows the blocker `ENTITLEMENTS_WRITER_CONFLICT` at `/permissions/objects/<n>`, with `meta.writer` (the other install's module id). Enable reruns the check. Core stamps `provider` with the writing principal's module id on every write, and a principal may edit or delete only rows whose `provider` is its own module (`403 FORBIDDEN`). The writer's uninstall apply deletes the rows it wrote, in the apply's transaction, and the uninstall plan counts them under `destructive`. Disable keeps them: a disabled writer's caps still hold (fail closed). | yes | Two writers would overwrite each other's rows for the same member. Leftover rows from an uninstalled writer would keep granting a plan nobody bills any more |
| C4 | **Entitlement values: one schema, one meaning** (kn-protocol `schemas/entitlements/values.v1.schema.json`, the `json` field's schema, spec p2/05). An object of at most 200 keys, serialized at most 16 KiB. Each key matches `^[a-z][a-z0-9-]{0,62}(\.[a-z][a-z0-9-]{0,62}){0,3}$`. Each value is `true`, `false`, an integer 0–1000000000, `null`, or an array of at most 100 distinct strings of 1–200 characters. What a value means to a cap: `false` is 0, `true` and `null` are no limit, an integer is that limit, and an array is no cap (it is a list, not a count). An **absent** key has no value, and the reader's own declared default applies (C5 `default`). There is no "empty means everything" rule. | yes | The reference used negative numbers for "unlimited", and gave an empty answer three different meanings in three callers (§4). A JSON `null` already says "no limit" (spec p2/06 C2) |

### Core: member quotas

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C5 | **`member-quotas`**, a core-package config collection (`kind: config`, tenancy `tenant`, route `/api/member-quotas`; read `VIEW_SETUP`, write `CUSTOMIZE_APPLICATION`; it gets the generated admin editor of spec p2/19). Fields: `name` (required, unique, `^[a-z][a-z0-9-]{0,62}$`); `label` (required, ≤ 200); `collection` (required, a collection name); `entitlement` (required, an entitlement key, C4's pattern); `where` (optional, spec p2/06's `where` object); `appliesTo` (array of `PORTAL` and `INTERNAL`, non-empty, default `["PORTAL"]`); `default` (required: an integer 0–1000000000 or `null`, the limit for an owner whose entitlements have no value for the key); `message` (optional, ≤ 500, the refusal's `detail`); `active` (default true).<br><br>**Write checks**, each `422` at its pointer:<br>- `collection` names a tenant data collection that is not a system collection and has no `writableBy`, else `MEMBER_QUOTA_COLLECTION_INVALID`;<br>- `where` passes spec p2/06's definition check 7 for `where`, else `MEMBER_QUOTA_WHERE_INVALID`;<br>- at most `quotas.member.max-per-collection` (C20) active member quotas name one collection, else `MEMBER_QUOTA_LIMIT`.<br><br>A write enqueues `kn.config.member-quotas.changed`. Core's map collection → member quotas changes only in that `ConfigChanged` handler (rule 3), as spec p2/06's map of quotas does. A collection that is deleted turns its member quotas inactive. | yes | R9 as data the tenant edits, replacing `billing_entitlement_rules`. It sits beside spec p2/06's quotas, not in the module, because the platform enforces it |
| C6 | **Enforcement: spec p2/06's stage 8b counts member quotas too.** For a create, and for an update or restore, of a row of a collection with active member quotas, for each one:<br><br>1. **The owner.** Take the row's owner (its `ownerField` value, else `createdBy`; on a create, the value stages 5b and 9 will stamp: the actor). No owner, or an owner whose `userType` is not in `appliesTo` (a `SERVICE` user never is), skips the quota.<br>2. **Skip what adds nothing.** Skip when the new row does not match `where`. On an update, also skip when the stored row already matched `where` with the same owner. A change of owner, or a row that starts matching, is checked as a create (spec p2/06 C4).<br>3. **Lock** (tenant, member quota `name`, owner) with spec p2/06's transaction-scoped advisory lock.<br>4. **The limit.** Read the owner's entitlement row, else the default row, in the same transaction, as core (never through the caller's grants). Take its `values[entitlement]` and apply C4's meaning. With no row or no value, the limit is the quota's `default`.<br>5. **Count** the other rows of the collection matching `where` with the same owner. When the count is at or over the limit, refuse.<br><br>The refusal is spec p2/06's: `409 QUOTA_EXCEEDED`, title `Quota exceeded`, with these `meta` members: `quota` (the member quota's `name`), `kind: "member"`, `entitlement`, `limit`, `used` and `owner`. The `detail` is the quota's `message`, else `Quota '<label>' allows <limit>; <used> in use`. `Actor::Platform` skips the stage. Deletes and writes that remove a row from the count are never checked. A failing read or count fails the write (spec p2/06 C11). | yes | R9 and R10 inside the write's transaction. Today's hook ran beside it, so N concurrent creates could pass a cap of N−1. It failed open and allowed the write whenever billing was slow |
| C7 | **Nothing remote on the write path.** No module hook, no port call and no cache are involved in C6: one indexed read of `user-entitlements` and one count, both in the write's `TenantTx`. A change to a member's row holds for the next write on every replica, with no broadcast. kn-billing declares no hook and no `VIEW_ALL_DATA`. | no | README design call 6 |

### Core: the port broker

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C8 | **A provider is found by where its version came from, not by its id's prefix** (spec p4/07 C3 and C10, amended; `crates/core-modules/`, a security path). Spec p4/07 treats a port whose namespace starts `kn-` as a distribution module's, and looks only at the distribution version. kn-billing is a `kn-` id that the operator registers and a tenant installs (spec p4/01 C7), so its port would never resolve. The rule becomes: when the namespace's module has a non-withdrawn **distribution** (seed) version, only that version serves the port, never an install. Otherwise, only the tenant's install of that module whose installed version provides the port serves it. A tenant still cannot provide a `kn-` port: a tenant fetch may use neither a `kn-` id nor an id the registry holds (spec p4/01 C7). | yes | Without it, `kn-billing.entitlements` answers `503 PORT_PROVIDER_UNAVAILABLE` (`no-provider`) everywhere. The protection p4/07 wanted (no tenant module provides `kn-notify.send`) comes from who may use an id, not from the prefix |
| C9 | **No platform caller of ports in this slice** (spec p4/07 X3, closed). X3 planned a `platform` caller kind, an `onBehalfOf` user and a data-chosen provider, so that core could ask billing for entitlements. With C6, core never asks: it reads `user-entitlements`. Today's other in-platform callers are alerting and watches, which are Phase 6's `kn-alerting` module. That module requires `kn-billing.entitlements` with consent like any module (C18), so it needs no platform caller either. | no | The simplest design that does the job. A platform caller is one slice when core itself first needs a port |

### kn-billing: computing entitlements

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C10 | **`recompute(member)`, run where things change.** One function (`crates/kn-billing/src/entitlements.rs`) reads the member's subscriptions and passes as the principal and writes their entitlement row (C11 says how). kn-billing calls it:<br>- **in the webhook apply** (spec p4/12 C11), after a subscription row's write that changed `status` or `plan`, and after a pass grant (C16), before the ledger row turns `applied` and the webhook answers `200`;<br>- from the maintenance job (C17).<br><br>A failed recompute leaves the ledger row `received` and answers a module `503`, so Stripe retries and the re-apply converges (spec p4/12 C10). kn-billing never recomputes on its own `kn-billing.subscription-changed` events: spec p4/05 C7 never delivers a module's own published events back to it. This amends spec p4/12 C12 and X1. | yes | R2–R4 at the moment the member's state changes, in the handler that changed it. A self-subscription would never fire (spec p4/05 C7) |
| C11 | **What `recompute` writes.**<br>1. **The base:** the newest granting subscription by `currentPeriodEnd`, then `createdAt` (R3; spec p4/12 D5 allows more than one), whose `plan` is set. Its plan's `entitlements` become the base, with `source: subscription`, `planCode` and `subscriptionStatus` from it. With none, the base is empty and `source` is `pass` when a live pass exists.<br>2. **The passes:** each live pass, in `startsAt` order, merges its plan's `entitlements` into the result. For each key: integer plus integer adds (capped at 1000000000); `null` with an integer is `null`; boolean OR boolean; arrays union, deduplicated in first-seen order, capped at 100; any other pair takes the pass's value.<br>3. **`validUntil`** is the earliest `expiresAt` among the live passes, else empty. `computedAt` is now.<br>4. **Write.** The row is upserted by `user`. A member with no granting subscription and no live pass has their row deleted, so the default row applies (C12).<br><br>The default plan is never merged into a member's own row: a row replaces the default row whole. So the base of a member with a subscription is that plan alone, as today (R2). | yes | R2–R4. Deleting the row of a member with nothing keeps one source for "free": the default row |
| C12 | **The default row.** `recompute_default()` writes the row with no `user` from the tenant's default plan (R2: the first active `default` plan by `sortOrder`, then `code`), with `source: default` and that `planCode`. With no active default plan it deletes the default row. It runs in the `plans` delivery (spec p4/12 C15) when a `default` plan is created, deleted or changes `kind`, `active`, `sortOrder`, `code` or `entitlements`, and in every maintenance run. | yes | R2. A free tier is one row, not one per member |
| C13 | **Plans gain three fields and a kind.** `kn_billing_plans`:<br>- `kind` gains `pass`;<br>- `entitlements` (`json`, C4's schema, default `{}`);<br>- `passDurationDays` (integer 1–3650, optional; read on `pass` plans only; empty means a pass with no end, R7);<br>- `entitlementsChangedAt` (datetime, written by kn-billing).<br><br>When a `plans` delivery's `changedFields` include `entitlements`, `kind` or `active`, kn-billing writes `entitlementsChangedAt: now` on that plan. Spec p4/05 C7 keeps that write from being delivered back, and spec p4/12 C15's "only price fields" acknowledgement extends to it. The maintenance job then recomputes the plan's members (C17). | yes | R1, R5, R7. A plan edit can reach thousands of members, more than one 10-second delivery may do |

### kn-billing: passes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C14 | **`kn_billing_passes`**, a package collection (`kind: data`, `writableBy: module`, spec p4/12 C32). Fields: `user` (lookup to `users`, required; owner field, `ownerScope: PORTAL`), `plan` (lookup to `kn_billing_plans`, required), `stripeCheckoutSessionId` (text, required, unique), `stripePaymentIntentId` (text), `status` (picklist `active` \| `expired`, required), `startsAt` (datetime, required), `expiresAt` (datetime). The consent's object grants gain `read`, `create` and `edit` on it. | yes | R5–R8 as records members read with an object grant, like spec p4/12's subscriptions |
| C15 | **Checkout of a pass plan** (spec p4/12 C6, amended). Check (3) accepts `kind: pass` beside `subscription`. Check (4), one granting subscription per member, applies to subscription plans only: a member may buy any number of passes, with or without a subscription (R4). The Stripe call for a pass plan uses `mode=payment` with `customer_creation=always` when the member has no customer yet, so the portal works later. The metadata (`knTenantId`, `knUserId`, `knPlanCode`) is repeated under `payment_intent_data[metadata]` instead of `subscription_data[metadata]`. The idempotency key, the answer and the errors are spec p4/12 C6's. | yes | R5 |
| C16 | **The pass grant** (the webhook apply, spec p4/12 C11 amended; `crates/kn-billing/src/webhook/`, a security path).<br><br>`checkout.session.completed` with `mode: payment`, and `checkout.session.async_payment_succeeded`, when `payment_status` is `paid` or `no_payment_required`:<br>1. Find the member (spec p4/12 R9's order) and the plan by `metadata.knPlanCode`. An unknown member records `failed` with reason `unknown-member`; an unknown plan, or one that is not of kind `pass`, records `failed` with `not-a-pass`.<br>2. Upsert the customer mapping when the session has a `customer`.<br>3. Upsert the pass by `stripeCheckoutSessionId`, setting `stripePaymentIntentId`, `startsAt` from the session's `created`, and `expiresAt` = `startsAt` + `passDurationDays` (none: empty). `status` is `expired` when `expiresAt` is already past, else `active`. A repeated or second event for one session changes nothing on an existing pass (R6).<br>4. `recompute(member)` (C10).<br><br>`checkout.session.completed` in payment mode with any other `payment_status` records `ignored` with reason `unpaid` (the async event decides later). `checkout.session.async_payment_failed` records `ignored` with `payment-failed`. | yes | R6, R7. Measuring the pass from the purchase, not from the webhook's arrival, keeps a late or retried event from lengthening it |
| C17 | **The maintenance job** `kn-billing.maintenance` (spec p4/04 C15–C17): a manifest `jobs[]` entry (`runtime: http`, `timeoutMs: 120000`), a `job-types` row (`runsAs: system`, `timeoutSeconds: 120`, `parametersSchema` `{maxMembers: integer 1–5000, default 500}`, `outputSchema` of the counts below, `retry` spec p3/01's default), and a packaged `scheduled-jobs` row `kn-billing-maintenance` with `cron: "*/5 * * * *"`, time zone UTC, `active: true`. The tenant may change or stop it (spec p4/04 C16). Each run does, in order, at most `maxMembers` recomputes in all:<br>1. Passes with `status: active` and `expiresAt` ≤ now become `expired`, and their members are recomputed.<br>2. Rows with `validUntil` ≤ now are recomputed: this catches what step 1 missed.<br>3. Members of plans whose `entitlementsChangedAt` is later than the member row's `computedAt` (granting subscriptions and live passes of that plan) are recomputed.<br>4. `recompute_default()`.<br>5. Ledger rows older than `ledgerRetentionDays` (spec p4/12 C14, C35) are deleted, at most 5000 per run.<br><br>The output is `{expired, recomputed, pruned, more}`, where `more` is true when a step stopped at its bound. The run id is the call's `Idempotency-Key` (spec p4/04 C17), and every step is idempotent. | yes | R8 and spec p4/12 X1, on spec p3/01's job queue with no module scheduler (README design call 5). Every five minutes rather than hourly, because the quota stage now reads the stored row (D2) |

### kn-billing: the port, the manifest and the pages

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C18 | **The port `kn-billing.entitlements` v1** (kn-protocol `schemas/ports/kn-billing.entitlements.v1.schema.json`, beside `kn-notify.send`'s; spec p4/07 C1). The manifest's `provides: [{port: "kn-billing.entitlements", version: 1, description: "A member's plan, passes and entitlement values", operations: [{op: "resolve", timeoutMs: 5000}]}]`. Input `{user}` (a UUID; closed). Output `{user, source, planCode, subscriptionStatus, values, passes: [{plan, expiresAt}], validUntil}`, where `source` is `subscription`, `pass`, `default` or `none`, and `plan` is a code. It is computed live by C11's steps 1–3 from the records, with the default plan's values when C11 would delete the row, and writes nothing, so a pass expires exactly at its `expiresAt` here. A user who is not one of the tenant's answers `{error: {name: "Billing.UnknownUser"}}`. An unavailable provider is the broker's `503 PORT_PROVIDER_UNAVAILABLE`, and the requirer decides (R11). | yes (module authors) | R11. The contract is in kn-protocol because another platform repo (Phase 6's `kn-alerting`) will require it (rule 9) |
| C19 | **The manifest and the upgrade.** kn-billing's version for this slice is a minor release of spec p4/12's (C22 there). Its manifest adds:<br>- `provides` (C18);<br>- `jobs` (C17);<br>- object grants `read`, `create`, `edit` and `delete` on `user-entitlements`, and `read`, `create` and `edit` on `kn_billing_passes`;<br>- the package's `kn_billing_passes` collection, the plan fields (C13), the job type and the schedule row.<br><br>An install of spec p4/12's version upgrades with a widening consent (spec p4/03 C25), which lists the port, the job and the new grants. The apply hook of the first run is the job's: after the upgrade, the next maintenance run writes the default row and recomputes every member with a granting subscription (step 3, since their rows are missing). `permissions.system` stays empty. | yes (consent) | Spec p4/03: consent lists what the module may do, and an upgrade that widens asks again |
| C20 | **Settings.** Core's package: `quotas.member.max-per-collection` (platform scope, guard setting, integer 1–100, default 20). kn-billing's `module-settings.json` gains nothing: the job's cadence is its schedule row and its batch size a job parameter, both tenant data. | yes (operators) | Rule 1 |
| C21 | **The pages** (spec p4/12 C16, C17, amended):<br>- `kn-billing.plans` lists `kind in [subscription, pass]`, with a `passDurationDays` column;<br>- `kn-billing.plan` labels its button "Buy pass" for a pass plan (a `visibleWhen` on `kind`);<br>- `kn-billing.account` adds a `kn.record-list` of the member's `kn_billing_passes` (`user eq {$user: id}`, columns `plan`, `status`, `expiresAt`) and a `kn.record-detail` of their `user-entitlements` row;<br>- the setup page gains a **Passes** tab (read-only) and a card linking core's member quotas editor.<br><br>Every new label is a `module.kn-billing.*` message. | yes | R12, and the admin's view of passes |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| The `*` before-create hook (`failurePolicy: ignore`, order −90, 2 s) | C6: spec p2/06's stage, in the write's transaction (README design call 6) | `BIL/src/quota.rs`; `BIL/src/manifest.rs` |
| `billing_entitlement_rules` | C5's `member-quotas`, which core enforces. `countFilter` becomes spec p2/06's `where`, and `limitKey` becomes `entitlement` | `BIL/src/manifest.rs` |
| `VIEW_ALL_DATA` for counting | Core counts (C6) | `BIL/src/manifest.rs` |
| The `resolve-entitlements` action and the `me` route | Records (C1, C21) and the port (C18). A flow reads a `user-entitlements` record with a record step | `BIL/src/manifest.rs:78-83`; `BIL/src/lib.rs` |
| The worker's `EntitlementService` and its `intLimit`, `boolLimit`, `listLimit` | No platform caller (C9) | `W/service/entitlement/` |
| Entitlement and rule caches per replica (`BILLING_ENTITLEMENTS_CACHE_SECONDS`, the 60 s rule cache) | C7: a local read in the write's transaction, and a live port read | `BIL/src/cache.rs` |
| Negative numbers meaning "unlimited" | C4: `null` | `BIL/src/quota.rs`; `BIL/src/values.rs` |
| An empty answer read three ways (uncapped, "not gating", deny for SMS) | C4: an absent key takes the reader's declared default | `W/controller/WatchController.java:215`; `W/service/AlertDispatchService.java:73-90` |
| The platform's domain keys `maxActiveWatches` and `channels` and the "SMS is billable" rule | Rule 0: they are a tenant's keys in its plans. Phase 6's alerting module reads them through the port | `W/controller/WatchController.java:215`; `W/service/AlertDispatchService.java:73-90` |
| Any `kind` other than `default` or `subscription` sold as one-time (`ONE_TIME`, `PASS`) | C13: the picklist value `pass`. Phase 7 maps both (spec p4/12 X3) | `BIL/src/actions.rs:115-139` |
| `appliesTo` judged by the acting user | C6 judges the owner, so a flow or a module creating for a member is counted for that member. Today a create with no actor is never checked | `BIL/src/quota.rs:73` |
| The `REFUNDED` pass status; refunds and disputes | No code path in the reference; Stripe owns refunds (spec p4/12 R13). A refunded pass is expired by hand in Stripe's dashboard and in the Passes tab: not built | `BIL/src/webhook.rs`; `status.md:84` |

**Reference bugs fixed** (also in §3, and in the parity report):

- Soft, racy caps that failed open (C6).
- Caches only one replica cleared (C7).
- An empty answer meaning different things to different callers (C4).
- An install with empty collections lifting every gate at once (C4, C5: an absent key takes the quota's explicit `default`).

## 5. Open questions

None for Craig: no product decision is open. Every call below is a design call the implementer may
revisit, with its reason.

- **D1. Limits per member, not per tenant.** README design call 6 reads "billing sets the tenant's
  limits". The reference's job is per member: a portal member's plan caps that member's records. So
  the limit is per owner (C6), and the tenant's own spec p2/06 quotas (seats, collections) stay the
  platform operator's, as spec p2/06 C14 requires. A module raising the tenant's own protected quotas
  would let a tenant module buy itself platform capacity.
- **D2. Stored entitlements, a five-minute expiry.** The quota stage reads the stored row, so a
  pass's caps stop when the next maintenance run expires it: within five minutes by default, not at
  the second. Reading live would need billing on every write, which is the hook this slice removes.
  The port (C18) is exact. A tenant that needs tighter expiry sets the schedule to every minute.
- **D3. A core collection, not settings.** Settings cascade nicely (default, profile, user), but a
  per-member value would put thousands of rows into the replicated settings cache and broadcast each
  purchase to every replica (rule 3). Entitlements are data.
- **D4. One writer.** Two modules computing one member's entitlements would need a merge rule across
  modules and a priority. Nothing asks for that. `ENTITLEMENTS_WRITER_CONFLICT` keeps it impossible,
  and C3's `provider` stamp is the seam if it is ever needed.
- **D5. The plan edit reaches members on the next run** (C13, C17). A recompute of every member
  inside one delivery could outrun its deadline. The job is bounded and resumes.
- **D6. Passes measured from the purchase** (C16). A pass bought while the webhook was down still
  ends when it should.

Hand-offs to other slices:

- **X1. Slice 15** carries this slice's cases in `kn-modules` (the gate list's count) and kn-billing's
  new version into the gate stacks.
- **X2. Phase 6** (`kn-alerting`): it requires `kn-billing.entitlements` for watch caps and channel
  gating, with the tenant's keys and its own declared defaults (C4).
- **X3. Phase 7** (`kn-migrate-from-kelta`): `billing_entitlement_rules` rows become `member-quotas`
  rows (`limitKey` → `entitlement`, `countFilter` → `where` when every member is an equality or `in`,
  else reported and dropped; `appliesTo` `ALL` → `["PORTAL", "INTERNAL"]`; `default: null`). Plans'
  `entitlements` are copied, with negative numbers as `null`. `billing_passes` → `kn_billing_passes`.
  The converter then runs the maintenance job once per tenant.

## 6. Test map

### Black-box (`acceptance/modules/tests/entitlements.spec.ts`, `forSlice('p4/13')`)

**The core cases** need slices p4/01–p4/05. A fixture module installed by URL with consent to write
`user-entitlements` stands in for the writer: its principal token comes from its `installed` notice
(`support/ports.ts` `principalFor`). The counted collection is a scratch collection with one field,
and its rows' owner is tenant A's admin (`createdBy`), an `INTERNAL` user.

| Rule | Case |
|---|---|
| C5 | `a member quota on a system or module collection, or with a bad where, is refused` |
| C6, C4 | `with no entitlement row, a member quota caps each owner at its default` |
| C6 | `a member quota for portal owners does not cap an internal owner` |
| C6, R10 | `a delete frees room, and lowering the default removes nothing` |
| C1, C2 | `the tenant admin reads user-entitlements but cannot write them` |
| C6, C3 | `the writer's row sets the owner's cap, and the default row covers owners without one` |
| C4 | `entitlement values outside the schema are refused` |
| C3 | `a second install that would write user-entitlements is blocked at plan` |
| C3 | `uninstalling the writer deletes its rows, and owners fall back to the quota's default` |

**The kn-billing cases** also need kn-billing beside the stack (spec p4/12 C25: `KN_BILLING_URL`,
`PLATFORM_*`, the fixture's proxy). They install kn-billing as spec p4/12's file does, in
`beforeAll`, and sign Stripe events the same way (`support/billing.ts`).

| Rule | Case |
|---|---|
| C19 | `billing's consent lists the entitlements port, the maintenance job and write access to user-entitlements` |
| C15, R5 | `checkout for a pass plan answers a Stripe checkout URL, even beside a granting subscription` |
| C16, R6, C10 | `a paid pass checkout grants a pass and writes the member's entitlements` |
| C16, R6 | `an unpaid checkout and a failed async payment grant nothing` |
| C16, R6 | `a repeated pass event grants one pass` |
| C16, R7 | `a pass bought longer ago than its duration is recorded expired and grants nothing` |
| C11, R2–R4 | `a subscription and two passes merge: numbers add, booleans or, lists union` |
| C10, C11 | `a canceled subscription deletes the member's row and the default row applies` |
| C12, R2 | `the default plan is the default row, and a change to it is seen at once` |
| C6, C7, R9 | `a member's plan caps their records, enforced by core with no hook` |
| C17, R8 | `an expired pass stops granting at the next maintenance run` |
| C13, C17 | `a plan's entitlement change reaches its members at the next maintenance run` |
| C18, C8, R11 | `the entitlements port resolves a member's plan, passes and values for a consenting module` |

### Internal (kn-core)

| Rule | Test |
|---|---|
| C2 | `core_authz::tests::writable_by_modules_clamps_people_to_read` (profile grant, `MODIFY_ALL_DATA`, a PAT), `::writable_by_modules_admits_consented_principals`, `core_metadata::tests::writable_by_modules_is_package_only` |
| C3 | `core_modules::contributors::permissions::tests::one_entitlements_writer` (install, enable), `kn_core::authz_it::user_entitlements::provider_is_stamped_and_owned`, `::uninstall_deletes_the_writers_rows` |
| C1 | `kn_core::authz_it::user_entitlements::one_row_per_member_and_one_default`, `::portal_member_reads_own_row_only` |
| C5 | `core_quota::member::tests::write_checks` (each code and pointer), `::registry_changes_only_in_config_changed` |
| C6 | `kn_core::quota::it::member_quota_concurrent_creates_never_pass` (20 concurrent creates against a limit of 5: exactly 5 commit), `::owner_change_is_checked`, `::restore_is_checked`, `::service_owner_is_never_counted`, `::platform_actor_skips`, `::a_failing_read_fails_the_write`, `core_quota::member::tests::limit_meaning` (each C4 value, absent, no row, default row) |
| C7 | `kn_core::quota::it::member_quota_makes_no_remote_call` (a module stand-in that fails every call) |
| C8 | `core_modules::ports::tests::a_registered_kn_namespace_resolves_to_the_install`, `::a_seeded_namespace_resolves_only_to_the_distribution_version` |

### Internal (kn-billing)

| Rule | Test |
|---|---|
| C11 | `entitlements::tests::merge_rules` (each pair, caps, `null`, order), `::newest_granting_subscription_is_the_base`, `::nothing_deletes_the_row`, `::valid_until_is_the_earliest_pass` |
| C10 | `webhook::apply::tests::recompute_before_applied`, `::recompute_failure_is_503_and_reapplies` |
| C12 | `entitlements::tests::default_row_follows_the_first_default_plan`, `plans::tests::default_plan_change_rewrites_the_default_row` |
| C13 | `plans::tests::entitlements_change_stamps_the_plan`, `::own_stamp_does_not_loop` |
| C16 | `webhook::apply::tests::pass_from_session_created`, `::pass_once_per_session`, `::unpaid_ignored`, `::async_failed_ignored`, `::not_a_pass_failed` |
| C15 | `routes::checkout::tests::pass_plan_uses_payment_mode` (request shape against `stripe-mock`), `::pass_beside_subscription_allowed` |
| C17 | `jobs::maintenance::tests::steps_in_order_and_bounded`, `::idempotent_per_run`, `::prunes_the_ledger` |
| C18 | `ports::entitlements::tests::resolve_is_live_and_writes_nothing`, `::unknown_user_error`; `kn-conformance run` with a `kn-billing.entitlements` fixture |

## 7. Contracts touched

- kn-protocol:
  - The `collections` schema: `writableBy` gains `modules` (C2).
  - Core's package: `user-entitlements` and `member-quotas` collections and fields (C1, C5), the
    setting `quotas.member.max-per-collection` (C20), landed in kn-protocol first.
  - `schemas/entitlements/values.v1.schema.json` (C4).
  - `schemas/ports/kn-billing.entitlements.v1.schema.json` (C18), with vectors.
  - `tenant-module-plan.v1`: the blocker code `ENTITLEMENTS_WRITER_CONFLICT` (C3).
  - `errors.yaml`: `ENTITLEMENTS_WRITER_CONFLICT`, `MEMBER_QUOTA_COLLECTION_INVALID`,
    `MEMBER_QUOTA_WHERE_INVALID`, `MEMBER_QUOTA_LIMIT`; `QUOTA_EXCEEDED`'s `meta` gains `kind`,
    `entitlement` and `owner` (C6).
- No new route beyond the two collections' generic routes.

## 8. Docs to update

- **kn-core:** `docs/` quotas (member quotas, C5–C7), authz (`writableBy: modules`, C2, C3), ports (C8).
- **kn-billing:** `CLAUDE.md`, `.claude/docs/stripe.md` (payment-mode events, passes),
  `.claude/docs/entitlements.md` (C10–C13, C17, C18), `README.md` (the admin's setup: plans'
  entitlements, member quotas).
- **kn-dev:**
  - `acceptance/modules/README.md` (the entitlements cases);
  - `acceptance/gate/p4.yaml` (`kn-modules`' count);
  - `inventory/features.yaml`: `billing.entitlements-passes` moves to `complete` when built;
  - `specs/p4/README.md` row 13 and this status line;
  - spec p4/12 C12 and X1 (amended by this PR, C10) and spec p4/07 C10 and X3 (C8, C9).

## 9. Review

Not reviewed yet.
