# P6.01 — kn-alerting: the repo, the watch model and member watches

> **Status:** ✅ Built 2026-11-20: kelta-io/kn-alerting#1 (the module, release `v0.1.0`) and
> kelta-io/kn-dev#699 (C9, the suite, the compose service and the docs); see "As built" below §6.
> The suites first run at slice 11's gate.
> 🟡 Spec drafted 2026-11-19. Approved as written under Craig's standing approval of
> 2026-11-19: he approved the Phase 6 slice list, and Q2–Q4 as recommended ("Yes, as
> recommended", `specs/p6/README.md` → Decisions). Q1 (which tenants move first) is open;
> alerting is wave 1, which the README builds first in any tenant order. §5 holds no product
> question.
> **Security paths:** one existing kn-dev path changes: kn-core `crates/core-modules/` (C9, the
> check that a packaged validation rule names one of the package's own collections). The PR that
> builds it waits for Craig's review (CLAUDE.md rule 10). Nothing in the new repo is a security
> path in this slice: it has no route, no webhook and no credential (C12). Slice 02 adds the
> ingest route to kn-alerting's own list.
> **Repos:** kn-alerting (new, C11–C14), kn-core (C9: `validation-rules` package-writable),
> kn-dev (`acceptance/tenant-modules/`, `compose/modules.yaml`, inventory) · **Extractor session:**
> the p6/01 extractor session, 2026-11-19 · **Implementer session:** must be a different session.
> **Reference:** `kelta-io/kelta` at `59f778dc9ad44e75049b04952a10b3c9cac960ae`. Trust the code at
> that SHA over any doc. It shows the jobs, not the shapes: Java compatibility is dropped (Craig,
> 2026-11-02). Kelta Next read at kn-dev `42476354`, kn-billing `9438b6f`.

Reference paths are relative to the `kelta-io/kelta` checkout:

- `W/` = `kelta-worker/src/main/java/io/kelta/worker/`
- `RC/` = `kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/`
- `MIG/` = `kelta-worker/src/main/resources/db/migration/`
- `ARCH/` = `.claude/docs/specs/_archive/consumer-alerting/`

"Spec p4/NN" and "spec p2/NN" are earlier slices, and their terms are used as defined there:
package, install, consent, principal, owner scope, `writableBy: module`, member quota, view, portal
area. The Phase 6 README's design calls 2, 3, 4 and 9 apply.

## 1. Scope

Inventory rows: `alerting.watch-model`, `alerting.member-watches`.

Today a tenant runs a consumer alerting product on Kelta. Its operator loads **targets**: things
that can become available, such as a campsite or an appointment pool, each known by its source
system and that system's id. Its **members**, usually portal users, **watch** a target, optionally
for a date window and a quantity. External pollers report availability. When a watched slot opens,
the member gets an **alert**, delivered over one or more channels. Members manage their own watches
and read their own alert history. Support staff see every member's watches and fix one for a
member.

This slice builds **kn-alerting**, a new out-of-tree repo, as a registered tenant-tier module on
`kn-module` (spec p4/10), the way kn-billing is built (spec p4/12). In this slice it is almost all
package:

- Five package collections: targets, watches, slots, alerts and deliveries (C2–C6). Slice 02's
  matcher and dispatcher write the last three, and their shapes are fixed here so that slice 02
  builds on them.
- Member watches use the **generic records API** under owner scope (spec p2/25). There is no watch
  route: a member's `GET /{slug}/api/kn_alerting_watches` lists only their own watches, and another
  member's watch answers `404` (C7).
- The member pages are seeded **portal views**, and the admin pages a setup view (C10).
- Watch caps are spec p4/13 **member quotas** on the watches collection, which the tenant sets
  (C8).
- One kn-core change: a module package may ship validation rules for its own collections (C9).

The binary serves its version files and lifecycle calls and passes `kn-conformance`. It declares
no route, job, action, subscription or credential yet. Slice 02 adds ingest, matching and
dispatch.

**Gate suites:** this slice moves none. Its black-box cases are in
`acceptance/tenant-modules/kn-alerting/watches.spec.ts` (`forSlice('p6/01')`), a new suite (README
→ Definition of done). They skip until kn-alerting runs beside the stack (C15). Slice 11 adds them
to `acceptance/gate/p6.yaml`.

### Production usage (read 2026-11-19, aggregates only)

These numbers set the design and contain no tenant data.

| Fact | Count |
|---|---|
| Tenants using alerting | 1 |
| Targets | 194 (188 active, 0 synthetic), from 5 sources |
| Watches | 1, `ACTIVE`, 1 member |
| Watches with any criteria (`dateStart`, `dateEnd`, `quantity`, `minDuration`) | 0 |
| Watches with `expiresAt` | 0 |
| Watch channels | `["email"]` on the one watch |
| Slot states (`availability_state`) | 2,131 |
| Alerts | 347 |
| Deliveries | 628: 347 email `SENT`, 281 push `SENT`; none `FAILED` or `PENDING` |
| Watches in `EXPIRED` or `FULFILLED` | 0 (nothing in the reference ever sets them, §4) |
| Member watch API | 23 requests in 30 days |

So the jobs are real but small. The criteria fields, expiry and promotion have no live use. They
stay because they are cheap typed fields that a member needs as soon as there is more than one
slot per target. Code that only they need is cut (§4).

### Terms

| Term | Meaning |
|---|---|
| target | A `kn_alerting_targets` record: one watchable thing, known by `(source, externalId)`. |
| member | The user who owns a watch. Usually a portal user, but any user may be one. |
| watch | A `kn_alerting_watches` record: a member's standing interest in one target. |
| slot | A `kn_alerting_slots` record: the last known availability of one bookable unit of a target, with its current episode. Slice 02 writes it. |
| episode | One opening of a slot: minted when a slot goes from closed to open, kept while it stays open. |
| alert | A `kn_alerting_alerts` record: the one notice a watch gets for one slot in one episode. |
| delivery | A `kn_alerting_deliveries` record: one alert sent over one channel, with its outcome. |
| staff | Internal users whose profile holds `VIEW_ALL_DATA` (reads) or `MODIFY_ALL_DATA` (writes), the platform's broader grants (spec p2/25 R2). |

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A target is identified by `(source, externalId)` within the tenant; a second target with the same pair is refused. The same `externalId` under another source is a different target. `source` and `externalId` never change once set. | `MIG/V179__watch_model.sql` (`watch_target_source_key`); `RC/model/system/ConsumerAlertingSystemCollections.java:39-61` (`addImmutableField`) |
| R2 | A target has a `name`, an optional `category`, opaque per-source `metadata` the platform never interprets, and `active`. An inactive target is not watchable and never alerts. | `ConsumerAlertingSystemCollections.java:27-61`; `W/controller/WatchController.java:228-231` |
| R3 | Targets are the operator's data: admins and flows write them; members only read them. | `ARCH/3-watch-model.md` §3 |
| R4 | A watch belongs to one member and names one target. A member creates, lists, reads, updates and deletes **only their own** watches; the owner is stamped from the caller on create. | `WatchController.java:155-317` |
| R5 | A watch that does not exist and another member's watch answer **the same `404`**, for read, update and delete, so ids cannot be probed. | `WatchController.java:56-59, 336-346` |
| R6 | Criteria: an optional date window (`dateStart`, `dateEnd`, calendar dates, inclusive at both ends, an absent bound is open), an optional `quantity` (at least 1) and an optional `minDuration` (at least 1). `dateEnd` before `dateStart` is refused at write, and so is a malformed value. No criteria means any slot of the target. | `W/service/availability/WatchCriteria.java:43-118, 183-202` |
| R7 | A watch lists the channels its member wants alerts on. | `WatchController.java:233-236`; `ConsumerAlertingSystemCollections.java:90-91` |
| R8 | A member pauses and resumes a watch. A paused watch never alerts. | `WatchController.java:296-297, 431-438`; `W/repository/Watch.java:31-36` |
| R9 | A watch may carry `expiresAt`; past it, the watch never alerts, whatever its status says. | `Watch.java:26-36`; `W/repository/WatchRepository.java:52-60` |
| R10 | A plan may cap how many **active** watches a member holds. At the cap, a create is refused with a message that names the limit. A paused watch does not count. | `WatchController.java:208-225` (`maxActiveWatches`) |
| R11 | A member reads the alert history of their own watch, and only of their own. | `WatchController.java:319-330`; `ARCH/5-portal-member-surface.md` §3 |
| R12 | Staff with the read grant list and read every member's watches, with the API's paging, filters and sorting. Staff with the write grant create, update and delete a watch **for** a named member; the watch stays that member's, and the member's cap counts it. | `WatchController.java:73-84, 160-200, 349-374`; `W/controller/SupportPermissions.java` |
| R13 | A watch's alerts and their deliveries are deleted with the watch. | `MIG/V179__watch_model.sql` (`alert_delivery_alert_id_fkey ON DELETE CASCADE`); `ARCH/3-watch-model.md` §3 |
| R14 | An alert is unique per `(watch, slot, episode)`, enforced by the database, so a member hears once per genuine opening, and again after a slot closes and reopens. | `V179__watch_model.sql` (`alert_dedupe_key`); `ARCH/3-watch-model.md` (landing notes) |
| R15 | A slot's state is one row per `(target, slot key)`, updated in place: open or closed, its episode, its window and quantity, when it was last seen and last changed. Raw poll observations are not stored. | `V179__watch_model.sql` (`availability_state`) |
| R16 | Members never write slots, alerts or deliveries; only the matcher and dispatcher do. Members read nothing of slot state. | `ARCH/3-watch-model.md` §1, §8 |
| R17 | One tenant's targets, watches and alerts never reach another tenant. | `V179__watch_model.sql` (RLS on every table) |

## 3. Deliberate changes

### The module

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **Identity.** The module is id `kn-alerting`, `tier: tenant`, runtime `http`, on `kn-module` (spec p4/10). A platform operator registers its version (spec p4/01) and a tenant admin installs it with consent (spec p4/03). One deployment serves every install.<br><br>**Manifest in this slice:** no `routes`, `actions`, `jobs`, `subscriptions`, `ports`, `credentials` or `egress`. `permissions.objects` is empty and `permissions.system` is `[]`: nothing in this slice runs as the module's principal. Slice 02 widens the consent with what its matcher and dispatcher use (create and edit on slots, alerts and deliveries; read on targets and watches), and an upgrade shows that widening (spec p4/03). The package (C2–C10) is the whole of this slice's behavior.<br><br>**First install is destructive.** The owner-scoped and `writableBy` collections are access steps, so the install sends `allowDestructive: true`, as kn-billing's does (spec p4/12 §10). | yes (consent) | README design calls 1 and 2: a module is mostly its package. Consent names only what the module uses now (spec p4/12 C3) |

### Data (the shapes slice 02 builds on)

Every collection is a package collection, `kind: data`. A field list gives the field name, its
`fieldType` and its rules. "Lookup" is `LOOKUP` (cleared when the target row is deleted) and
"master" is `MASTER_DETAIL` (required, deleted with its parent), per spec p1/08 C22.

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C2 | **`kn_alerting_targets`** (display field `name`), tenant-edited.<br><br>**Fields:**<br>- `source`: `STRING`, required, `immutable`, `^[a-z0-9][a-z0-9._-]{0,49}$`;<br>- `externalId`: `STRING`, required, `immutable`, max 200;<br>- `name`: `STRING`, required, max 255;<br>- `category`: `STRING`, max 50;<br>- `metadata`: `JSON`, default `{}`, at most 16 KiB serialized, never read by the module except to pass it on;<br>- `active`: `BOOLEAN`, default true.<br><br>`uniqueConstraints: [{fields: [source, externalId]}]` (spec p2/05), so a duplicate answers the platform's unique-violation `409`.<br><br>No owner. Members get read through a profile grant (C10); admins and flows write. Retiring a target is `active: false`. | yes | R1–R3. `source` is lower-case so a poller and an admin cannot create two targets that differ only in case |
| C3 | **`kn_alerting_watches`** (display field `id`), `ownerField: member`, `ownerScope: ALL`, `ownerScopeReads: true`.<br><br>**Fields:**<br>- `member`: lookup to `users`, the owner field; stamped with the caller when omitted (spec p2/25 R8);<br>- `target`: master to `kn_alerting_targets`, `immutable`;<br>- `dateStart`: `DATE`;<br>- `dateEnd`: `DATE`;<br>- `quantity`: `INTEGER`, minimum 1;<br>- `minDuration`: `INTEGER`, minimum 1 (whole days, the matcher's unit in slice 02);<br>- `channels`: `MULTI_PICKLIST`, values `email`, default `["email"]`, at least one value;<br>- `status`: `PICKLIST` `active` \| `paused`, required, default `active`;<br>- `expiresAt`: `DATETIME`.<br><br>A packaged validation rule `dates-in-order` refuses `dateEnd` before `dateStart` when both are set (C9). The answer is spec p2/26's `422` with `errorField: dateEnd` and the message key `module.kn-alerting.error.dates-in-order`. | yes | R4–R9, R12. Typed fields replace the reference's versioned `criteria` JSON: the collection definition is the shape, the field types check it, and the package version versions it, so a silent shape change cannot happen. `channels` holds only `email` now (README Q4, decided: email first). Slice 02's push or SMS are new picklist values, not a schema change |
| C4 | **`kn_alerting_slots`** (display field `slotKey`), `writableBy: module` (spec p4/12 C32). No owner.<br><br>**Fields:**<br>- `target`: master to `kn_alerting_targets`;<br>- `slotKey`: `STRING`, required, max 200, the poller's id of the unit within the target;<br>- `status`: `PICKLIST` `open` \| `closed`, required;<br>- `episode`: `STRING`, max 36, a UUIDv7 minted on each closed→open change; null while the slot has never opened;<br>- `windowStart`, `windowEnd`: `DATE`;<br>- `quantity`: `INTEGER`;<br>- `lastSeenAt`: `DATETIME`, required;<br>- `lastChangeAt`: `DATETIME`, required.<br><br>`uniqueConstraints: [{fields: [target, slotKey]}]`. | yes (admins read it) | R15, R16. Slice 02's episode detection writes these rows. The unique pair lets it decide the closed→open edge with one conditional write: the reference's landing note shows that read-then-write lets two workers both alert. *Amended by spec [p6/02](02-alerting-dispatch.md) C5, C18:* the records API has no upsert, so the write is a create under the unique pair or an `If-Match` update |
| C5 | **`kn_alerting_alerts`** (display field `id`), `writableBy: module`, `ownerField: member`, `ownerScope: ALL`, `ownerScopeReads: true`.<br><br>**Fields:**<br>- `watch`: master to `kn_alerting_watches`;<br>- `member`: lookup to `users`, the owner field, set by the module to the watch's member;<br>- `slotKey`: `STRING`, required, max 200;<br>- `episode`: `STRING`, required, max 36;<br>- `windowStart`, `windowEnd`: `DATE`;<br>- `quantity`: `INTEGER`.<br><br>`uniqueConstraints: [{fields: [watch, slotKey, episode]}]`. `createdAt` is the alert's time. | yes | R11, R13, R14. The owner field is on the alert itself, because owner scope reads a field of the row: a member's `filter[watch]=<id>` list is then scoped by the platform, not by the module. `slotKey` and `episode` are copied, not a lookup to the slot, so the dedupe key survives a slot row's deletion. A member's delete of their watch cascades to its alerts and deliveries although they are `writableBy: module`: a core cascade is not a caller's write and is not clamped (spec p4/13 C2). If kn-core clamps a cascade into a `writableBy: module` collection, the implementer fixes that in kn-core (`crates/core-authz/`, a security path) and records it here |
| C6 | **`kn_alerting_deliveries`** (display field `channel`), `writableBy: module`, `ownerField: member`, `ownerScope: ALL`, `ownerScopeReads: true`.<br><br>**Fields:**<br>- `alert`: master to `kn_alerting_alerts`;<br>- `member`: lookup to `users`, the owner field, the alert's member;<br>- `channel`: `PICKLIST`, values `email` (slice 02 may add values), required;<br>- `status`: `PICKLIST` `pending` \| `sent` \| `failed` \| `skipped`, required, default `pending`;<br>- `sentAt`: `DATETIME`;<br>- `reason`: `STRING`, max 64, a code, never a provider's text or a payload.<br><br>`uniqueConstraints: [{fields: [alert, channel]}]`. | yes | R11, R13. `skipped` records a delivery the dispatcher decided not to send (an unentitled channel, a suppressed address), which the reference left as a missing row. Slice 02 owns the codes in `reason` and may add fields; it changes none of these |
| C7 | **Member watches are the records API, under owner scope.** There is no `/watches` route. With the grants of C10:<br><br>- a member's `GET /{slug}/api/kn_alerting_watches` lists only their rows; totals count only those (spec p2/25 R3);<br>- a member's create stamps `member` with the caller; a different `member` answers `400 OWNER_MISMATCH` and writes nothing (R8 there); changing or clearing it answers `400 OWNER_IMMUTABLE` (R9 there);<br>- another member's watch answers `404 NOT_FOUND` on get, update and delete, as a missing one does, also with a stale or matching `If-Match` (R5 there);<br>- staff holding `VIEW_ALL_DATA` read every watch and still get `404` writing another's (R6 there); staff holding `MODIFY_ALL_DATA` create a watch with `member` set to the member, update and delete it (R10 there); the row stays the member's;<br>- a member reads alert history with `GET /{slug}/api/kn_alerting_alerts?filter[watch]=<id>` and deliveries with `filter[alert]`, scoped the same way; `include=deliveries` works on the alert list (spec p2/03);<br>- a change to `target` answers the platform's immutable-field `400`;<br>- `status` takes only `active` and `paused`, so a member cannot set a platform state.<br><br>The tenant's own client apps call these routes with a portal user's token from the headless sign-in (spec p5/11). Porting the tenant's frontend from `/api/watches` is the tenant's Phase 7 move (CLAUDE.md rule 2). | yes | R4, R5, R11, R12 with no module code on the path. README design call 4: who sees what is core's rule, never a module's filter. Today a static route reimplements scoping in Java, beside a generic route that needed the same guard |
| C8 | **The active-watch cap is a member quota** (spec p4/13 C5, C6). The package ships no quota row and names no entitlement key (rule 0: the key is the tenant's, in its plans). A tenant that sells caps creates one `member-quotas` row: `collection: kn_alerting_watches`, `entitlement: <its plan key>`, `where: {status: [active]}`, `appliesTo` (`["PORTAL"]` by default), a `default` and an optional `message`. Core enforces it inside the write's transaction:<br><br>- a create or resume over the cap answers `409 QUOTA_EXCEEDED` with `meta.kind: member`, `limit`, `used` and `owner`;<br>- a paused watch does not count, and pausing never fails;<br>- a staff create for a member counts against that member (spec p4/13 C6 step 1).<br><br>Lowering a cap removes nothing. The setup page lists the rows naming this collection (C10). | yes | R10 with no module code. The reference pre-checked in the controller and enforced in billing's hook, outside the write's transaction, so concurrent creates could pass the cap |
| C9 | **A module package may ship validation rules for its own collections** (kn-core).<br><br>- `validation-rules` gains `moduleWrite: user` (spec p4/03 C7): a packaged rule is written as the consenting admin, like a packaged view.<br>- **Confinement:** a packaged rule's `collectionId` must name a collection the same package creates. Otherwise the plan refuses it at the row's pointer with `meta.collection`. If `fields` already has this check, the rule reuses its code; else the code is a new `MODULE_COLLECTION_NOT_OWN` in kn-protocol's `errors.yaml`. This check is in `crates/core-modules/` (a security path).<br>- An uninstall removes an unedited packaged rule like any `CREATED` row (spec p4/03 C27). A tenant may deactivate it, and the edit survives an upgrade (provenance).<br><br>kn-alerting ships one rule, on `kn_alerting_watches`: name `dates-in-order`, `errorConditionFormula` `AND(NOT(ISBLANK(dateStart)), NOT(ISBLANK(dateEnd)), dateEnd < dateStart)` in spec p2/16's grammar, `errorField: dateEnd`, `errorMessage` the copy key's text, `evaluateOn` create and update. | yes | R6. A field constraint checks one value, and spec p2/16 has no dotted navigation, so a cross-field rule needs a rule row. Packaged rules are a generic need: every module whose records have related fields has one. Confinement keeps a module from refusing writes to collections it does not own |

### UI

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C10 | **Pages are packaged views** (spec p4/08 C13: names under `kn-alerting.`, paths under `/m/kn-alerting`, copy as `module.kn-alerting.*` messages; spec p5/10 C16: area `portal`). Catalog blocks only, no bundle (README design call 9).<br><br>**Member pages**, area `portal`, routes with no permission (the data grants decide):<br>- **`kn-alerting.watches`** (`/m/kn-alerting/watches`): a `kn.record-list` of `kn_alerting_watches` with the fixed filter `member eq {$user: id}`, columns `target`, `dateStart`, `dateEnd`, `quantity`, `status`, `expiresAt`, and a "New watch" link. A row opens `kn-alerting.watch`.<br>- **`kn-alerting.watch-new`** (`/m/kn-alerting/watches/new`): a `kn.record-form` with `target`, `dateStart`, `dateEnd`, `quantity`, `minDuration`, `channels` and `expiresAt`. `member` is not on the form: the platform stamps it.<br>- **`kn-alerting.watch`** (`/m/kn-alerting/watches/:id`): a `kn.record-detail` with edit and delete, and a `kn.record-list` of `kn_alerting_alerts` with `watch eq {$route: id}`, newest first, columns `createdAt`, `slotKey`, `windowStart`, `windowEnd`.<br>- **`kn-alerting.targets`** (`/m/kn-alerting/targets`): a `kn.record-list` of `kn_alerting_targets` with the fixed filter `active eq true`, columns `name`, `category`, `source`, searchable by `name`. A row opens the target's detail, which links to the new-watch form.<br><br>The fixed `member` filter is for staff, whom `ownerScope: ALL` does not narrow when they hold `VIEW_ALL_DATA`. A portal member is narrowed by owner scope either way. The tenant links the pages from a `portal` menu item (menus are the tenant's layout, spec p4/08 C13).<br><br>**The setup page** `kn-alerting.setup` (`/m/kn-alerting/setup`, area `setup`, `setupCategory: extensions`, permission `VIEW_SETUP`): a `kn.setup-tabs` view with these tabs:<br>1. **Targets:** list, detail, new and edit, as setup routes `kn-alerting.setup.target`, `.target-new` and `.target-edit`.<br>2. **Watches:** every watch, filterable by `member`, `target` and `status`. Detail and edit are routes `kn-alerting.setup.watch` and `.watch-edit`, so support staff with `MODIFY_ALL_DATA` fix a member's watch.<br>3. **Alerts:** read-only, newest first.<br>4. **Deliveries:** read-only, filterable by `status` and `channel`.<br>5. **Slots:** read-only, filterable by `target` and `status`.<br>6. **Watch caps:** a `kn.record-list` of `member-quotas` with `collection eq kn_alerting_watches`, linking to core's member quota editor.<br><br>**Grants the tenant makes** (the install grants no profile anything, spec p4/03), listed in kn-alerting's `README.md`:<br>- the members' profile (`Portal User`, or the tenant's own): read on `kn_alerting_targets`; read, create, edit and delete on `kn_alerting_watches`; read on `kn_alerting_alerts` and `kn_alerting_deliveries`; none on `kn_alerting_slots`; and read on `collections`, `fields` and `field-types`, which the record blocks read for each collection's definition (a `PORTAL` caller reads nothing its profile holds no grant for, spec p2/25, while an `INTERNAL` one reads a collection with no grant row);<br>- the operators' profiles: read, create, edit and delete on `kn_alerting_targets`; read on the other four; `VIEW_ALL_DATA` for support reads and `MODIFY_ALL_DATA` for support writes.<br><br>**Copy:** every label and the rule message `module.kn-alerting.error.dates-in-order` in the package's `ui-messages`. | yes | R4, R11, R12 as data the tenant edits in the builder. Today's member pages lived in the tenant's own frontend, and admins used generic record pages |

### The repo and its delivery

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C11 | **`kelta-io/kn-alerting`**, private, created by the implementer with `gh repo create kelta-io/kn-alerting --private` before the first PR, with kn-billing's settings: default branch `main`, squash merge only, auto-merge allowed, delete branch on merge. The `protect-main` ruleset requires `ci / Quality Gate` and `conformance / Quality Gate`. The licence is kn-billing's. | no | README → Each module: an out-of-tree tenant module repo |
| C12 | **Layout**, kn-billing's (spec p4/12 C28):<br><br>- `Cargo.toml`: a workspace, edition 2024, `[workspace.lints]` with `unsafe_code = "forbid"`; `rust-toolchain.toml` and `deny.toml` as kn-dev's.<br>- `crates/kn-alerting/`: the library and the binary `kn-alerting`, with `config.rs` (`kn_alerting::Config::from_env`, rule 6: `kn-module`'s `ModuleConfig` and nothing else in this slice) and `main.rs` (explicit wiring: the SDK's version files, lifecycle and health).<br>- `crates/kn-alerting/module/kn-module.src.json` and `module/package/` (`package.json`, `records/collections.json`, `fields.json`, `validation-rules.json`, `ui-views.json`, `ui-routes.json`, `ui-messages.json`), embedded at build and packed at startup.<br>- `crates/kn-alerting/tests/protocol/`, the kn-protocol schemas the package tests read, copied with a `SOURCE` file naming the kn-dev commit, as kn-billing's.<br>- `kn-conformance.json`.<br>- `Dockerfile`: a static musl binary on distroless, as kn-billing's.<br>- `CLAUDE.md`, linking kn-dev's guide and this spec; `.claude/docs/data-model.md` (C2–C6 and what slice 02 writes); `README.md` (install, grants, watch caps).<br>- `.github/CODEOWNERS`: `/.github/` only in this slice. Slice 02 adds its ingest route's paths, and their kn-dev rule 10 entry. | no | The worked example of an out-of-tree tenant module (spec p4/12). Nothing security-relevant runs in the module yet |
| C13 | **SDK tags.** The crates are `kn-module`, `kn-config`, `kn-jose` and `kn-conformance` from the mirror `kelta-io/kn-sdk-rust`, all at **one tag**, the latest release: `v0.40.0` today (kn-dev tag `sdk-rust/v0.40.0`), the tag kn-billing uses. A later slice that needs an SDK change ships it in kn-dev, releases it with `sdk-release.yml`, and bumps the tag here in its own PR (CLAUDE.md → Releases). | no | One SDK version across the module repos |
| C14 | **CI**, kn-billing's (spec p4/12 C29, as built):<br><br>- `.github/workflows/ci.yml` calls `kelta-io/kn-dev/.github/workflows/rust-ci.yml@main` with `image: true`, `image-push: tags`, triggers `pull_request`, `push` to `main` and tags `v*`, and `permissions: {contents: read, packages: write}`. A `v*` tag pushes `ghcr.io/kelta-io/kn-alerting:<version>` and `:<sha>`.<br>- `.github/workflows/conformance.yml` builds `:conformance-<sha>` and calls `kelta-io/kn-dev/.github/workflows/module-conformance.yml@main` against it, as kn-billing's does.<br>- Jobs run on the shared `kelta-io` runner sizes, as kn-billing's.<br>- Secret `KN_DEPLOY_KEYS`: a read-only deploy key of the mirror `kelta-io/kn-sdk-rust`.<br>- kn-dev gains the additive secret `KN_ALERTING_DEPLOY_KEY` (a read-only deploy key of kn-alerting), as `KN_BILLING_DEPLOY_KEY`, so `distribution.py` and the stacks read the repo.<br>- The `kn-conformance` package grants `kelta-io/kn-alerting` Actions read access (a GitHub UI step, Craig's; kn-billing needed the same).<br>- Releases: `vX.Y.Z` tags after a merge. `distribution.yaml` gains the service `kn-alerting` (tag, commit, image digest) at its first release. | no | CLAUDE.md → Releases: a module builds on released SDK tags and is pinned in `distribution.yaml` |
| C15 | **kn-alerting beside the test stacks.** `compose/modules.yaml` gains a `kn-alerting` service built from its repo's git context (`KN_DEV_ALERTING_REF`, the latest tag), on the stack's network, with its own port on `127.0.0.1:${KN_DEV_ALERTING_PORT:-8092}`, and the module fixture's proxy path `/kn-alerting`, as kn-billing's (`.claude/docs/stacks.md` → The module services). The suite registers and installs the version in `beforeAll` and uninstalls it with `removeData` in `afterAll`. Its cases skip without `KN_ALERTING_URL`. Slice 11 puts it in the Phase 6 gate overlays. | no | Black-box cases need the real module; one stack per session (worker limits) |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `GET/POST/PATCH/DELETE /api/watches`, `/api/watches/{id}/alerts` and the `watches` gateway static route | The records API under owner scope does every job (C7) | `WatchController.java`; prod: 23 requests in 30 days, one member |
| `GET /api/watches/{id}/alerts` answering an `alertCount` | Reference bug: it counts the member's **watches** in the watch's status, not alerts (`countByMemberAndStatus`). C7's alert list is the history R11 asks for. A bug fixed, so it is in C7 and the parity report | `WatchController.java:319-330` |
| Target **promotion** (create a target from `source` + `externalId` on a watch create, `kelta.watch.promotable-sources`) | Off by default and unset in prod; every target was loaded by the operator. A tenant that wants members to add targets grants them create on targets, or runs a flow | `WatchController.java:476-573`; prod config: no `promotable-sources` |
| The versioned `criteria` JSON (`v`), its lenient parser and the legacy string-wrapped rows | Typed fields (C3); 0 prod watches carry criteria | `WatchCriteria.java:43-100, 106-118`; prod: 0 |
| Statuses `EXPIRED` and `FULFILLED` and `expireDue` | Nothing sets them: `expireDue` has no caller, and no code writes `FULFILLED`. Expiry is judged from `expiresAt` at match time, which the reference already did (R9). A watch's status is the member's choice only (C3) | `WatchRepository.java:78-97`; `Watch.java:26-36`; prod: 0 such rows |
| Channel intersection at create (drop unentitled channels, `422` when none remain) | Entitlements gate the **send** (slice 02, README row 02). A create cannot be checked against them without module code on the write path, which design call 4 rules out. A member's choice of an unentitled channel records `skipped` deliveries (C6) | `WatchController.java:393-427`; `alerting.availability-matcher` notes |
| The `maxActiveWatches` and `channels` entitlement keys and the "SMS is billable" rule as platform names | Rule 0: they are a tenant's plan keys (spec p4/13 §4). C8's member quota names the tenant's key | `WatchController.java:93-96`; `W/service/availability/AlertDispatchService.java:73-90` |
| `watch_target.synthetic` and the synthetic event injector | `alerting.synthetic-events` stays `later` (0 requests); 0 synthetic targets in prod | `MIG/V219__watch_target_synthetic.sql`; prod: 0 |
| Re-pointing a watch at another target | `target` is immutable (C3): a new watch is the same job, and the dedupe key stays per watch | `WatchController.java:275-286` |
| A target delete refused while watches exist (`NO ACTION`) | Retiring is `active: false`, which keeps every watch and stops alerts. A delete deletes the target's watches, alerts and slots with it (master, C3, C4). Owner scope judges the cascade whole (spec p2/25 → Cascades), so only staff holding `MODIFY_ALL_DATA` delete a watched target; anyone else gets `403` | `MIG/V179__watch_model.sql` (`watch_target_id_fkey`) |
| The `alert` suppression-window index (`idx_alert_suppression`) | No reference query uses a time window beyond the dedupe key; slice 02 adds an index if its matcher needs one | `W/repository/AlertRepository.java:72-83` |
| A webhook alert channel (`webhook`) | Not in the reference's delivery table check (`push`, `email`, `sms`) and 0 deliveries. Slice 02 decides channels | `AlertDispatchService.java:49-66`; `V179__watch_model.sql` |
| Portal self-signup | Spec p5/11 (headless portal) built it | `ARCH/5-portal-member-surface.md` |

## 5. Open questions

None for Craig. Every call above is a design call this spec makes. The one Craig action is not a
product question: granting `kelta-io/kn-alerting` read access to the `kn-conformance` package
(C14), as for kn-billing.

### Hand-offs to slice 02

Spec [p6/02](02-alerting-dispatch.md) builds on these, and adds fields to slots and deliveries (its C17).

- **What 02 writes:** `kn_alerting_slots` (C4), `kn_alerting_alerts` (C5) and
  `kn_alerting_deliveries` (C6), as the module's principal, after widening the consent (C1).
- **What 02 reads:** active targets (C2), and the watches of a target with `status: active` and
  `expiresAt` null or in the future (C3, R8, R9).
- **Keys 02 relies on:** the slot's unique `(target, slotKey)` for the closed→open edge, and the
  alert's unique `(watch, slotKey, episode)` written before any send (README row 02).
- **What 02 may add:** picklist values on `channels` and `deliveries.channel` (push, SMS, after
  README Q4's follow-ups), `reason` codes, indexes, and new fields. Renaming or retyping a field
  here is a change to this spec.

## 6. Test map

Every case runs on Kelta Next only.

### Black-box (`acceptance/tenant-modules/kn-alerting/watches.spec.ts`, `forSlice('p6/01')`)

The suite creates two portal members (`MEMBER_A`, `MEMBER_B`, each with a PAT, spec p2/25 design
call 8) on a profile with C10's member grants, a staff user holding `VIEW_ALL_DATA` only, and an
admin holding `MODIFY_ALL_DATA`.

| Rule | Test |
|---|---|
| C1 | `the install plan creates the five collections, and its consent asks for exactly p6/02's grants, job and route` (the version under test is p6/02's, whose C1 widens this consent) |
| C1 | `the first install needs allowDestructive and then applies` |
| R1, C2 | `a second target with the same source and externalId is refused; another source is allowed` |
| R1, C2 | `a target's source and externalId cannot be changed` |
| R3, C10 | `a member reads targets and cannot create, edit or delete one` |
| R4, C7 | `a member's watch is stamped as theirs, and their list holds only their watches` |
| R5, C7 | `another member's watch answers 404 on get, update and delete, also with If-Match` |
| R4, C7 | `a member cannot create a watch for another member or reassign one` |
| R6, C3, C9 | `dateEnd before dateStart is refused by the dates-in-order rule; equal dates pass` |
| R6, C3 | `a quantity or minDuration below 1, or a malformed date, is refused` |
| R7, C3 | `a watch defaults to the email channel and refuses an unknown one` |
| R8, C3 | `a member pauses and resumes a watch; any other status is refused` |
| C3 | `a watch's target cannot be changed` |
| R12, C7 | `staff with VIEW_ALL_DATA list every member's watches and get 404 writing one` |
| R12, C7 | `an admin with MODIFY_ALL_DATA creates and edits a watch for a member, and it stays the member's` |
| R10, C8 | `a member quota on active watches refuses the create over the cap with QUOTA_EXCEEDED` |
| R10, C8 | `a paused watch does not count, and resuming over the cap is refused` |
| R10, C8 | `a watch an admin creates for a member counts against that member` |
| R16, C4–C6 | `no caller but the module writes slots, alerts or deliveries, MODIFY_ALL_DATA included` |
| R16, C10 | `a member reads no slot` |
| R13, C3 | `deleting a target needs MODIFY_ALL_DATA over its watches; then its watches go with it` |
| R17 | `a second tenant with kn-alerting installed sees none of the first tenant's targets or watches` |
| C9 | `a package rule on a collection the package does not create is refused at plan` (a test package of the module fixture) |
| C9 | `uninstall removes the unedited dates-in-order rule; a deactivated one survives an upgrade` |
| C10 | `(browser) a portal member lists their watches, creates one from a target and pauses it` |
| C10 | `(browser) a portal member sees only portal pages; the setup page needs VIEW_SETUP` |
| C10 | `(browser) the setup page shows targets, watches and the watch caps of the collection` |

R11 and R14 need alerts, which only slice 02's matcher writes. Their black-box cases are slice 02's
(`a member reads the alerts and deliveries of their own watch and no other's`, `one alert per
watch, slot and episode`, `deleting a watch deletes its alerts and deliveries`), on the shapes
fixed here.

### Internal (kn-alerting)

| Rule | Test |
|---|---|
| C2–C6 | `tests/package_schemas.rs`: every package file validates against kn-protocol's config type schemas (the copy under `tests/protocol/`) |
| C2–C6 | `tests/package_shapes.rs::collections_are_the_specs` (each collection's fields, types, owner, `writableBy` and unique constraints equal §3, so a drift is a test failure, not a silent change for slice 02) |
| C10 | `tests/view_catalog.rs`: every view uses catalog blocks only, every name and path is in the module's namespace, every message key exists |
| C9 | `tests/package_shapes.rs::the_rule_names_only_own_collections` |
| C1 | `tests/contracts.rs::manifest_declares_nothing_it_does_not_use` |
| C1, C12 | `kn-conformance run` against kn-alerting, in `conformance.yml` (`version.ui` and the route checks `skipped`: no UI bundle, no routes) and in process in `tests/conformance.rs` |
| C12 | `config::tests::unknown_variable_refused` |

### Internal (kn-core)

| Rule | Test |
|---|---|
| C9 | `core_modules::plan::tests::packaged_rule_names_an_own_collection` (own collection passes; a tenant collection, a system collection and another module's collection are refused at the row's pointer) |
| C9 | `core_modules::package::tests::validation_rules_have_module_write` |
| C9 | DB test `authz_it::module_installs::a_packaged_validation_rule_refuses_and_uninstalls` (applied as the admin; refuses the bad write with `422`; removed at uninstall; a tenant deactivation survives an upgrade) |

### As built (2026-11-19)

- **C9.** The blocker is `MODULE_COLLECTION_NOT_OWN` (`fields` had no code to reuse), in
  kn-protocol `errors.yaml` `findings` and kn-core `docs/errors.md`. Like the other packaged-row
  blockers (`MODULE_TEMPLATE_KEY_NOT_OWN`), it has no manifest `pointer`: it names the row by
  `meta.type`, `meta.key` and `meta.file`, plus `meta.collection`. It is `plan::packaged_rules`,
  run beside the template check in `installs::api`. A rule on another collection also meets the
  engine's `REFERENCE_UNRESOLVED` for its formula's fields; the confinement blocker is reported
  besides it.
- **C3.** Core's field validation has no size limit for a `JSON` value and no minimum item count
  for a `MULTI_PICKLIST`, and `required` refuses only `null`. So `metadata`'s 16 KiB limit and
  `channels`' "at least one value" are not enforced by the platform. Slice 02's dispatcher treats
  an empty `channels` as no delivery (kn-alerting `.claude/docs/data-model.md`).
- **C2–C6.** Since 0.4.0 every collection has an `idPrefix` (spec p10/09), and each but
  `kn_alerting_watches`, which has no text of its own, a `displayFieldId`: a reference to a target
  shows its name.
- **C10.** `kn.setup-tabs` takes at most 4 tabs, so the setup page has 4: Targets, Watches,
  Activity (alerts, deliveries and slots, one list each) and Watch caps. `kn.record-form` shows the
  collection's fields and cannot leave one out, so the new-watch form shows `member`, which the
  platform stamps when it is left empty. Portal copy uses the message area `app`: `ui-messages`
  has no `portal` area.
- **C12.** `Config` holds `ModuleConfig` and `KN_ALERTING_STATE_DIR` (the SDK's file install
  store, as kn-billing's). The package sits in `crates/kn-alerting/module/package/records/`, as
  kn-billing's. CODEOWNERS lists `/.github/` only; kn-alerting's CLAUDE.md names its security
  paths (none besides `/.github/` in this slice).
- **C14.** kn-alerting's `deny.toml` ignores `RUSTSEC-2026-0543` (chrono, through Cedar in the
  dev-dependency `kn-conformance`), as kn-dev's does.
- **C15.** kn-alerting's port is `${KN_DEV_ALERTING_PORT:-8093}`: `kn-module-stub` holds 8092.
  The service is in its own compose profile `tenant-modules`, so no Phase 4 gate overlay starts
  it. Its default ref is `v0.1.0`, the first tag.
- **§6.** The suite (`acceptance/tenant-modules/`, 27 cases) is typechecked in CI's acceptance
  matrix and has not yet run against a stack; its first live run is with kn-alerting `v0.1.0`
  under the `tenant-modules` profile, and slice 11 adds it to the Phase 6 gate. Both C9 cases use test packages
  that the module fixture serves, because an upgrade needs a second version. The kn-core DB test
  `authz_it::module_installs::validation_rules::a_packaged_validation_rule_refuses_and_uninstalls`
  passes.
- **C14, distribution.** `distribution.yaml` pins only the modules whose image a gate overlay reads
  (`scripts/distribution.py`). No gate overlay starts kn-alerting yet, so its pin lands with slice
  11, which adds it to the Phase 6 gate overlays.

## 7. Contracts touched

- kn-core `metadata/system/collections/validation-rules.json`: `moduleWrite: user`. The generated
  `docs/system-collections.md` and any schema that carries `moduleWrite` follow (`KN_UPDATE_DOCS=1`).
- kn-protocol `errors.yaml`: `MODULE_COLLECTION_NOT_OWN`, only if `fields` has no such code to
  reuse (C9).
- No OpenAPI path, event type or AsyncAPI change: watches use the generic records API.
- kn-alerting's own: `kn-module.src.json` and its package (C12).

## 8. Docs to update

- This status line; `specs/p6/README.md`'s Spec column for 01; the README's security-path column
  for 01 (C9 touches `crates/core-modules/`).
- `inventory/features.yaml`: `alerting.watch-model` and `alerting.member-watches` notes name this
  spec. Their `status` turns green only at slice 11's gate (README → The gate).
- kn-core `docs/modules.md` → Installs: packaged validation rules and their confinement;
  `.claude/docs/` of kn-core if it lists the `moduleWrite` types.
- kn-dev `.claude/docs/stacks.md` → The module services: kn-alerting (C15);
  `.claude/docs/acceptance.md`: the new suite `acceptance/tenant-modules/`.
- kn-alerting `CLAUDE.md`, `README.md`, `.claude/docs/data-model.md` (C12).
