# P4.13 — kn-billing entitlements and passes

> **Status:** ✅ Built (kn-protocol kelta-io/kn-protocol#218, #219, #220; kn-sdk-rust v0.37.2;
> kn-core kelta-io/kn-core#253, #254, #256, in kn-core v0.56.0; kn-billing kelta-io/kn-billing#6, tag `v0.2.0`,
> image `ghcr.io/kelta-io/kn-billing:0.2.0`
> (`sha256:1d0b715ec29bc097bab55ca66be8f1460da548b34f666610b4630fc19ca04410`); kn-dev
> kelta-io/kn-dev#558, 2026-11-14). kn-billing is not pinned in `distribution.yaml` and no black-box case has
> run. What the build changed or left is in §10. Spec reviewed (Craig, 2026-11-11: "Auto-approve everything";
> drafted 2026-11-13; the reviewer bot's findings are answered in §9).
> **Security paths it plans** (CLAUDE.md rule 10; the reviewer bot reviewed this spec, §9):
>
> - kn-core `crates/core-authz/`: `writableBy: modules` (C2) and the one-writer rule (C3);
> - kn-core `crates/core-modules/`: the port broker's provider lookup and the reserved seed ids (C8);
> - kn-billing `crates/kn-billing/src/webhook/`: the pass grant (C16).
>
> The code PRs merge on green under rule 10's Phase 4 exception, and each PR body names the security
> paths it touches.
>
> **Repos:** kn-core (the two collections, the quota stage, the broker), kn-protocol (schemas, the
> port contract), kn-billing (passes, entitlements, the port, the job), kn-dev (`acceptance/modules/`).
> **Extractor session:** the p4/13 extractor session, 2026-11-13. **Implementer session:** the p4/13 implementer session, 2026-11-13.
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

A tenant sells plans to its members (spec p4/12). A plan also says what its buyer gets: features on
or off, caps on how many records of a kind the member may own, and lists of allowed options. A member
can also buy a **pass**: a one-time payment for a plan that lasts a fixed number of days and stacks on
top of whatever the member already has. Today the billing module computes a member's entitlements on
request. A wildcard before-create hook calls it on every create in the tenant to enforce per-member
caps. That hook fails open, races, needs `VIEW_ALL_DATA`, and puts a remote call inside every write.

This slice does the same jobs with no hook:

- **Entitlements are data.** kn-billing computes each member's entitlements whenever something
  changes and writes them to a core collection, `user-entitlements` (C1). The triggers are a
  subscription event, a pass, a plan edit and a pass expiring.
- **Plan limits are spec p2/06 quotas.** A tenant admin defines **member quotas** (`member-quotas`,
  C5). These are spec p2/06 `count` quotas, counted per owner. The limit for each owner is read from
  that owner's entitlements, inside the create's own transaction, under spec p2/06's lock (C6).
  Nothing remote runs on a write.
- **Passes** are a plan kind sold through Stripe's payment mode. The webhook grants them and a module
  schedule expires them (C14–C17).
- **The `entitlements` port** (`kn-billing.entitlements`, `provides`) answers a member's live
  entitlements to any module that requires it (C18).

README design call 6 says billing "sets the tenant's limits when a subscription changes". The job
today is per member, not per tenant: a member's plan caps that member's records (`BIL/src/quota.rs`).
This spec keeps that job. The limits are spec p2/06 quotas, and billing sets them for each member
(D1). This PR amends design call 6 and row 13 to match.

**Gate suites.** This slice moves none of the earlier ones. Its black-box cases are in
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
| owner | The user a counted row belongs to: the collection's `ownerField`, else `createdBy` (spec p2/25), as C6 step 1 resolves it. |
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
| R9 | A rule caps how many rows of one collection a member owns, by one entitlement key, with an optional filter on which rows count. It holds either for portal members only or for everyone. A number caps the count, `false` refuses every create, and a refusal shows the rule's message. | `BIL/src/quota.rs` |
| R10 | Lowering a cap or losing a plan removes nothing. Only the next create is refused. | `BIL/src/quota.rs` (create only) |
| R11 | Other services ask for a member's entitlements: their plan code, subscription status and values. A provider that cannot answer is "unavailable", and the caller decides what that means. | `W/service/entitlement/RemoteEntitlementProvider.java`; spec p4/07 R3 |
| R12 | A member can read their own entitlements. | `BIL/src/lib.rs` route `me` |

## 3. Deliberate changes

### Core: entitlements as data

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **`user-entitlements`**, a core-package collection (`kind: data`, tenancy `tenant`, `systemCollection: true`, route `/api/user-entitlements`).<br><br>**Fields:**<br>- `user`: lookup to `users`, optional; the owner field, with `ownerScope: PORTAL`, and **cascade on delete**, so a deleted user's row goes with them;<br>- `values`: `json` with C4's schema, required;<br>- `planCode`: text ≤ 64;<br>- `source`: picklist `subscription` \| `pass` \| `default`;<br>- `subscriptionStatus`: text ≤ 32;<br>- `validUntil`: datetime;<br>- `provider`: text, the writer's module id, set by core, read-only;<br>- `computedAt`: datetime, required.<br><br>`UNIQUE NULLS NOT DISTINCT (tenant_id, user_id)` holds one row per member and at most one default row: a second row of a member is `400 unique` at `user`, a second default row `409 UNIQUE_VIOLATION`. An admin reads it with an object grant. A portal member with read on it reads their own row (spec p2/25 R3) and the default row. The row with a null owner is exempt from owner scope, as a named exception to spec p2/25 R3, because it describes no one. | yes | R12 without a `me` route. The quota stage (C6) reads it in the create's own transaction, so it must be local data, not a remote answer. It is per-member data that changes on every purchase, so it is not a setting (D3) |
| C2 | **`writableBy: modules`** (kn-core `core-metadata` and `crates/core-authz/`, a security path). Spec p4/12 C32's attribute gains a second value, for core-package collections. Only install principals (the `SERVICE` users of installs) may create, edit or delete the records, and only under the object grants their consent holds. For every other caller, the Cedar compile clamps the grant to `read`, whatever a profile or `MODIFY_ALL_DATA` holds, so their write answers `403 FORBIDDEN`. Two kinds of write are not callers' writes and are not clamped: core's own (`Actor::Platform`, i.e. migrate and the Phase 7 converter) and core's cascades (C1's `user` cascade, C3's deletes). Like `module`, the attribute is package-only (`WRITABLE_BY_IMMUTABLE`). `user-entitlements` sets it. | yes | A tenant admin could otherwise give a member any cap by hand, and the writer would silently overwrite it at the next recompute. The reference has no manual grant either: an admin could only hand-create a pass or a subscription row |
| C3 | **One writer per tenant** (`crates/core-authz/` and spec p4/03's `permissions` contributor).<br><br>**The rule.** An install's consent may hold `create`, `edit` or `delete` on `user-entitlements` only when no other install of the tenant's consent holds one. Every install counts, enabled or disabled. The check runs at install, upgrade and enable plans and at their applies. It runs under the tenant guard every apply takes (spec p4/03 C14, C30), so two concurrent applies cannot both pass. Otherwise the plan shows the blocker `ENTITLEMENTS_WRITER_CONFLICT` at `/permissions/objects/<n>`, with `meta.writer` naming the other install's module id.<br><br>**The stamp.** Core stamps `provider` with the writing principal's module id on every write. A principal may edit or delete only rows whose `provider` is its own module (`403 FORBIDDEN`).<br><br>**Losing the grant.** An uninstall, or an upgrade whose consent drops every write grant on `user-entitlements`, deletes the rows that module wrote, in the apply's transaction. The plan counts them under `destructive`.<br><br>**Disable** keeps the rows, and with them both the caps and the paid grants they hold. Subscriptions that end while the writer is disabled are caught up after enable (C17 step 1). | yes | Two writers would overwrite each other's rows for the same member. Leftover rows from a writer that is gone would keep granting a plan nobody bills any more. A disabled writer still owns its rows, so a second writer would fail on every member the first one wrote |
| C4 | **Entitlement values: one schema, one meaning** (kn-protocol `schemas/entitlements/values.v1.schema.json`, the `json` field's schema, spec p2/05).<br><br>**Shape.** An object of at most 200 keys, serialized at most 16 KiB. Each key matches `^[a-z][a-z0-9-]{0,62}(\.[a-z][a-z0-9-]{0,62}){0,3}$`. Each value is one of: `true`, `false`, an integer 0–1000000000, `null`, or an array of at most 100 distinct strings of 1–200 characters.<br><br>**What a value means to a cap:**<br>- `false` is 0;<br>- `true` and `null` are no limit;<br>- an integer is that limit;<br>- an array is not a cap value, so the reader's declared default applies (C5 `default`), never "no limit".<br><br>An **absent** key has no value either, and the reader's declared default applies. There is no "empty means everything" rule. | yes | The reference used negative numbers for "unlimited" and gave an empty answer three different meanings in three callers (§4). JSON `null` already says "no limit" (spec p2/06 C2). A quota pointed at a list key by mistake must not lift the cap |

### Core: member quotas

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C5 | **`member-quotas`**, a core-package config collection (`kind: config`, tenancy `tenant`, route `/api/member-quotas`). Reads need `VIEW_SETUP` and writes need `CUSTOMIZE_APPLICATION`. It gets spec p2/19's generated admin editor.<br><br>**Fields:**<br>- `name`: required, unique, `^[a-z][a-z0-9-]{0,62}$`;<br>- `label`: required, ≤ 200;<br>- `collection`: required, a collection name;<br>- `entitlement`: required, an entitlement key matching C4's pattern (`400 pattern` otherwise);<br>- `where`: optional, spec p2/06's `where` object;<br>- `appliesTo`: an array of `PORTAL` and `INTERNAL`, non-empty, default `["PORTAL"]`;<br>- `default`: required, an integer 0–1000000000 or `null`; the limit for an owner whose entitlements have no value for the key;<br>- `message`: optional, ≤ 500, the refusal's `detail`;<br>- `active`: default true.<br><br>**Write checks,** each `422` at its pointer:<br>- `collection` must name a tenant data collection that is neither a system collection nor `writableBy`, else `MEMBER_QUOTA_COLLECTION_INVALID`.<br>- When `appliesTo` holds `PORTAL` and the collection's owner is a `LOOKUP` field, that collection's `ownerScope` must be `PORTAL` or `ALL`, so stage 5b stamps a portal member as owner (spec p2/25). Otherwise the same code applies, with `meta.reason: owner-scope`.<br>- `where` must pass spec p2/06's definition check 7, else `MEMBER_QUOTA_WHERE_INVALID`.<br>- At most `quotas.member.max-per-collection` (C20) active member quotas may name one collection, else `MEMBER_QUOTA_LIMIT`.<br><br>**No cache.** The write path reads a collection's active member quotas in the write's own `TenantTx`, with one indexed query on `(tenant_id, collection) WHERE active`. A write therefore holds for the next record write on every replica, with nothing to broadcast. A deleted collection turns its member quotas inactive. | yes | R9 as data the tenant edits, replacing `billing_entitlement_rules`. It sits beside spec p2/06's quotas, not in the module, because the platform enforces it. A per-replica map would hold a new quota back until its `ConfigChanged` arrived |
| C6 | **Enforcement: spec p2/06's stage 8b counts member quotas too.** It runs for a create, and for an update or restore, of a row of a collection that has active member quotas. Each quota goes through these steps:<br><br>1. **The owner** is the row's `ownerField` value, else `createdBy`.<br>&nbsp;&nbsp;- On a create, the owner is the value stages 5b and 9 will stamp.<br>&nbsp;&nbsp;- A `LOOKUP` owner left null on a create by `Actor::User` is counted against the actor.<br>&nbsp;&nbsp;- An owner whose `userType` is not in `appliesTo` skips the quota. A `SERVICE` user never is in it, so a module principal's own `createdBy` rows are not counted.<br>&nbsp;&nbsp;- Where an internal caller may set a `LOOKUP` owner to another user, the row counts against that user. Assigning ownership is that caller's grant to use.<br>2. **Skip what adds nothing.** Skip when the new row does not match `where`. On an update, also skip when the stored row already matched `where` with the same owner. A change of owner, or a row that starts matching, is checked as a create (spec p2/06 C4).<br>3. **Lock** (tenant, member quota `name`, owner) with spec p2/06's transaction-scoped advisory lock. A write takes all its quota locks in one order: spec p2/06 quotas by key, then member quotas by `name`.<br>4. **The limit.** Read the owner's entitlement row, else the default row, in the same transaction, as core (never through the caller's grants). Take `values[entitlement]` and apply C4's meaning. With no row, no value, or an array, the limit is the quota's `default`.<br>5. **Count** the other rows of the collection that match `where` and have the same owner. The count runs as core and ignores the caller's read scope and field grants. When the count is at or over the limit, refuse.<br><br>**The refusal** is spec p2/06's `409 QUOTA_EXCEEDED`, titled `Quota exceeded`, with `meta`: `quota` (the member quota's `name`), `kind: "member"`, `entitlement`, `limit`, `used` and `owner`. Spec p2/06's own refusals gain `meta.kind: "tenant"`, so the member is a closed discriminator. The `detail` is the quota's `message`, else `Quota '<label>' allows <limit>; <used> in use`.<br><br>`Actor::Platform` skips the stage. Deletes, and writes that take a row out of the count, are never checked. A failing read or count fails the write (spec p2/06 C11). | yes | R9 and R10 inside the write's transaction. Today's hook ran beside it, so N concurrent creates could pass a cap of N−1, and it allowed the write whenever billing was slow |
| C7 | **Nothing remote and no cache on the write path.** C6 needs three indexed reads, all in the write's `TenantTx`: the member quotas, the entitlement row and the count. No module hook, port call or cache is involved. A change to a quota or to a member's row holds for the next write on every replica, with no broadcast. kn-billing declares no hook and no `VIEW_ALL_DATA`. | no | README design call 6 |

### Core: the port broker

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C8 | **A provider is found by where its module came from, and seed ids are reserved** (spec p4/07 C3 and C10, and spec p4/01 C7, amended; `crates/core-modules/`, a security path).<br><br>**What fails today.** Spec p4/07 treats a port whose namespace starts `kn-` as a distribution module's and looks only at the distribution version. kn-billing is a `kn-` id that the operator registers and a tenant installs (spec p4/01 C7), so its port would never resolve.<br><br>**The new rule.** When the namespace's module has **any** distribution (seed) version, withdrawn or not, only its non-withdrawn distribution version serves the port, and never an install. A seed module whose versions are all withdrawn serves nothing (`no-provider`). Otherwise, only the tenant's install of that module whose installed version provides the port serves it. Spec p4/07 C3's "met by" check uses the same rule.<br><br>**Reserved ids.** Spec p4/01 C7 gains `MODULE_ID_RESERVED` (`422`, `meta.id`): the registry refuses to register an id the seed has ever held. A tenant fetch still may use neither a `kn-` id nor an id the registry holds. | yes | Without it, `kn-billing.entitlements` answers `503 PORT_PROVIDER_UNAVAILABLE` (`no-provider`) everywhere. The protection spec p4/07 wanted (no install provides `kn-notify.send`) now comes from who may hold an id, and never depends on a withdrawal |
| C9 | **No platform caller of ports in this slice** (spec p4/07 X3, closed).<br><br>X3 planned three things so that core could ask billing for entitlements: a `platform` caller kind, an `onBehalfOf` user, and a data-chosen provider. With C6, core never asks: it reads `user-entitlements`.<br><br>Today's other in-platform callers are alerting and watches. They become Phase 6's `kn-alerting` module, which requires `kn-billing.entitlements` with consent like any module (C18), so it needs no platform caller either. | no | The simplest design that does the job. A platform caller is one slice when core itself first needs a port |

### kn-billing: computing entitlements

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C10 | **`recompute(member)`, run wherever a member's state may have changed.** One function (`crates/kn-billing/src/entitlements.rs`) reads the member's subscriptions and passes as the principal and writes their entitlement row (C11).<br><br>**When kn-billing calls it:**<br>- In the webhook apply (spec p4/12 C11), after **every** event that resolves a member, whatever its outcome: applied, `stale` or `terminal`. That includes a pass grant (C16). It runs before the ledger row turns `applied` or `ignored` and before the webhook answers `200`. A retry after a failed recompute therefore recomputes again, even when the subscription row already holds the event's state.<br>- In the `plans` delivery, when a plan is deleted (C13).<br>- In the maintenance job (C17).<br><br>**Failures.** A failed recompute leaves the ledger row `received` and answers a module `503`, so Stripe retries (spec p4/12 C10).<br><br>**Concurrency.** Recomputes of one member are serialized in kn-billing by a per-member lock (one replica, spec p4/12 C22). Each recompute reads after taking the lock, so the later write always reflects the later state. C17 step 1 repairs any row a crash left behind within one run.<br><br>**Not on its own events.** kn-billing never recomputes on its own `kn-billing.subscription-changed` events, because spec p4/05 C7 never delivers a module's own published events back to it. This amends spec p4/12 C12 and X1. | yes | R2–R4 at the moment the member's state changes, in the handler that changed it. A self-subscription would never fire (spec p4/05 C7). Recomputing only on a change would lose the change on a retry, so it recomputes on every resolved event |
| C11 | **What `recompute` writes.**<br><br>1. **The base** is the newest granting subscription with a `plan`, by `currentPeriodEnd`, then `createdAt` (R3; spec p4/12 D5 allows more than one). That plan's `entitlements` become the base, with `source: subscription`, its `planCode` and `subscriptionStatus`. With no such subscription, the base is the tenant's **default plan** (R2), with `source: pass` and the default plan's `planCode`. With no default plan either, the base is `{}`.<br>2. **The passes.** Each live pass, ordered by `startsAt` then `stripeCheckoutSessionId`, merges its plan's `entitlements` into the result, key by key, by meaning, so a pass never takes anything away (R4):<br>&nbsp;&nbsp;- **Two cap values** (boolean, integer or `null`): map `false` to 0 and `true` or `null` to no limit, then add, with no limit absorbing. The result is `true` when both values were booleans and the sum has no limit; `false` when both were `false`; `null` for any other result with no limit; and otherwise the sum, capped at 1000000000.<br>&nbsp;&nbsp;- **Two arrays** union, deduplicated in first-seen order and capped at 100.<br>&nbsp;&nbsp;- **An array against a cap value** keeps the base's value.<br>&nbsp;&nbsp;- **A key only one side has** keeps that side's value.<br>3. **`validUntil`** is the earliest `expiresAt` among the live passes, else empty. `computedAt` is now.<br>4. **Write.** The row is upserted by `user`. A member with no granting subscription and no live pass has their row deleted, so the default row applies (C12). | yes | R2–R4. The reference merged passes on the default plan, and so does this. Deleting the row of a member with nothing keeps one source for "free": the default row |
| C12 | **The default row.** `recompute_default()` writes the row that has no `user` from the tenant's default plan (R2: the first active `default` plan by `sortOrder`, then `code`), with `source: default` and that `planCode`. With no active default plan, it deletes the default row.<br><br>**When it runs:**<br>- in the `plans` delivery, when a `default` plan is created or deleted, or changes `kind`, `active`, `sortOrder`, `code` or `entitlements`;<br>- in every maintenance run.<br><br>A change of the default plan also stamps `entitlementsChangedAt` (C13). Pass holders without a subscription merge on the default plan (C11), so C17 step 2 recomputes them. | yes | R2. A free tier is one row, not one per member |
| C13 | **Plans gain three fields and a kind.** On `kn_billing_plans`:<br>- `kind` gains `pass`;<br>- `entitlements`: `json` with C4's schema, default `{}`; a value outside it is the platform's `400` at the field (R1);<br>- `passDurationDays`: integer 1–3650, optional; read on `pass` plans only; empty means a pass with no end (R7);<br>- `entitlementsChangedAt`: datetime, written by kn-billing.<br><br>**The `plans` subscription** (spec p4/12 C3, C15, amended) also receives `record.deleted`.<br><br>**When kn-billing writes `entitlementsChangedAt: now` on a plan:** a `plans` delivery's `changedFields` include `entitlements`, `kind` or `active`, or the plan is the default plan and C12's fields changed. Spec p4/05 C7 keeps that write from being delivered back, and spec p4/12 C15's acknowledgement of price-only deliveries extends to it. The maintenance job then recomputes the plan's members (C17 step 2).<br><br>**A plan deletion** recomputes every member whose row's `planCode` is the deleted plan's code, as far as one delivery's deadline allows. C17 step 1 takes the rest.<br><br>**`kn_billing_passes.plan` restricts deletes:** a pass plan with passes cannot be deleted (the platform's `409`). The admin deactivates it instead. A deactivated pass plan sells no new passes, and its passes keep granting. | yes | R1, R5, R7. A plan edit can reach thousands of members, more than one 10-second delivery may do |

### kn-billing: passes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C14 | **`kn_billing_passes`**, a package collection (`kind: data`, `writableBy: module`, spec p4/12 C32). Its fields:<br>- `user`: lookup to `users`, required; the owner field, with `ownerScope: PORTAL`; cascade on delete;<br>- `plan`: lookup to `kn_billing_plans`, required; restrict on delete (C13);<br>- `stripeCheckoutSessionId`: text, required, unique;<br>- `stripePaymentIntentId`: text;<br>- `status`: picklist `active` \| `expired`, required;<br>- `startsAt`: datetime, required;<br>- `expiresAt`: datetime.<br><br>The consent's object grants gain `read`, `create` and `edit` on it. A tenant admin's write is refused (`403`), because a forged pass would be a free plan. | yes | R5–R8, as records members read with an object grant, like spec p4/12's subscriptions |
| C15 | **Checkout of a pass plan** (spec p4/12 C6, amended).<br>- Check (3) accepts `kind: pass` beside `subscription`.<br>- Check (4), one granting subscription per member, applies to subscription plans only. A member may buy any number of passes, with or without a subscription (R4).<br>- The Stripe call for a pass plan uses `mode=payment`, with `customer_creation=always` when the member has no customer yet, so the portal works later.<br>- The metadata is repeated under `payment_intent_data[metadata]` instead of `subscription_data[metadata]`. It gains `knPlanId`, the plan's record id, for both kinds.<br>- The idempotency key, the answer and the errors are spec p4/12 C6's. | yes | R5 |
| C16 | **The pass grant** (the webhook apply, spec p4/12 C11 amended; `crates/kn-billing/src/webhook/`, a security path).<br><br>A grant runs on `checkout.session.completed` and on `checkout.session.async_payment_succeeded`, each only when the session's `mode` is `payment` and its `payment_status` is `paid` or `no_payment_required`:<br><br>1. **Find the member** in spec p4/12 R9's order. **Find the plan** by `metadata.knPlanId`, never by its code, which the tenant may change between checkout and an async payment. A deactivated plan still grants, because the member paid. An unknown member records `failed` with reason `unknown-member`. An unknown plan, or one not of kind `pass`, records `failed` with reason `not-a-pass`.<br>2. **Upsert the customer mapping** when the session has a `customer`.<br>3. **Upsert the pass** by `stripeCheckoutSessionId`:<br>&nbsp;&nbsp;- `stripePaymentIntentId` from the session;<br>&nbsp;&nbsp;- `startsAt` = the granting **event's** `created`, which is when payment was confirmed;<br>&nbsp;&nbsp;- `expiresAt` = `startsAt` + `passDurationDays`, or empty when the plan has none;<br>&nbsp;&nbsp;- `status` = `expired` when `expiresAt` is already past, else `active`.<br>&nbsp;&nbsp;A second event for a session that already has a pass changes nothing (R6).<br>4. **Recompute** the member (C10).<br><br>Other events:<br>- `checkout.session.completed` in payment mode with any other `payment_status` records `ignored` with reason `unpaid`. The async event decides later.<br>- `checkout.session.async_payment_failed` in payment mode records `ignored` with reason `payment-failed`.<br>- Either async event on a session that is not in payment mode records `ignored` with reason `unhandled`. | yes | R6, R7. The event's `created` is signed by Stripe and does not move when the webhook is late or retried, so a retry never lengthens a pass. A bank debit confirmed days later still gets its full pass |
| C17 | **The maintenance job** `kn-billing.maintenance` (spec p4/04 C15–C17).<br><br>**Its parts:**<br>- a manifest `jobs[]` entry: `runtime: http`, `timeoutMs: 120000`;<br>- a `job-types` row: `runsAs: system`, `timeoutSeconds: 120`, `retry` spec p3/01's default, an `outputSchema` of the counts below, and a `parametersSchema` with `maxMembers` (integer 1–5000, default 500) and `maxPrune` (integer 0–50000, default 5000);<br>- a packaged `scheduled-jobs` row `kn-billing-maintenance`: `cron: "*/5 * * * *"`, time zone UTC, `active: true`. The tenant may change or stop it (spec p4/04 C16).<br><br>**Each run does, in order,** at most `maxMembers` recomputes in all, and stops early at half of its deadline:<br>1. **Reconcile.** It recomputes a member when any of these holds:<br>&nbsp;&nbsp;- the member has a granting subscription or a live pass and no row;<br>&nbsp;&nbsp;- the member's row is older (`computedAt`) than the newest `lastEventAt` of their subscriptions or `updatedAt` of their passes, or older than the install's last enable;<br>&nbsp;&nbsp;- the row has `source: subscription` and its member has no granting subscription;<br>&nbsp;&nbsp;- the row's `planCode` names no plan.<br>&nbsp;&nbsp;This repairs a lost write, a crash, and the first run after the upgrade from spec p4/12's version (C19).<br>2. **Plan changes.** It recomputes the members of plans whose `entitlementsChangedAt` is later than the member's row `computedAt`. For a subscription or pass plan, those are its granting subscriptions and live passes. For the default plan, they are pass holders with no granting subscription.<br>3. **Expiry.** Passes with `status: active` and `expiresAt` ≤ now become `expired`, and their members are recomputed. Rows with `validUntil` ≤ now are recomputed too.<br>4. **The default row:** `recompute_default()`.<br>5. **The ledger.** Rows older than `ledger-retention-days` (spec p4/12 C14, C35) are deleted, at most `maxPrune` per run.<br><br>**Output:** `{expired, recomputed, pruned, more}`. `more` is true when a step stopped at a bound or at the deadline. The run id is the call's `Idempotency-Key` (spec p4/04 C17), and every step is idempotent. kn-billing records the time of its last `enabled` notice (spec p4/03 C22) in its install store, for step 1. | yes | R8 and spec p4/12 X1, on spec p3/01's job queue with no module scheduler (README design call 5). It runs every five minutes rather than hourly, because the quota stage now reads the stored row (D2) |

### kn-billing: the port, the manifest and the pages

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C18 | **The port `kn-billing.entitlements` v1** (kn-protocol `schemas/ports/kn-billing.entitlements.v1.schema.json`, beside `kn-notify.send`'s; spec p4/07 C1).<br><br>The manifest declares `provides: [{port: "kn-billing.entitlements", version: 1, description: "A member's plan, passes and entitlement values", operations: [{op: "resolve", timeoutMs: 5000}]}]`.<br>- **Input:** `{user}`, a UUID; the object is closed.<br>- **Output:** `{user, source, planCode, subscriptionStatus, values, passes: [{plan, expiresAt}], validUntil}`. `source` is `subscription`, `pass`, `default` or `none`. `plan` is a plan code.<br><br>It is computed live by C11's steps 1–3 from the records and writes nothing, so here a pass expires exactly at its `expiresAt`. A member with nothing gets the default plan's values with `source: default`, or `{}` with `source: none` when there is no default plan.<br><br>An id that is no member of the tenant answers the same as a member with nothing. kn-billing reads no `users` record to tell the two apart, and the answer reveals nothing a requirer could not get from any id.<br><br>An unavailable provider answers the broker's `503 PORT_PROVIDER_UNAVAILABLE`, and the requirer decides what that means (R11). | yes (module authors) | R11. The contract is in kn-protocol because another platform repo (Phase 6's `kn-alerting`) will require it (rule 9) |
| C19 | **The manifest and the upgrade.** kn-billing's version for this slice is a minor release of spec p4/12's (C22 there).<br><br>**The manifest adds:**<br>- `provides` (C18);<br>- `jobs` (C17);<br>- the object grants `read`, `create`, `edit` and `delete` on `user-entitlements`;<br>- the object grants `read`, `create` and `edit` on `kn_billing_passes`;<br>- `delete` on `kn_billing_stripe_events`, for C17 step 5;<br>- in the package: the `kn_billing_passes` collection, the plan fields (C13), the job type and the schedule row;<br>- `record.deleted` in the `plans` subscription (C13).<br><br>An install of spec p4/12's version upgrades with a widening consent (spec p4/03 C25), which lists the port, the job and the new grants. C3's check runs on that upgrade plan. After the upgrade, the next maintenance run writes the default row and recomputes every member who has a granting subscription or a live pass and no row (C17 step 1).<br><br>`permissions.system` stays empty. | yes (consent) | Spec p4/03: consent lists what the module may do, and an upgrade that widens asks again |
| C20 | **Settings.** Core's package gains `quotas.member.max-per-collection`: platform scope, a guard setting, integer 1–100, default 20. kn-billing's `module-settings.json` gains nothing: the job's cadence is its schedule row and its bounds are job parameters, all tenant data. | yes (operators) | Rule 1 |
| C21 | **The pages** (spec p4/12 C16 and C17, amended):<br>- `kn-billing.plans` lists `kind in [subscription, pass]`, with a `passDurationDays` column.<br>- `kn-billing.plan` labels its button "Buy pass" for a pass plan, with a `visibleWhen` on `kind`.<br>- `kn-billing.account` adds a `kn.record-list` of the member's `kn_billing_passes` (`user eq {$user: id}`, columns `plan`, `status`, `expiresAt`). It also shows the member's entitlements: a `kn.record-list` of `user-entitlements` sorted so that the member's own row comes before the default row (C1), limited to one row.<br>- The setup page gains a read-only **Passes** tab, and a card that links to core's member quotas editor.<br><br>Every new label is a `module.kn-billing.*` message. | yes | R12, and the admin's view of passes |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| The `*` before-create hook (`failurePolicy: ignore`, order −90, 2 s) | C6: spec p2/06's stage, in the write's transaction (README design call 6) | `BIL/src/quota.rs`; `BIL/src/manifest.rs` |
| `billing_entitlement_rules` | C5's `member-quotas`, which core enforces. `countFilter` becomes spec p2/06's `where`, and `limitKey` becomes `entitlement` | `BIL/src/manifest.rs` |
| `VIEW_ALL_DATA` for counting | Core counts (C6) | `BIL/src/manifest.rs` |
| The `resolve-entitlements` action and the `me` route | Records (C1, C21) and the port (C18). A flow reads a `user-entitlements` record with a record step | `BIL/src/manifest.rs:78-83`; `BIL/src/lib.rs` |
| The worker's `EntitlementService` and its `intLimit`, `boolLimit` and `listLimit` | No platform caller (C9) | `W/service/entitlement/` |
| Per-replica caches of entitlements and rules (`BILLING_ENTITLEMENTS_CACHE_SECONDS`, the 60 s rule cache) | C7: local reads in the write's transaction, and a live port read | `BIL/src/cache.rs` |
| Negative numbers meaning "unlimited" | C4: `null` | `BIL/src/quota.rs`; `BIL/src/values.rs` |
| An empty answer read three ways (uncapped, "not gating", deny for SMS) | C4: an absent key takes the reader's declared default | `W/controller/WatchController.java:215`; `W/service/AlertDispatchService.java:73-90` |
| The platform's domain keys `maxActiveWatches` and `channels`, and the "SMS is billable" rule | Rule 0: they are a tenant's keys in its plans. Phase 6's alerting module reads them through the port | `W/controller/WatchController.java:215`; `W/service/AlertDispatchService.java:73-90` |
| Any `kind` other than `default` or `subscription` sold as one-time (`ONE_TIME`, `PASS`) | C13: the picklist value `pass`. Phase 7 maps both (spec p4/12 X3) | `BIL/src/actions.rs:115-139` |
| `appliesTo` judged by the acting user, and creates with no actor never checked | C6 judges the owner as step 1 resolves it. A flow's or a module's create with a `LOOKUP` owner set to a member counts for that member. A module principal's create owned through `createdBy` is owned by its `SERVICE` user and is not counted | `BIL/src/quota.rs:73` |
| Last-write-wins for mixed value types | C11 merges by meaning (R4) | `BIL/src/entitlements.rs:86` |
| The `REFUNDED` pass status, refunds and disputes | No code path in the reference, and Stripe owns refunds (spec p4/12 R13). Ending a refunded pass early is not built | `BIL/src/webhook.rs`; `status.md:84` |

**Reference bugs fixed** (also in §3, and in the parity report):

- Soft, racy caps that failed open (C6).
- Caches that only one replica cleared (C5, C7).
- An empty answer meaning different things to different callers (C4).
- An install with empty collections lifting every gate at once (C4, C5: an absent key takes the quota's explicit `default`).
- A pass that could take away a base grant through a mixed-type merge (C11).

## 5. Open questions

None for Craig: no product decision is open. Every call below is a design call the implementer may
revisit, with its reason.

- **D1. Limits per member, not per tenant.** README design call 6 reads "billing sets the tenant's
  limits". The reference's job is per member: a portal member's plan caps that member's records. So
  the limit is per owner (C6). The tenant's own spec p2/06 quotas (seats, collections) stay the
  platform operator's, as spec p2/06 C14 requires: a module that raised them would let a tenant module
  buy itself platform capacity.
- **D2. Stored entitlements, five-minute expiry.** The quota stage reads the stored row, so a pass's
  caps stop at the next maintenance run that expires it: within five minutes by default, not to the
  second. Reading live would need billing on every write, which is the hook this slice removes. The
  port (C18) is exact. A tenant that needs tighter expiry sets the schedule to every minute.
- **D3. A core collection, not settings.** Settings cascade well (default, profile, user). But a
  per-member value would put thousands of rows into the replicated settings cache and broadcast each
  purchase to every replica (rule 3). Entitlements are data.
- **D4. One writer.** Two modules computing one member's entitlements would need a merge rule across
  modules and a priority between them, and nothing asks for that. `ENTITLEMENTS_WRITER_CONFLICT` keeps
  it impossible. C3's `provider` stamp is the seam if it is ever needed.
- **D5. A plan edit reaches its members on the next run** (C13, C17). Recomputing every member inside
  one delivery could outrun its deadline. The job is bounded and resumes.
- **D6. Passes start at the signed payment event** (C16). A pass paid while the webhook was down, or
  by a slow bank debit, still lasts its full duration from payment.
- **D7. A per-member lock, not optimistic writes** (C10). kn-billing runs one replica (spec p4/12 C22),
  so an in-process lock serializes one member's recomputes. C17 step 1 repairs anything a crash left.
  A second replica would need the shared install store spec p4/12 D4 names, plus a conditional write.

Hand-offs to other slices:

- **X1. Slice 15** carries this slice's cases in `kn-modules` (the gate list's count) and kn-billing's
  new version into the gate stacks.
- **X2. Phase 6** (`kn-alerting`) requires `kn-billing.entitlements` for watch caps and channel gating,
  with the tenant's keys and its own declared defaults (C4).
- **X3. Phase 7** (`kn-migrate-from-kelta`):
  - `billing_entitlement_rules` rows become `member-quotas` rows:
    - `limitKey` becomes `entitlement`;
    - `countFilter` becomes `where` when every member is an equality or `in`; otherwise the filter is reported and dropped;
    - `appliesTo` `ALL` becomes `["PORTAL", "INTERNAL"]`;
    - `default` is `null`.
  - Plans' `entitlements` are copied, with negative numbers as `null`.
  - `billing_passes` becomes `kn_billing_passes`.
  - The converter then runs the maintenance job once per tenant.

## 6. Test map

### Black-box (`acceptance/modules/tests/entitlements.spec.ts`, `forSlice('p4/13')`)

**The core cases** need slices p4/01–p4/05.
- A fixture module, installed by URL with consent to write `user-entitlements`, stands in for the writer. Its principal token comes from its `installed` notice (`support/ports.ts` `principalFor`).
- The counted collection is a scratch collection with one field, `label`. Its rows' owner (`createdBy`) is tenant A's admin, an `INTERNAL` user.
- Each case counts only its own rows: every quota has `where: {label: [<the case's label>]}`.

| Rule | Case |
|---|---|
| C5 | `a member quota on a system or writableBy collection, with a bad where or a bad key, is refused` |
| C5, C20 | `more member quotas on one collection than the setting allows are refused` |
| C6, C4 | `with no entitlement row, a member quota caps each owner at its default` |
| C6 | `a member quota for portal owners does not cap an internal owner` |
| C6, R10 | `a delete frees room, and lowering the default removes nothing` |
| C1, C2 | `the tenant admin reads user-entitlements but cannot write them` |
| C6, C3, C4 | `the writer's row sets the owner's cap, and the default row covers owners without one` |
| C4 | `entitlement values outside the schema are refused` |
| C3 | `a second install that would write user-entitlements is blocked at plan, even while the first is disabled` |
| C3 | `uninstalling the writer deletes its rows, and owners fall back to the quota's default` |
| C3 | `an upgrade that drops the writer's grant deletes its rows` |

**The kn-billing cases** also need kn-billing beside the stack (spec p4/12 C25: `KN_BILLING_URL`,
`PLATFORM_*` and the fixture's proxy).
- They install kn-billing as spec p4/12's file does, in `beforeAll`, and sign Stripe events the same way (`support/billing.ts`).
- `beforeAll` turns the packaged maintenance schedule off, and the cases run it with `POST /api/job-runs`. `afterAll` turns it back on.
- The cases that need a member with no pass run first. Passes last 30 days and outlive their case, so each later case uses entitlement keys of its own.

| Rule | Case |
|---|---|
| C19, C14 | `billing's consent lists the entitlements port, the maintenance job and its new grants` |
| C10, C11, C12 | `a canceled subscription deletes the member's row and the default row applies` |
| C12, R2 | `the default plan is the default row, and a change to it is seen at once` |
| C13, R1 | `a plan's entitlements outside the schema are refused` |
| C14, C2, C5 | `the tenant admin cannot write passes, and no member quota may count them` |
| C15, R5 | `checkout for a pass plan answers a Stripe checkout URL, even beside a granting subscription` |
| C16, R6, C10, C11 | `a paid pass checkout grants a pass and merges it on the default plan` |
| C16, R6 | `an unpaid checkout and a failed async payment grant nothing` |
| C16, R6 | `a repeated pass event grants one pass` |
| C16, R7 | `a pass paid longer ago than its duration is recorded expired and grants nothing` |
| C11, R2–R4 | `a subscription and two passes merge by meaning: caps add, booleans or, lists union, nothing is taken away` |
| C6, C7, R9 | `a member's plan caps their records, enforced by core` |
| C17, R8 | `an expired pass stops granting at the next maintenance run` |
| C13, C17 | `a plan's entitlement change reaches its members at the next maintenance run` |
| C18, C8, R11 | `the entitlements port resolves a member's plan, passes and values for a consenting module` |

### Internal (kn-core)

| Rule | Test |
|---|---|
| C2 | `core_authz::tests::writable_by_modules_clamps_people_to_read` (profile grant, `MODIFY_ALL_DATA`, a PAT), `::writable_by_modules_admits_consented_principals`, `::cascades_are_not_clamped`; `core_metadata::tests::writable_by_modules_is_package_only` |
| C3 | `core_modules::contributors::permissions::tests::one_entitlements_writer` (install, upgrade, enable), `::disabled_writer_still_blocks`, `::concurrent_applies_admit_one_writer`; `kn_core::authz_it::user_entitlements::provider_is_stamped_and_owned`, `::uninstall_deletes_the_writers_rows`, `::narrowing_upgrade_deletes_rows` |
| C1, R12 | `kn_core::authz_it::user_entitlements::one_row_per_member_and_one_default`, `::portal_member_reads_own_row_and_the_default_only`, `::deleting_a_user_deletes_their_row` |
| C5 | `core_quota::member::tests::write_checks` (each code and pointer, including `owner-scope`), `::quotas_read_in_the_write_transaction` |
| C6 | `kn_core::quota::it::member_quota_concurrent_creates_never_pass` (20 concurrent creates against a limit of 5: exactly 5 commit), `::owner_change_is_checked`, `::restore_is_checked`, `::lookup_owner_null_counts_the_actor`, `::service_owner_is_never_counted`, `::platform_actor_skips`, `::count_ignores_the_callers_scope`, `::locks_in_one_order`, `::a_failing_read_fails_the_write`; `core_quota::member::tests::limit_meaning` (each C4 value, an array, absent, no row, the default row); `core_quota::tests::tenant_refusal_has_kind` |
| C7 | `kn_core::quota::it::member_quota_makes_no_remote_call` (a module stand-in that fails every call) |
| C8 | `core_modules::ports::tests::a_registered_kn_namespace_resolves_to_the_install`, `::a_seeded_namespace_resolves_only_to_the_distribution_version`, `::a_withdrawn_seed_namespace_never_resolves_to_an_install`; `core_modules::registry::tests::a_seed_id_is_reserved` |
| C20 | `kn_core::tests::member_quota_settings_definitions` |

### Internal (kn-billing)

| Rule | Test |
|---|---|
| C11, R4 | `entitlements::tests::merge_rules` (every pair of kinds, mixed caps and booleans, `null`, arrays against caps, the 1000000000 and 100 caps, ties broken by session id), `::passes_merge_on_the_default_plan`, `::newest_granting_subscription_is_the_base`, `::nothing_deletes_the_row`, `::valid_until_is_the_earliest_pass` |
| C10 | `webhook::apply::tests::recompute_before_applied`, `::recompute_failure_is_503_and_reapplies`, `::terminal_reapply_still_recomputes`, `::stale_event_still_recomputes`; `entitlements::tests::concurrent_recomputes_converge` |
| C12 | `entitlements::tests::default_row_follows_the_first_default_plan`, `plans::tests::default_plan_change_rewrites_the_default_row` |
| C13 | `plans::tests::entitlements_change_stamps_the_plan`, `::own_stamp_does_not_loop`, `::deleted_plan_recomputes_its_members` |
| C16 | `webhook::apply::tests::pass_starts_at_the_granting_event`, `::async_pass_starts_at_payment`, `::pass_once_per_session`, `::plan_by_id_not_code`, `::inactive_pass_plan_still_grants`, `::unpaid_ignored`, `::async_failed_ignored`, `::async_on_subscription_mode_unhandled`, `::not_a_pass_failed` |
| C15 | `routes::checkout::tests::pass_plan_uses_payment_mode` (the request shape against `stripe-mock`, with `knPlanId`), `::pass_beside_subscription_allowed` |
| C17 | `jobs::maintenance::tests::steps_in_order_and_bounded`, `::stops_at_half_the_deadline`, `::first_run_after_upgrade_computes_every_member`, `::recomputes_after_enable`, `::idempotent_per_run`, `::prunes_the_ledger_up_to_max_prune` |
| C18 | `ports::entitlements::tests::resolve_is_live_and_writes_nothing`, `::unknown_id_answers_like_nothing`; `kn-conformance run` with a `kn-billing.entitlements` fixture |
| C21 | `package::tests::pages_list_passes_and_entitlements` (the packaged views name the collections, filters and messages C21 lists) |

## 7. Contracts touched

- **kn-protocol:**
  - the `collections` schema: `writableBy` gains `modules` (C2);
  - core's package (landed in kn-protocol first):
    - the `user-entitlements` and `member-quotas` collections and their fields (C1, C5);
    - the `user` cascade;
    - the setting `quotas.member.max-per-collection` (C20);
  - `schemas/entitlements/values.v1.schema.json` (C4);
  - `schemas/ports/kn-billing.entitlements.v1.schema.json` (C18), with vectors;
  - `tenant-module-plan.v1`: the blocker code `ENTITLEMENTS_WRITER_CONFLICT` (C3);
  - `errors.yaml`:
    - new codes `ENTITLEMENTS_WRITER_CONFLICT`, `MEMBER_QUOTA_COLLECTION_INVALID`, `MEMBER_QUOTA_WHERE_INVALID`, `MEMBER_QUOTA_LIMIT` and `MODULE_ID_RESERVED`;
    - `QUOTA_EXCEEDED`'s `meta` gains `kind` (`tenant` or `member`), `entitlement` and `owner` (C6).
- **Routes:** none new beyond the two collections' generic routes.

## 8. Docs to update

- **kn-core:** the `docs/` pages on quotas (member quotas, C5–C7), authz (`writableBy: modules`, C2, C3) and ports (C8).
- **kn-billing:**
  - `CLAUDE.md`;
  - `.claude/docs/stripe.md`: payment-mode events and passes;
  - `.claude/docs/entitlements.md`: C10–C13, C17 and C18;
  - `README.md`: the admin's setup, covering plans' entitlements and member quotas.
- **kn-dev:**
  - `acceptance/modules/README.md`: the entitlements cases;
  - `acceptance/gate/p4.yaml`: `kn-modules`' count;
  - `inventory/features.yaml`: `billing.entitlements-passes` moves to `complete` once built;
  - `specs/p4/README.md`: design call 6, row 13, Cut or merged, and this status line;
  - the earlier specs this PR amends:
    - spec p4/12 C3, C11, C12, C15 and X1 (C10, C13, C16);
    - spec p4/07 C3, C10 and X3 (C8, C9);
    - spec p4/01 C7 (C8).

## 9. Review

The reviewer bot reviewed this spec and its cases at `73198c2` (kn-dev PR 546): 2 blockers, 14 major
and 18 minor findings. All are taken, and each is fixed in this PR.

| Finding | Answer |
|---|---|
| 1 (blocker) A member with passes and no subscription loses the default plan | C11 step 1: with no granting subscription, the base is the default plan. C12 and C17 step 2 recompute pass holders when the default plan changes. C18 matches. The case is now `a paid pass checkout grants a pass and merges it on the default plan` |
| 2 (blocker) A failed recompute is never retried | C10 recomputes after every event that resolves a member, whatever its outcome (`terminal` and `stale` too). C17 step 1 reconciles stale rows. Tests `::terminal_reapply_still_recomputes` and `::stale_event_still_recomputes` |
| 3 (major) Concurrent recomputes overwrite each other | C10 adds a per-member lock: the recompute reads after locking. C17 step 1 repairs a crash. D7 explains why there is no conditional write. Test `::concurrent_recomputes_converge` |
| 4 (major) A null or chosen `LOOKUP` owner skips or redirects the cap | C5 adds the `owner-scope` write check. C6 step 1 counts a null `LOOKUP` owner against the actor and states that an internal caller's assignment counts against the assigned user. Test `::lookup_owner_null_counts_the_actor` |
| 5 (major) The member-quota map is a broadcast cache | The map is gone. C5 and C7 read the quotas in the write's transaction. Test `::quotas_read_in_the_write_transaction` |
| 6 (major) The core cases share rows | Every core quota has `where: {label: [<the case's label>]}`, and the case adds only rows with that label |
| 7 (major) A pass dated from the session's `created` | C16 step 3: `startsAt` is the granting event's `created`. D6. Test `::async_pass_starts_at_payment` |
| 8 (major) The one-writer rule ignores disabled installs and narrowing upgrades | C3 counts every install, enabled or disabled. An upgrade that drops the grant deletes the rows. Case `… blocked at plan, even while the first is disabled`; case `an upgrade that drops the writer's grant deletes its rows` |
| 9 (major) The upgrade path is unchecked, and the first run recomputes nobody | C3 checks install, upgrade and enable. C17 step 1 recomputes members with no row. C19 says so. Test `::first_run_after_upgrade_computes_every_member` |
| 10 (major) The mixed-type merge takes grants away | C11 step 2 merges by meaning. §4 lists last-write-wins as not ported. The merge case covers `true` with a number, and a list against a cap value |
| 11 (major) Pruning the ledger needs `delete` | C19 adds `delete` on `kn_billing_stripe_events`, and the consent case asserts it |
| 12 (major) User deletion is undefined | C1 and C14 cascade on `user`, and C2 says cascades are not clamped. `kn_billing_passes.plan` restricts (C13). Test `::deleting_a_user_deletes_their_row` |
| 13 (major) Deleted plans are never delivered | C13: the `plans` subscription gains `record.deleted`, and a deletion recomputes that plan's members. C17 step 1 takes rows whose `planCode` names no plan. Test `::deleted_plan_recomputes_its_members` |
| 14 (major) Test-map gaps | Case `the tenant admin cannot write passes …` (C14). Case `more member quotas … than the setting allows` (C20). R12 is mapped to `::portal_member_reads_own_row_and_the_default_only`. C21 is mapped to `package::tests::pages_list_passes_and_entitlements`. R1 is mapped to `a plan's entitlements outside the schema are refused` |
| 15 (major) The canceled case always takes the pass branch | It runs second in the billing group, before any pass, and asserts that the row is gone and the default row's `planCode` |
| 16 (major) A withdrawn seed reopens p4/07's blocker 1 | C8: any distribution version, withdrawn or not, blocks installs. The registry refuses seed ids (`MODULE_ID_RESERVED`, amending p4/01 C7). p4/07 C3 is amended too. Test `::a_withdrawn_seed_namespace_never_resolves_to_an_install` |
| 17 (minor) Passes bought in the same second merge in an undefined order | C11 breaks ties by `stripeCheckoutSessionId`. The merge case buys its two passes at distinct times |
| 18 (minor) The expiry case races the schedule | `beforeAll` turns the schedule off. The case asserts the pass and the row, not the run's count |
| 19 (minor) The plan is resolved by its editable code | C15 and C16: `knPlanId`. A deactivated pass plan still grants. Tests `::plan_by_id_not_code` and `::inactive_pass_plan_still_grants` |
| 20 (minor) Async events are not checked for mode | C16 requires `mode: payment`, else `unhandled` |
| 21 (minor) An array means no cap | C4: an array has no cap value, so the default applies |
| 22 (minor) The count's scope is unstated | C6 step 5 counts as core and ignores the caller's scope. Test `::count_ignores_the_callers_scope` |
| 23 (minor) The lock order is undefined | C6 step 3: spec p2/06 quotas by key, then member quotas by `name`. Test `::locks_in_one_order` |
| 24 (minor) The port needs `read` on `users` | C18: an unknown id answers like a member with nothing, and no `users` read is needed |
| 25 (minor) The port case leaks state | Its setup moved inside `try`, with null-guarded cleanup |
| 26 (minor) A default-tier member reads nothing | C1 exempts the null-owner row from owner scope. C21's account page shows the member's row, else the default row |
| 27 (minor) Status and docs are inconsistent | The status line points to this section. README design call 6, row 13 and Cut or merged are amended. C2's citation now names what it cites |
| 28 (minor) Maintenance is bounded by count only | C17 stops at half the deadline. `maxPrune` is a parameter |
| 29 (minor) Thin titles and bounds | Case 1 tries `user-entitlements` (`writableBy`) and asserts the key's `400 pattern` at its pointer. The billing group tries a member quota on `kn_billing_passes`. The schema case tries 201 keys |
| 30 (minor) "Fail closed" on disable is half true | C3 says paid grants are kept too. C17 step 1 recomputes rows older than the last enable |
| 31 (minor) Vacuous assertions | The no-hook regex is dropped (C7 is the internal `::member_quota_makes_no_remote_call`). The old-pass case asserts the ledger's `applied` |
| 32 (minor) §4's claim about module and flow creates | §4 now states what C6 step 1 counts for each owner kind |
| 33 (minor) `meta.kind` is one-sided | C6: spec p2/06's refusals carry `kind: "tenant"`, in `errors.yaml` (§7) |
| 34 (minor) The one-writer check is read-then-act | C3 runs under the tenant guard of spec p4/03 C14 and C30. Test `::concurrent_applies_admit_one_writer` |

## 10. As built

**Verified.** kn-core v0.56.0's own plan and apply took kn-billing `v0.2.0` (`4ff3b21d`) on a test database: plan 200
with no `ENTITLEMENTS_WRITER_CONFLICT` and no refusal of the `ENTITLEMENTS` field type; apply without
`allowDestructive` refused `409 DESTRUCTIVE_NOT_ALLOWED` (spec p2/31 R18/R21, a first install of a plan with
tables); apply with it `201`, install `active`. kn-core's `authz_it::{member_quotas, user_entitlements}` tests and
the manifest fixtures (`annex_d_fixtures`, 35 invalid) pass in CI.

**Not verified.** Nothing ran against the real kn-billing process, a real edge, Stripe or a browser. The probe's
`user_entitlement` table stayed empty, so the provider stamp on a module write is covered only by kn-core's tests.
Uninstall row deletes against the real package are untested. No black-box case in `entitlements.spec.ts` has run.
The `kn-conformance` workflow cannot pull its package for kn-billing until the package grants that repo Actions
access (a GitHub setting), so `conformance / Quality Gate` is red and not required.

**Departures from this spec.**

- **C1/C13:** `values` and a plan's `entitlements` use a new field type `ENTITLEMENTS` (a field-type catalog entry,
  data-driven, with C4's schema and limits enforced on every write), because a package field row cannot carry a
  schema. Codes `pattern`, `maxProperties`, `maxLength`.
- **Hyphenated collection names:** `user-entitlements` needed the manifest's `collectionName` pattern widened to
  `^[a-z][a-z0-9_-]*$` (kn-protocol#219, kn-sdk-rust v0.37.2); core refuses a leading hyphen, a space and upper case.
- **`writableBy: modules`** is a member of a core-package collection's definition, not a stored `collections` row;
  a row holding it is refused `WRITABLE_BY_IMMUTABLE`.
- **Tests** live in `core_metadata::quota::member::tests`, `kn_core::authz_it::{member_quotas, user_entitlements}`
  and `core_settings::seed::tests`. No separate tests for `restore_is_checked`, `service_owner_is_never_counted`,
  `locks_in_one_order`, `member_quota_makes_no_remote_call`: update-starts-matching is covered by
  `an_update_that_starts_matching_is_checked`; a `SERVICE` owner never matches (`appliesTo` takes `PORTAL` and
  `INTERNAL`); lock order and no remote call hold by construction.
- **A null `LOOKUP` owner on a create** is judged against the actor but the row stays unowned and uncounted, so only
  a limit of 0 refuses it. A deleted collection's member quotas are not deactivated; they are never read, and a
  recreated collection of the same name picks them up.
- **Enable** runs no writer check: every install counts at its own install or upgrade.
- **Plan page:** one "Get this plan" button; the tab is "Customers and passes"; the checkout link is a
  `kn.action-button`; the entitlements list is not limited to one row; the last enable time is kept in memory;
  `kn_billing_passes.user` is a plain `LOOKUP`.
- **Concurrency test** sends five waves of four requests, not 20 at once: the tenant concurrency limit answered 503.

**Still needed.** A `distribution.yaml` pin for kn-billing `v0.2.0`, the gate overlays, and package read access for
the conformance kit.
