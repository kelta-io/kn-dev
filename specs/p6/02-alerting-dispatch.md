# P6.02 — kn-alerting: ingest, matching and dispatch

> **Status:** ✅ Built 2026-11-20: kelta-io/kn-dev#720 (C6 and C21, kn-sdk-rust `v0.42.0` by
> kelta-io/kn-dev#734), kelta-io/kn-alerting#2 (the module, release `v0.2.0`) and kelta-io/kn-dev#732
> (the suites and the docs); see "As built" below §6. The suites first run at slice 11's gate.
> 🟡 Spec drafted 2026-11-19. Approved as written under Craig's standing approval of
> 2026-11-19: he approved the Phase 6 slice list, and Q2–Q4 as recommended ("Yes, as
> recommended", `specs/p6/README.md` → Decisions). Q4 is applied here: email only. §5 holds no
> product question; it reports the channel counts Q4 asked for.
> **Security paths:** kn-alerting's own list gains the ingest route and the dispatcher (C22).
> Three kn-dev security paths change, each a narrow amendment this slice needs:
> - kn-edge `crates/kn-edge-core/src/pipeline.rs` and kn-core `crates/kn-core/src/module_routes.rs`
>   (C6: a connected app's machine token may call a module route; a module's own principal still
>   may not);
> - kn-sdk-rust `crates/kn-module/` (C21: a conditional update with `If-Match`).
>
> The PRs that build them wait for Craig's review (CLAUDE.md rule 10). This spec PR touches no
> security path.
> **Repos:** kn-alerting (C1–C20), kn-edge and kn-core (C6), kn-sdk-rust (C21, released with
> `sdk-release.yml` before kn-alerting bumps its tag), kn-dev (`acceptance/tenant-modules/`, inventory)
> · **Extractor session:** the p6/02 extractor session, 2026-11-19 · **Implementer session:** must
> be a different session.
> **Reference:** `kelta-io/kelta` at `59f778dc9ad44e75049b04952a10b3c9cac960ae`. Trust the code at
> that SHA over any doc. It shows the jobs, not the shapes: Java compatibility is dropped (Craig,
> 2026-11-02). Kelta Next read at kn-dev `b5071c73`.

Reference paths are relative to the `kelta-io/kelta` checkout:

- `W/` = `kelta-worker/src/main/java/io/kelta/worker/`
- `AV/` = `W/service/availability/`
- `MIG/` = `kelta-worker/src/main/resources/db/migration/`
- `ARCH/` = `.claude/docs/specs/_archive/consumer-alerting/`

Spec p6/01 ("01") fixes the five collections this slice reads and writes. Its terms are used as
defined there: target, member, watch, slot, episode, alert, delivery. "Spec p4/NN" and "spec
p5/NN" are earlier slices, and their terms are used as defined there: install, consent,
principal, port, broker, module route, module job, module event, connected app, machine token.
The Phase 6 README's design calls 2, 3, 4, 6 and 7 apply.

## 1. Scope

Inventory row: `alerting.availability-matcher`.

External pollers watch booking systems. Each poller reports what it saw: a slot of a target is
open or closed. When a slot goes from closed to open, every member whose live watch matches it
hears about it within seconds, once per opening, on the channels they chose and their plan allows.
Tenant flows learn about each opening that alerted someone.

This slice adds that path to kn-alerting:

- **Ingest.** Pollers post batches of observations to a module route, `POST
  /{slug}/modules/kn-alerting/observation-batches`, with a connected app's `client_credentials`
  token (spec p5/08) that holds the route's permission. There is no NATS subject (README design
  call 3).
- **Episodes.** A slot's closed→open change starts an episode, decided by a conditional write on
  the slot record, so two writers can never both see the same opening.
- **Matching.** An opening is matched against the target's live watches, page by page, and each
  match writes one alert per watch, slot and episode, with one pending delivery per channel,
  before anything is sent.
- **Dispatch.** Pending deliveries are claimed in bounded batches, gated by the member's
  entitlements when kn-billing is installed, and sent through `kn-notify.send`. A send that fails
  is retried and never removes its alert.
- **Summaries.** Each opening that alerted at least one member publishes the module event
  `kn-alerting.slot-opened`, which tenant flows start on.

The work runs in two places, with the same code and the same claims: right after an ingest answers
(so a small opening alerts in seconds), and in the module job `kn-alerting.fan-out`, scheduled every
minute, which finishes large openings and retries what failed.

**Gate suites:** this slice moves none. Its black-box cases are in
`acceptance/tenant-modules/kn-alerting/ingest.spec.ts` and `dispatch.spec.ts` (`forSlice('p6/02')`),
beside 01's. They skip without `KN_ALERTING_URL` (01 C15). Slice 11 adds them to
`acceptance/gate/p6.yaml`.

### Production usage (read 2026-11-19, aggregates only)

Read-only aggregates from the reference's production database, in one `BEGIN READ ONLY`
transaction: counts only, no tenant identifiers, as `inventory/gen/rowcounts.py` reads them.

**Deliveries per channel** (README Q4):

| Channel | Last 30 days | Last 90 days | All time (first 2026-08-09, last 2026-09-27) |
|---|---:|---:|---:|
| email | 0 | 132 | 347 |
| push | 0 | 96 | 281 |
| SMS | 0 | 0 | 0 |
| webhook | 0 | 0 | 0 |

Every delivery is `SENT`; none `FAILED` or `PENDING`, and none carries an error.

| Fact | Count |
|---|---|
| Tenants using alerting | 1 |
| Alerts | 347 (0 in 30 days, 132 in 90 days) |
| Episodes that alerted | 347; at most 1 alert per episode |
| Distinct slots alerted | 323 (so 24 openings were a slot reopening) |
| Watches ever alerted | 3; 1 watch exists today, on 1 target |
| Deliveries per alert | at most 2 (email and push) |
| Busiest day | 30 alerts; 12.4 a day on average over 28 active days |
| Slots (`availability_state`) | 2,131: 1,573 open, 558 closed; on 13 targets; at most 1,417 on one target |
| Slot activity | 25 slots seen in the last 24 hours; 483 slots last changed within 30 days |

Pollers still report every day; alerts stopped when the members who used them deleted their
watches. The volume is small. The design still bounds every step, because one target holds more
than 1,400 slots and the reference's own finding is that its fan-out is unbounded past about
10,000 watches on a target.

### Terms

| Term | Meaning |
|---|---|
| observation | One poller report: a slot of a target, open or closed, at a time. Not stored. |
| opening | An observation that starts an episode: the slot was closed or unknown, and is now open. |
| poller | A tenant's machine client that posts observations, as a connected app (spec p5/08). |
| fan-out | Matching one opening's watches and sending its deliveries. |
| run | One pass of the fan-out: inline after an ingest, or one `kn-alerting.fan-out` job run. |
| claim | A delivery stamped by a run, by a conditional write, so no other run sends it meanwhile. |

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | An observation names a source, the target's external id in that source, a slot key, a status (open or closed), an optional window and quantity, and when the poller saw it. One missing the source, target id, slot key or a valid status is not acted on. | `AV/AvailabilityEvent.java:31-62`; `W/listener/AvailabilityEventListener.java:111-135` |
| R2 | An observation of a target the tenant has not registered is dropped quietly: pollers cover more than one tenant registers. It is not an error. | `AV/AvailabilityMatchService.java:125-132` |
| R3 | A slot's state is one record per target and slot key. A closed→open change, or a first sighting that is already open, starts a new episode. Open→open keeps the episode, and a close ends it. `lastChangeAt` moves only when the status changes. Raw observations are not stored. | `W/repository/AvailabilityStateRepository.java:62-122` |
| R4 | Only an opening is matched. Every other observation stops after the state write: "the volume killer". | `AvailabilityMatchService.java:142-151` |
| R5 | The candidates are the target's watches that are active and not past `expiresAt`. | `AvailabilityMatchService.java:159-177`; `W/repository/WatchRepository.java:52-60` |
| R6 | A watch's date window matches a slot window that overlaps it, both ends inclusive. An absent bound is open, a slot with one date is that day, and a slot with no dates passes. A watch's `quantity` is met when the slot reports at least that many, or reports none. | `AV/WatchCriteria.java:152-180` |
| R7 | One alert per watch, slot and episode, enforced by a unique key and written before any send. A repeated observation, a redelivery or two concurrent workers produce no second alert. A member hears again after the slot closes and reopens. | `AvailabilityMatchService.java:186-191`; `ARCH/4-availability-matcher.md` §3 step 4 |
| R8 | A watch alerted for a slot within the last 30 minutes gets no alert for a new episode of the same slot: a flapping slot does not spam. | `AvailabilityMatchService.java:178-185` (`suppression-minutes`, default 30) |
| R9 | A delivery is recorded as pending, per channel, before its send. One channel failing does not stop the others, and a failed send never rolls back the alert. | `AV/AlertDispatchService.java:124-156` |
| R10 | The channels sent are the watch's channels allowed by the member's plan. Without an answer about the plan, free channels are sent and paid ones never are. | `AlertDispatchService.java:71-84, 209-235` |
| R11 | Email uses a tenant-editable template with the target's name, the slot key and the window. A member with no email address gets a failed delivery, not a send. | `AlertDispatchService.java:185-194, 292-314` |
| R12 | After the fan-out, a compact summary of the opening reaches tenant flows: target, source, slot, window and the count of matched watches, with no member identity. A summary failure never fails an alert. It is published only when at least one alert was written. | `AvailabilityEventListener.java:24-27, 88-104, 137-166` |
| R13 | Two members watching one target are both alerted for one opening. | `ARCH/4-availability-matcher.md` §6 (harness) |
| R14 | Sending a delivery is safe to repeat: a retry after a crash must not send the member a second mail. | `AlertDispatchService.java:32-36`; `ARCH/4-availability-matcher.md` (landing notes) |
| R15 | One tenant's observations never reach another tenant's targets, watches or alerts. | `MIG/V179__watch_model.sql` (RLS); `AvailabilityEventListener.java:168-171` |
| R16 | An inactive target never alerts (01 R2). | 01 R2 |
| R17 | A member reads the alerts and deliveries of their own watch only, and a watch's alerts and deliveries go with it (01 R11, R13; their cases are this slice's, 01 §6). | 01 R11, R13, R14 |

## 3. Deliberate changes

### The module, widened

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **The manifest and package grow** (01 C1 said this slice widens the consent; an upgrade shows the widening, spec p4/03 C25).<br><br>**Manifest:**<br>- `permissions.objects`: read on `kn_alerting_targets` and `kn_alerting_watches`; read, create and edit on `kn_alerting_slots`, `kn_alerting_alerts` and `kn_alerting_deliveries`; read on `users`, with field grants (spec p4/02 C15a) that leave only `email`, `status` and `locale` visible. `permissions.system` stays `[]`.<br>- `jobs`: `fan-out` (`runtime: http`, `timeoutMs: 120000`).<br>- `requires`: `kn-notify.send` v1 (required) and `kn-billing.entitlements` v1 (`optional: true`).<br>- `egress`: none. The module calls only the platform.<br><br>**Package** (new files beside 01's):<br>- `module-routes.json` (C2);<br>- `records/permissions.json`: `KN_ALERTING__INGEST` ("Report availability to kn-alerting"), `setupGrade: false`;<br>- `records/job-types.json` and `records/scheduled-jobs.json` (C9);<br>- `records/event-types.json` (C13);<br>- `records/message-templates.json` (C12);<br>- `module-settings.json` (C15).<br><br>The upgrade from 01's version is not destructive: it adds fields (C17) and rows, and drops nothing. | yes (consent) | Consent names exactly what the module uses (spec p4/12 C3). The field grants keep a member's other profile data out of the module |
| C2 | **The ingest route.** `module-routes.json` holds one route: key `observation-batches`, `POST /observation-batches`, `auth: required`, `permission: KN_ALERTING__INGEST`, `kind: http`, `timeoutMs: 30000`, `maxBodyBytes: 262144`. The public URL is `{platform.public-base-url}/{slug}/modules/kn-alerting/observation-batches`.<br><br>**Body** (JSON:API, `application/vnd.api+json`):<br>`{"data": {"type": "observation-batches", "attributes": {"observations": [ … ]}}}`, with 1 to `ingest.max-observations` items (C15, default 100). Each item is closed:<br>- `source`: required, `^[a-z0-9][a-z0-9._-]{0,49}$` (01 C2's pattern);<br>- `externalId`: required, 1–200 characters;<br>- `slotKey`: required, 1–200 characters;<br>- `status`: required, `open` or `closed`;<br>- `windowStart`, `windowEnd`: optional `YYYY-MM-DD` dates; `windowEnd` before `windowStart` is refused;<br>- `quantity`: optional integer, 0 or more;<br>- `observedAt`: required, RFC 3339, at most 5 minutes after the module's clock.<br><br>**Answer** `201` (no `Location`, nothing stored under the id; `Cache-Control: no-store` is the platform's, spec p4/06 C11): `{"data": {"type": "observation-batches", "id": <UUIDv7>, "attributes": {"results": [{"outcome", "slot"}]}}}`, one result per item, in order. `outcome` is one of `opened`, `closed`, `unchanged`, `stale`, `unknown-target` or `inactive-target`; `slot` is the slot record's id, or `null` for an unknown target.<br><br>**Refusals,** in order, each a JSON:API error document, with nothing applied: a caller that is not a `SERVICE` user (`caller.userType`), `403 ALERTING_MACHINE_ONLY`; a body that is not the document above, `400` with `source.pointer` at each problem (`/data/attributes/observations/3/slotKey`), constraint codes as the platform's; more items than the setting, `400 maxItems`. The route's permission, the caller's tenant and the body cap are checked by the edge and core first (spec p4/06 C10, C13).<br><br>The JSON Schema is kn-alerting's `module/schemas/observation-batch.v1.schema.json`. Pollers read it there, and the route's tests check against it. | yes | R1, R15. A batch makes one HTTPS call per poll cycle, not one per slot. The source is in the body, not a subject segment, and the tenant is the route's, so a poller cannot write another tenant's slots: its token is the tenant's (C6). Strict refusal replaces the reference's silent drop: a malformed report is a poller bug its operator must see, while an unknown target is data and passes (R2). Dates replace instants, because the slot's window is `DATE` (01 C4) and the reference compared calendar dates in UTC anyway |
| C3 | **Each observation, in order.** For each item:<br>1. **Target.** `GET /api/kn_alerting_targets?filter[source][eq]=…&filter[externalId][eq]=…` as the principal (one lookup per distinct pair in the batch). None: `unknown-target`, nothing written. `active: false`: the slot is still written (step 2), the outcome is `inactive-target`, and no opening is matched.<br>2. **Slot,** by C5.<br>3. **Opening.** An `opened` slot of an active target is queued for the inline run (C9).<br><br>The answer goes out once every item's slot write is done. A write that fails with a transient error (`429`, `5xx`, timeout) fails the whole batch with `503 ALERTING_UNAVAILABLE` and `Retry-After`. The items already written stay written: a repeat of the batch answers `unchanged` for them (C5). | yes | R2, R4, R16. An inactive target keeps its state, so reactivating it does not alert on a slot that was open all along |
| C4 | **No other ingest.** The module has no NATS subject, no queue group and no public webhook. A poller is a connected app (spec p5/08): the tenant's admin creates the app with `grantTypes: [client_credentials]`, `scopes: [api]` and `permissions.system: [KN_ALERTING__INGEST]`, and gives the poller its client id and secret. kn-alerting's `README.md` shows the steps. The app needs no object grant: the module writes the slots as its own principal. An admin gives an app only what they hold (spec p5/08 C4), so the admin's profile takes `KN_ALERTING__INGEST` first; a module's permission is grantable on a built-in profile too, the System Administrator included (spec p2/04 C5 as amended, Craig 2026-12-13; DB test `authz_it::module_installs::a_module_permission_is_granted_on_a_built_in_profile`). | yes | README design call 3. The app's grants are exactly the route; revoking the app or its secret stops the poller (spec p5/08 C21) |
| C4a | **A poller asks which targets are watched** (amendment 2026-12-27, security; kn-alerting 0.4.0). `GET /watched-targets?source=<source>`: key `watched-targets`, `auth: required`, `permission: KN_ALERTING__INGEST`, `kind: http`, `timeoutMs: 30000`.<br><br>**Caller:** only `caller.userType` `SERVICE`, as C2; any other is `403 ALERTING_MACHINE_ONLY` before any platform request.<br>**Query:** exactly one `source`, of C2's pattern; a missing, repeated or malformed one, or any other parameter, is `400`.<br>**Answer:** `200`, `Cache-Control: no-store`, `{"data": {"type": "watched-targets", "id": "<source>", "attributes": {"externalIds": ["…"]}}}`: the distinct external ids, ascending, of the active targets of `source` with at least one watch whose `status` is `active` and whose `expiresAt` is unset or after now. A source with none, or an unknown one, is an empty list. It holds no member, watch id or count.<br><br>**Complete or an error.** The module lists the active watches as its principal, 200 a page, with their targets included, on the records API's cursor pages (`page[after]`, sort `createdAt,id`; spec ops/db-query-load C1–C4). An offset page would skip a watch when an earlier one is deleted between pages; a cursor page does not. So a watch that is active from the start of the call to its end is always counted. A failed page, a row without a readable target or expiry, or no time left is an error, never a shorter list: `503 ALERTING_UNAVAILABLE` with `Retry-After` for a transient one, else `500 ALERTING_REFUSED`. The route's 30 s bounds the whole read. A poller treats every error as "unknown" and polls as if everything were watched.<br><br>**Why a route.** The watches are owner-scoped, so a machine app that lists them gets an empty list, which looks like "no one is watching". Letting an app read them whole would hand it every member's watches (01 C3), and `ownerCustodian` is refused to service profiles for that reason. This aggregate is not a records read the caller could make, which is the recorded exception to kn-alerting's rule against routes that reimplement one. | yes (new) | Demand-driven polling: a poller spends its requests on what members watch |

### Episodes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C5 | **The slot write decides the edge with a conditional write** (amends 01 C4's "one conditional upsert": the records API has no upsert).<br><br>The module reads the slot with `GET /api/kn_alerting_slots?filter[target][eq]=…&filter[slotKey][eq]=…`, keeping its `meta.etag`.<br><br>- **No slot:** `POST` one with `status`, `windowStart`, `windowEnd`, `quantity`, `lastSeenAt` and `lastChangeAt` set to `observedAt`, and for `open` a new `episode` (UUIDv7). The outcome is `opened` for `open`, `closed` for `closed`. A `409` on the unique `(target, slotKey)` means another writer created it first: read again and apply the next case.<br>- **A slot:** if `observedAt` is earlier than its `lastSeenAt`, the outcome is `stale` and nothing is written. Else the new state is computed: `closed`→`open` mints a new `episode` and is `opened`; `open`→`closed` keeps the episode for history and is `closed`; the same status is `unchanged`. `lastChangeAt` moves to `observedAt` only on a status change. The module `PATCH`es with `If-Match` (C21). A `409 STALE_WRITE` means another writer changed it: read again and recompute, at most 3 times, then fail the batch with `503 ALERTING_UNAVAILABLE`.<br>- **Write coalescing:** an `unchanged` observation whose window and quantity are unchanged writes only when `lastSeenAt` is older than `slots.seen-write-seconds` (C15, default 300). Otherwise nothing is written.<br><br>Only the writer whose conditional write made the `closed`→`open` change gets `opened`, so one opening is matched once whatever the concurrency. | yes (admins read slots) | R3, R4, R7. The reference got the same guarantee from one `INSERT … ON CONFLICT … RETURNING`. Optimistic concurrency on the record gives it through the public API, as design call 4 requires. The stale check is new: a delayed retry from a poller must not close a slot that has since reopened. Coalescing keeps a poller that reports every open slot every minute from writing 1,400 records a minute for nothing |

### Matching

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C6 | **A connected app's machine token may call a module route** (amends spec p4/06 C10 and C13 (1); kn-edge and kn-core security paths).<br><br>**Today** the edge refuses every `auth_method` `service` token on a module route (`service-module-route`), and core refuses every `amr` `service` assertion. A machine token is `auth_method` `service` (spec p5/08 C12), so no poller could reach the ingest route.<br><br>**The new rule.** What both refusals protect is that a module never reaches another module except through a consented port. So:<br>- the edge refuses a `service` token on a module route only when its `client_id` is `kn-module-host` (a module's principal token, spec p4/02 C21); the refusal reason stays `service-module-route`;<br>- core's step (1) refuses a `service` assertion only when its `sub` is the principal of one of the tenant's installs, read in step (4)'s transaction; a delegated assertion stays refused;<br>- a connected app's principal is then checked like any caller: `API_ACCESS` and the route's permission, from its `permissions` (spec p5/08 C13). | yes | README design call 3 names a machine token as the poller's credential. The change admits only the principals an admin created for an app and bound by its grants; a module's principal is refused exactly as before |
| C7 | **Matching an opening.** A run lists the target's watches with `filter[target][eq]=<id>&filter[status][eq]=active`, sorted by `id`, `fanout.page-size` at a time (C15, default 200). For each watch, in the module:<br>1. `expiresAt` set and not after now: skip (R5);<br>2. the date window (R6): with `d1` the slot's `windowStart` or else `windowEnd`, and `d2` its `windowEnd` or else `windowStart`, a watch with `dateStart` after `d2`, or `dateEnd` before `d1`, is skipped; a slot with neither date passes;<br>3. `quantity` set, and the slot's `quantity` set and smaller: skip (R6);<br>4. `minDuration` set, and the slot has a date with `d2 − d1 + 1` days fewer than it (`d1`, `d2` as in step 2, so a one-date slot is one day): skip (new, C7a);<br>5. the flap guard (R8): an alert of this watch with the same `slotKey` created within `match.reopen-quiet-minutes` (C15, default 30; 0 turns it off): skip;<br>6. else write the alert (C8).<br><br>**C7a.** `minDuration` is matched as whole days of the slot's window. The reference parsed and stored it but never compared it (`WatchCriteria.java` has no use of it in `overlaps` or `satisfiesQuantity`): a reference bug fixed, so it is in the parity report. 0 prod watches set it (01 §1). | yes | R5, R6, R8, R13. Paging bounds each request; the criteria are typed fields (01 C3), so a filter in the module cannot drift from a stored shape. Who may see a watch is not the module's question: it reads as its principal, with read on watches by consent (README design call 4) |
| C7b | **The module reads and writes its own owner-scoped collections whole** (kn-core amendment, 2026-12-13; core-authz security path). C7 lists every active watch of a target, and C8 writes alerts and deliveries owned by each watch's member, but `kn_alerting_watches`, `_alerts` and `_deliveries` are `ownerScope: ALL` (01 C3, C5, C6), and a `SERVICE` principal is decided like an `INTERNAL` one (spec p2/25 R18): without an exempting permission its reads saw only rows it owned (none) and its creates were stamped to itself.<br><br>**The rule:** the owner scope of a collection a module's package created (`package_resource` `module:<id>`, ownership `CREATED`) does not narrow that module's install principals. Its consented object grants still decide each action; every other caller, a delegated side included, stays scoped. For the same reason spec p2/25 C24's reference check treats such a collection as unscoped for its custodian: an alert's required `watch` names a member's watch the module may only read, and is not refused (C24 asks for the target in the writer's edit scope only to keep a caller from hanging rows on another owner's record). No setup-grade permission (`VIEW_ALL_DATA`, `MODIFY_ALL_DATA`) is asked for: those open every collection. | yes | Design call 4 ("it reads as its principal, with read on watches by consent") assumed this; the gate's first full dispatch run showed `matched: 1, alerts: 0`. Compiled as the collection's `custodians` in its owner forbid and its create scope (`core_authz::compiler`, `loader::MODULE_CREATED`) |
| C8 | **The alert, then its deliveries, before any send.** For a match the run `POST`s `kn_alerting_alerts` with `watch`, `member` (the watch's), `slotKey`, `episode`, `windowStart`, `windowEnd` and `quantity`. A `409` on the unique `(watch, slotKey, episode)` means it exists: the run reads it and goes on. Then, for each value of the watch's `channels`, it `POST`s `kn_alerting_deliveries` with `alert`, `member`, `channel` and `status: pending`; a `409` on `(alert, channel)` means it exists.<br><br>**Progress on the slot** (fields of C17): after each page the run writes `matchCursor`, the last watch id done, with `If-Match`. After the last page it publishes the summary (C13), then writes `matchedEpisode` = `episode` and clears `matchCursor`. A run that finds an `open` slot whose `matchedEpisode` differs from its `episode` resumes after `matchCursor`. A crash at any point leaves work a later run finishes, and every write it repeats is a `409` it reads past. A slot that closes before matching ends is still matched for its episode: the member hears of an opening that happened. | yes | R7, R9, R14. The unique keys of 01 C5 and C6 make every write idempotent, so resuming needs no lock. The reference lost an opening if the worker died between the state write and the alert insert |
| C9 | **Where the fan-out runs, and its bounds.**<br><br>- **The job type** `kn-alerting.fan-out` (`records/job-types.json`): `owner: module:kn-alerting`, `runsAs: system`, `scopes: ["tenant"]`, `parametersSchema` `{}` (closed), `outputSchema` `{matched, alerts, sent, skipped, failed, retrying}` (integers), `timeoutSeconds: 120`, `retry` none (the next minute is the retry).<br>- **The schedule** (`records/scheduled-jobs.json`, spec p4/04 C16): `kn-alerting.fan-out`, cron `* * * * *`, `UTC`, `overlap: skip`, active. The tenant may pause it; while paused only the inline run works.<br>- **The inline run.** After an ingest answers, the module runs the same fan-out in the background for that batch's openings, with the route call's principal token, for at most `fanout.inline-seconds` (C15, default 20) and one page per opening. What it leaves, the job finishes. The module's shutdown cancels it (`JoinSet` and `CancellationToken`); nothing is lost, since the state is in the records.<br>- **A job run** first resumes unmatched openings (`filter[status][eq]=open`, `matchedEpisode` not equal to `episode`), at most `fanout.max-pages-per-run` pages in all (C15, default 5), then dispatches (C10) until 80% of its deadline has passed. It answers `{"output": {…}}` with the counts.<br><br>Every page and every batch is bounded, so a run's size does not grow with a target's watches. A run never starts a page it cannot finish before its deadline. | yes (the job's runs are `job-runs` rows) | README row 02 and design call 7: a bounded fan-out, as a module job with a seeded schedule. The inline run keeps the job "within seconds" (README → Scope) without a second mechanism |

### Dispatch

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C10 | **Claiming and sending a batch.** A dispatch lists `kn_alerting_deliveries` with `status: pending`, `nextAttemptAt` absent or not after now, and `claimedUntil` absent or before now, oldest first, `dispatch.batch-size` at a time (C15, default 200). For each, at most `dispatch.concurrency` at once (default 8):<br>1. **Claim:** `PATCH` with `If-Match`, setting `claimedUntil` to now plus `dispatch.claim-seconds` (default 120) and `attempts` to one more. A `409` means another run has it: skip it.<br>2. **Too old:** a delivery whose alert is older than `dispatch.max-age-minutes` (default 60) becomes `failed`, `reason: expired`, unsent. A "now available" notice hours late is noise.<br>3. **Member:** `GET /api/users/{member}` (C1's fields). Not `ACTIVE`: `skipped`, `member-inactive`. No `email`: `skipped`, `no-address`.<br>4. **Entitlements** (C11).<br>5. **Send** (C12).<br>6. **Record** the outcome in one `PATCH`: `status`, `reason`, `sentAt`, `message`, `claimedUntil` cleared.<br><br>A transient outcome sets `nextAttemptAt` from `dispatch.backoff-seconds` (default `[30, 120, 600, 1800]`) by attempt, or later when the answer gives a wait, and keeps `pending`. After `dispatch.max-attempts` (default 5) it is `failed` with the last reason. A crash leaves the delivery claimed; its claim expires, and the next run takes it again. | yes (admins read deliveries) | R9, R14. The claim keeps two runs from working on one delivery. The send's idempotency key (C12) makes a repeat after a crash harmless, so the claim saves work and correctness never depends on it |
| C11 | **Entitlement gating, when the tenant sets it** (settings C15).<br><br>- `channels.entitlement-key` empty (the default): no gating; every channel the watch names is sent.<br>- Set: the module calls `kn-billing.entitlements` `resolve` with `{user: member}` through the broker (`POST /api/port-calls`, spec p4/07 C8), once per member per run.<br>&nbsp;&nbsp;- The answer's `values[<key>]` is a list: a channel in it is sent; one not in it is `skipped`, `not-entitled`.<br>&nbsp;&nbsp;- The key is absent: the channels in `channels.when-unlisted` (default `["email"]`) are sent, the rest `skipped`, `not-entitled`.<br>&nbsp;&nbsp;- No answer (`503 PORT_PROVIDER_UNAVAILABLE`, `504 PORT_TIMEOUT`, `429`; kn-billing not installed answers `no-provider`): the channels in `channels.when-unavailable` (default `["email"]`) are sent, the rest stay `pending` and retry under C10's backoff, then `failed`, `entitlements-unavailable`.<br><br>The key is the tenant's plan key (rule 0): the package names none. | yes | R10, with the reference's rule as data: a free channel is sent without an answer, and a paid one only on an affirmative entitlement. Email is the only channel now (README Q4), so both defaults name it. When push or SMS join, a tenant keeps SMS out of `when-unavailable` and `when-unlisted`, and a paid channel is never sent on a missing answer. The reference's tenant without billing got push and email ungated and SMS never (the row's finding); here the tenant decides |
| C12 | **The send is `kn-notify.send`.** Channel `email` calls the broker with `port: kn-notify.send`, `op: send`, `idempotencyKey` the delivery's id, `timeoutMs` the least of 10000 and the run's time left, and `input`:<br>`{to: <member email>, templateKey: "kn_alerting.alert", locale: <member locale, when set>, variables: {targetName, slotKey, window, windowStart, windowEnd, quantity, watch}, record: {type: "kn_alerting_alerts", id: <alert id>}}`.<br><br>`window` is `windowStart – windowEnd` in `YYYY-MM-DD`, one date when they are equal or one is absent, else the slot key.<br><br>**The template** (`records/message-templates.json`, spec p4/07 C29): key `kn_alerting.alert`, locale `en`, subject `Now available: {{targetName}}`, a text and an HTML body naming the window, `variables` schema of the seven variables (none secret), and `transactional: false` (spec p5/13 C2). kn-notify renders with strict undefined (spec p2/07 C4), and `windowStart`, `windowEnd` and `quantity` are absent for a slot without them, so the template tests an optional variable with `is defined` (`{% if quantity is defined %}`), never reads it bare. The tenant edits it like any template, and an upgrade keeps the edit.<br><br>**The answer:**<br>- `output` with `status` `QUEUED`, `SENDING` or `SENT`: `sent`, `sentAt` now, `message` the output's `id` (a replay answers the first message, so a repeat records the same);<br>- `output` with `SUPPRESSED`: `skipped`, `suppressed`;<br>- `error` `Notify.UnknownTemplate`: `failed`, `template-missing`;<br>- `error` `Notify.Invalid`: `failed`, `invalid`;<br>- `error` `Notify.LimitExceeded`: transient, `limit-exceeded`, `nextAttemptAt` after `cause` seconds;<br>- `429`, `503`, `504` from the broker: transient, `unavailable`.<br><br>`sent` means kn-notify accepted the message. Its delivery state is the email log's (`email-messages`, linked by `message`). | yes | R11, R14. kn-notify dedupes on (tenant, `Idempotency-Key`), so one delivery is one mail however often it is retried: the guarantee R14 needs. Design call 6: all mail goes through `notify.send`. An alert is mail the member can decline, so it is bulk: it carries one-click unsubscribe, and a member's unsubscribe or a bounce stops it (spec p5/13). A tenant that wants it transactional edits the template. The template is seeded, unlike the reference's, which had to exist before go-live or every delivery failed |

### Summaries

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C13 | **The module event `kn-alerting.slot-opened`** (`records/event-types.json`, spec p4/05 C20): `owner: module:kn-alerting`, `producers: ["module:kn-alerting"]`, `category: kn-alerting`, `scope: tenant`, `stream: KELTA_EVENTS`, `audit: false`, `triggerable: true`, no `readPermission`. `inputSchema` (closed):<br>`{target: {id, name, source, externalId, category}, slotKey, episode, windowStart, windowEnd, quantity, openedAt, matchedWatches}`<br>with `matchedWatches` the episode's alert count.<br><br>**Publishing.** After the last page of an opening (C8), when the episode has at least one alert, the run calls `POST /api/module-events` (spec p4/05 C22) with `data.id` the SDK's `event_id(<slot id>:<episode>, "kn-alerting.slot-opened")`, `occurredAt` the slot's `lastChangeAt`. Only a `201` lets the run write `matchedEpisode`. A failure leaves the opening unmatched, and the next run publishes again with the same id: the stream and the flow trigger dedupe it (spec p4/05 C22, p3/09 C6).<br><br>An opening that alerted no one publishes nothing. A tenant flow that wants every opening starts on the record events of `kn_alerting_slots`. | yes | R12; README row 02. Tenant flows (digests, tickers) start on a catalog event, never on a NATS subject (design call 3). Core puts the event through its outbox (rule 8). The module's own durable step is `matchedEpisode`: a summary is published or retried, never lost. No member id is in the payload |

### Limits, timeouts and observability

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C14 | **Every remote call has a deadline** (rule 8):<br>- every records and port call goes through `kn-module`'s client, whose deadline is the least of `KN_MODULE_API_TIMEOUT_MS` (bootstrap, kn-module's `api_timeout`, default 10000) and the call's time left (the route's 30 s, the job's 120 s, the inline run's `fanout.inline-seconds`);<br>- port calls also send `timeoutMs`: 10000 for `kn-notify.send`, 5000 for `kn-billing.entitlements` (their operations' own);<br>- the module calls nothing else.<br><br>The module has no database and no outbox. Its durable state is the records, and every step is keyed so a repeat is harmless: the slot's `If-Match` (C5), the alert's and the delivery's unique keys (C8), the send's idempotency key (C12) and the event's id (C13). | no | Rule 8 |
| C15 | **Settings** (`module-settings.json`, spec p4/04 C19; per install; each with its range):<br>- `ingest.max-observations` (1–500, default 100);<br>- `slots.seen-write-seconds` (0–3600, default 300);<br>- `match.reopen-quiet-minutes` (0–1440, default 30);<br>- `fanout.page-size` (10–500, default 200), `fanout.max-pages-per-run` (1–50, default 5), `fanout.inline-seconds` (0–25, default 20; 0 turns the inline run off);<br>- `dispatch.batch-size` (1–500, default 200), `dispatch.concurrency` (1–32, default 8), `dispatch.claim-seconds` (30–600, default 120), `dispatch.backoff-seconds` (1–10 integers of 1–86400, default `[30, 120, 600, 1800]`), `dispatch.max-attempts` (1–10, default 5), `dispatch.max-age-minutes` (1–1440, default 60);<br>- `channels.entitlement-key` (string, at most 100, default `""`), `channels.when-unlisted` and `channels.when-unavailable` (arrays of 01 C3's channel values, default `["email"]`).<br><br>The defaults keep one run inside the platform's limits: 200 deliveries a minute stay under `modules.ports.max-calls-per-minute` (600) with one entitlement call per member, and kn-notify's `notify.modules.max-sends-per-hour` (1000 per tenant) is met as `Notify.LimitExceeded` and retried (C12). | yes (admins) | Rule 1: every limit is data. The ranges keep a tenant from setting a run larger than its deadline |
| C16 | **Metrics, logs and traces**, with no tenant, member, address, target or slot label:<br>- `kn_alerting_observations_total{outcome}`;<br>- `kn_alerting_alerts_total`;<br>- `kn_alerting_deliveries_total{channel, status, reason}`;<br>- `kn_alerting_delivery_latency_seconds{channel}` (histogram, alert `createdAt` to `sentAt`, sent deliveries only);<br>- `kn_alerting_fanout_runs_total{kind, outcome}` (`kind` `inline` or `job`).<br><br>A log line names the batch, slot, alert or delivery id and a reason code, never an address, a body or a token. | no | The reference's latency metric is kept without its tenant tag, as spec p5/13 C22 keeps tenants out of labels. `alerting.alert-latency`'s endpoint stays `later` |

### Data and the repo

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C17 | **Fields added to 01's collections** (01 → Hand-offs allows new fields; none of 01's is renamed or retyped):<br>- `kn_alerting_slots`: `matchedEpisode` (`STRING`, max 36), `matchCursor` (`STRING`, max 36);<br>- `kn_alerting_deliveries`: `attempts` (`INTEGER`, default 0), `nextAttemptAt` (`DATETIME`), `claimedUntil` (`DATETIME`), `message` (`STRING`, max 36, the `email-messages` id).<br><br>`reason` (01 C6) holds one of: `not-entitled`, `entitlements-unavailable`, `suppressed`, `no-address`, `member-inactive`, `template-missing`, `invalid`, `limit-exceeded`, `unavailable`, `expired`. A transient code may sit on a `pending` row. The setup page's Deliveries tab (01 C10) gains the columns `attempts`, `reason` and `message`. | yes | C8, C10, C12. All are `writableBy: module` with their collections (01 C4, C6), so no member writes them |
| C18 | **01's amendment, in this PR.** 01 C4's "one conditional upsert" becomes "a conditional create or `If-Match` update" (C5), and 01's hand-offs point here. Nothing else in 01 changes. | no | One shape for both slices |
| C19 | **What members see.** Nothing new: alerts and deliveries are 01's owner-scoped collections, read through the records API. This slice writes them, so 01's deferred cases are here (R17). | yes | 01 §6 |
| C20 | **Test stand-ins.** The suite is the poller: it creates a connected app with `KN_ALERTING__INGEST`, gets a machine token and posts batches. Mail is read from the stack's Mailpit. Entitlement cases install kn-billing from `compose/modules.yaml` and set a member's plan through its records. No new service joins the stacks. | no | README design call 11: real software, no stand-in for a module's own clients |
| C21 | **`kn-module` sends `If-Match`** (kn-sdk-rust, a security path). `Platform` gains `update_if_match(collection, id, etag, document)`, which sends `If-Match` and maps `409 STALE_WRITE` to a new `ClientError::Stale`, and a helper that reads `meta.etag` from a document. Released with `sdk-release.yml` (`rust`, the next minor), and kn-alerting moves to that tag in its PR (01 C13). | yes (module authors) | C5, C8, C10 need optimistic concurrency, which the records API has and the SDK does not expose yet |
| C22 | **kn-alerting's security list** (01 C12: `.github/CODEOWNERS` in kn-alerting, each path with its reason):<br>- `/crates/kn-alerting/src/ingest/`: the route between a tenant's pollers and its slots;<br>- `/crates/kn-alerting/src/dispatch/`: entitlement gating and the sends;<br>- `/crates/kn-alerting/module/package/module-routes.json` and `/crates/kn-alerting/module/kn-module.src.json`: the route, its permission and the consent.<br><br>kn-dev's `.github/security-paths.yaml` gains nothing for kn-alerting: an out-of-tree module keeps its own list (README → Security slices). | no | Spec p4/12 C30's model |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| The NATS subject `kelta.availability.event.<tenant>.<source>`, the stream `KELTA_AVAILABILITY`, the queue group `worker-availability`, and the tenant and source read from subject segments | README design call 3: the module route (C2), with the tenant from the token's slug | `W/listener/AvailabilityEventListener.java:168-188`; `ARCH/4-availability-matcher.md` §5 |
| The trigger bridge `kelta.trigger.<tenant>.availability` and the event name `kelta.availability.matched` | The module event `kn-alerting.slot-opened` (C13) | `AvailabilityEventListener.java:142-166` |
| The synthetic injector, the `Origin` split and `synthetic` targets | `alerting.synthetic-events` stays `later` (0 requests); 01 dropped `synthetic` | `AV/SyntheticAvailabilityService.java`; `AvailabilityMatchService.java:95-140` |
| The `webhook` channel and `WebhookAlertSender` | 0 deliveries ever (§1). A tenant flow on `kn-alerting.slot-opened` with an HTTP step does the job (README → Not in Phase 6 keeps the seam) | `AV/WebhookAlertSender.java`; prod: 0 |
| Push and SMS | **Push:** [p6/14](14-browser-push-alerting.md) R17–R19 add it, and change C10 step 3, C12, C15 and C17's `reason` codes for that channel (draft, 2026-12-28). **SMS:** still not built. README Q4, decided: email first. Push was 96 deliveries in 90 days and 0 in 30; SMS was never sent. Each joins as a kn-notify slice and a new value on 01's picklists, gated by C11's settings | `AlertDispatchService.java:175-203`; §1 |
| `kelta.availability.enabled` | Disabling the install is the switch (spec p4/03 C23); pausing the schedule stops the job (C9) | `AvailabilityMatchService.java:71` |
| A watch with no channels falling back to the member's whole entitlement | 01 C3 requires at least one channel | `AlertDispatchService.java:214-221` |
| Invalid criteria alerting anyway, and the lenient parser for timestamps and legacy string-wrapped channels | Typed fields (01 C3) and a strict body (C2) cannot hold an invalid value | `AvailabilityMatchService.java:208-217`; `AlertDispatchService.java:237-263` |
| The opaque per-observation `meta` | Never stored or read by the reference: `availability_state` has no column for it | `AvailabilityEvent.java:28`; `MIG/V179__watch_model.sql` |
| `GET /api/alerts/latency` | `alerting.alert-latency` stays `later` (0 requests); C16's metric keeps the measure | `W/controller/AlertLatencyController.java` |
| The `alert_delivery.error` text | `reason` is a code (01 C6); a provider's text is untrusted and may hold an address | `AlertDispatchService.java:148-154` |
| `minDuration` stored but never matched | A reference bug, fixed by C7a and listed in the parity report | `AV/WatchCriteria.java:152-180` |

## 5. Open questions

None for Craig. Every call above is a design call this spec makes. Q4's numbers are in §1: in the
last 30 days no channel delivered anything; in 90 days email 132 and push 96; SMS and webhook never.
Q4's decision stands: email now, and push joins as `notify.push` only if the alerting tenant's
members use it at the move.

The Craig actions are reviews, not questions: the kn-dev PR for C6 and C21 (security paths), and
kn-alerting's PR (its own list, C22).

## 6. Test map

Every case runs on Kelta Next only.

### Black-box (`acceptance/tenant-modules/kn-alerting/`, `forSlice('p6/02')`)

The suites reuse 01's members, staff and admin, and create a connected app `poller` with
`client_credentials` and `permissions.system: [KN_ALERTING__INGEST]`. `beforeAll` pauses the
packaged schedule; cases that need the job run it with `POST /api/job-runs` (spec p3/01 C8), so
timing is the case's.

`ingest.spec.ts`:

| Rule | Test |
|---|---|
| C2, C4, C6 | `a poller's machine token posts a batch and gets one result per observation` |
| C6 | `a module's principal token on the ingest route is 403; a machine token without KN_ALERTING__INGEST is 403` |
| C2 | `a member's token is 403 ALERTING_MACHINE_ONLY` |
| R15, C6 | `another tenant's machine token on this tenant's route is 401` |
| R1, C2 | `a missing slotKey, an unknown status, a reversed window or a future observedAt is 400 at its pointer, and nothing is applied` |
| C2, C15 | `a batch over ingest.max-observations is 400 maxItems` |
| R2, C3 | `an unregistered target answers unknown-target and writes nothing` |
| R16, C3 | `an inactive target's slot is written, answers inactive-target and alerts no one` |
| R3, C5 | `a first open sighting is opened with an episode; a repeat is unchanged with the same episode` |
| R3, C5 | `open then closed then open is opened, closed, opened, with a new episode the second time` |
| R3, C5 | `lastChangeAt moves only when the status changes` |
| C4a | `acceptance/tenant-modules/kn-alerting/member-routes.spec.ts`: `watched-targets lists only active targets of the source with an active, unexpired watch`, `a member is refused the watched targets`, `a machine token without KN_ALERTING__INGEST is 403`, `watched targets are complete over several pages` |
| C5 | `an observation older than the slot's lastSeenAt is stale and changes nothing` |
| R7, C5 | `two concurrent batches reporting one opening give exactly one opened result` |
| C5, C15 | `an unchanged slot's lastSeenAt is written only after slots.seen-write-seconds` |

`dispatch.spec.ts`:

| Rule | Test |
|---|---|
| R4, R13, C8 | `an opening alerts every matching member once, with a pending then sent email delivery each` |
| C7b | `compiler::tests::a_custodian_is_not_owner_scoped`; DB test `authz_it::module_installs::a_module_principal_reads_every_row_of_its_owner_scoped_collection` (kn-core: it reads members' rows, creates one a member owns, and creates one whose required reference names a member's row it may only read) |
| R7, C8 | `one alert per watch, slot and episode: a repeated batch and a job run add none` |
| R7, C8 | `a reopening after a close alerts again` |
| R8, C7, C15 | `a reopening within match.reopen-quiet-minutes alerts no one; with 0 it alerts` |
| R5, C7 | `a paused watch and an expired watch are not alerted` |
| R6, C7 | `a watch's date window matches an overlapping slot inclusive at both ends, and not a disjoint one` |
| R6, C7 | `a slot without dates matches a watch with a window; a smaller quantity does not match` |
| C7a | `a slot shorter than the watch's minDuration does not match` |
| R11, C12 | `the email reaches Mailpit with the target's name and window, from the kn_alerting.alert template` |
| C12 | `an edited template is used, and the email carries one-click List-Unsubscribe` |
| R14, C10, C12 | `a delivery sent twice (a claim that expired) is one message in the email log` |
| C12 | `an unsubscribed member's delivery is skipped as suppressed` |
| R11, C10 | `a member without an email address gets a skipped no-address delivery` |
| C10 | `a delivery older than dispatch.max-age-minutes fails as expired, unsent` |
| R10, C11 | `with kn-billing installed and a channels key set, an unentitled channel is skipped as not-entitled` |
| R10, C11 | `with the key set and kn-billing not installed, when-unavailable channels are sent` |
| C11 | `with no key set, every channel the watch names is sent` |
| R12, C13 | `an opening that alerted publishes kn-alerting.slot-opened, and a flow on it starts once` |
| R12, C13 | `the event carries the target, slot, window and matchedWatches, and no member id` |
| R12, C13 | `an opening that alerted no one publishes nothing` |
| C8, C9 | `an opening of more watches than one page is finished by job runs, each alert once` |
| C9 | `with the inline run off (fanout.inline-seconds 0), the job run sends the deliveries` |
| R17 | `a member reads the alerts and deliveries of their own watch and no other's` (from 01) |
| R17 | `deleting a watch deletes its alerts and deliveries` (from 01) |
| R15 | `a second tenant's poller never alerts the first tenant's members` |
| C1 | `the upgrade from the previous release preserves targets and watches` (off, `KN_ALERTING_UPGRADE=0`, until the previous release is 0.4.0 or later: As built) |

### Internal (kn-alerting)

| Rule | Test |
|---|---|
| C2 | `ingest::body::tests::*` (every refusal at its pointer; the schema file and the parser agree on every example) |
| C4a | `watched::tests::*` (caller, query, paused and expired watches, inactive targets, other sources, pages, a failure on a later page, an unreadable row); `wins_routes::watched_targets_follow_the_cursor` (the cursor pages over HTTP) |
| C5 | `ingest::slot::tests::transition_table` (each prior state × status × time order → outcome, episode and fields written) |
| C5 | `ingest::slot::tests::stale_write_rereads_then_gives_up_after_three` |
| C7 | `fanout::criteria::tests::*` (overlap with each bound absent, single-date slots, quantity, `minDuration`, expiry at the boundary) |
| C8 | `fanout::tests::resumes_after_match_cursor`, `::a_conflict_on_alert_or_delivery_is_read_past`, `::matched_episode_only_after_publish` |
| C9 | `fanout::tests::stops_before_the_deadline`, `::inline_run_is_cancelled_on_shutdown` |
| C10 | `dispatch::tests::claim_conflict_skips`, `::backoff_by_attempt`, `::max_attempts_fails_with_last_reason` |
| C11 | `dispatch::entitlements::tests::*` (no key, listed, unlisted, unavailable, no provider; one call per member per run) |
| C12 | `dispatch::notify::tests::answer_mapping` (every output status and error), `::idempotency_key_is_the_delivery_id`; `package_shapes::the_message_template_renders_with_and_without_its_optional_variables` (kn-alerting 0.2.1) |
| C13 | `fanout::summary::tests::event_id_is_stable`, `::payload_matches_input_schema` |
| C14 | `client::tests::every_call_has_a_deadline` |
| C1, C15, C17 | `tests/package_shapes.rs` (01's test, extended: the new fields, settings with their ranges, the job type, the schedule, the event type, the template, the route) |
| C1 | `tests/contracts.rs::manifest_declares_nothing_it_does_not_use` (01's, extended) |
| C1, C2 | `kn-conformance run` with the route checks enabled (01 skipped them: no routes) |
| C16 | `metrics::tests::no_identifying_labels` |

### Internal (kn-dev)

| Rule | Test | Where |
|---|---|---|
| C6 | `pipeline::tests::a_machine_token_reaches_a_module_route`, `::a_service_token_on_a_module_route_is_refused` (kept: `client_id` `kn-module-host`) | kn-edge |
| C6 | `module_routes::tests::an_install_principal_is_refused`, `::an_app_principal_is_checked_for_the_permission` (DB test in `modules_it::routes`) | kn-core |
| C21 | `client::tests::update_if_match_sends_the_header`, `::stale_write_is_client_error_stale` | kn-sdk-rust `kn-module` |

### As built (2026-11-20)

- **C1, the upgrade case (2026-12-28).** Core requires an `idPrefix` of every collection (spec
  p10/09), and 0.4.0 is the first release that has them, so no release before it installs and
  there is no upgrade to test. The PR that pins the release after 0.4.0 sets
  `KN_ALERTING_UPGRADE=1` and adds the case to the gate's count.
- **C9, the waiting opening.** The records API cannot compare two fields, so "`matchedEpisode` not
  equal to `episode`" is not a filter. The ingest's opening write sets `matchCursor` to the nil
  UUID (an active target only), a run clears it after C13's publish together with writing
  `matchedEpisode`, and a run finds waiting openings with `filter[matchCursor][isnull]=false`, with
  no status filter: an opening whose slot closed before it was matched is still matched (its
  alerts were due when it opened). An ingest that reopens the slot with a new episode before the
  old one was matched overwrites the mark: the old episode is superseded, not matched. A job run
  reads at most 50 waiting openings, oldest `lastChangeAt` first, within
  `fanout.max-pages-per-run`.
- **C8, paging.** A page is the target's active watches with `createdAt` at or after the cursor
  watch's, oldest first; the cursor and the watches before it at the same instant are dropped, and
  the page asks for one more row to make room for the cursor. A page that holds nothing but
  watches tied with the cursor (watches created in one transaction share `createdAt`) is read
  again at once, larger, and is not counted. A deleted cursor watch restarts the opening from its
  first page; C8's unique keys make that harmless. The flap guard (C7, R8) is one alerts query
  per page (`filter[watch][in]`), not one per watch.
- **C10, the claim.** A delivery is created with `nextAttemptAt` = its creation, and a claim sets
  `nextAttemptAt` to `claimedUntil`. So one filter, `status=pending` and
  `nextAttemptAt` not after now, leaves out every delivery another run holds: the records API has
  no "absent or before" filter. A claim's `If-Match` loss is skipped; a store error after the
  claim leaves the delivery claimed until the claim expires.
- **C12.** An answer with `status: FAILED` (the mail service took the message and then gave up)
  records `failed` with `reason: unavailable`.
- **C9, the job type.** kn-protocol's `job-types` schema requires `retry`, so "retry none" is
  `retry: {maxAttempts: 1, backoffSeconds: 60}`.
- **C9, the inline run.** The route answers, then the run goes on in a task that owns the route
  call, so its token is the route call's and its requests end by the route's deadline as well as
  `fanout.inline-seconds` (at most 25 of the route's 30 s). `main()` cancels the runs after the
  module stops serving and waits 5 s for them.
- **C1, the users grants.** `permissions.fields` hides every `users` field the module does not
  mail with: `userType`, `username`, `firstName`, `lastName`, `timezone`, `profileId`,
  `managerId`, `lastLoginAt`, `loginCount`, `mfaEnabled`, `retiredAt`, `emailVerifiedAt` and
  `signupPendingUntil`. `email`, `status` and `locale` stay visible.
- **C14.** Every platform request goes through one `Store` trait over `kn-module`'s
  `PlatformClient` (kn-alerting `src/client.rs`); the unit tests run the same logic over an
  in-memory store that can fail any request.
- **C16.** The instruments are on the OpenTelemetry global meter. kn-alerting `v0.2.0` installs no
  exporter, so they are recorded only where a meter provider is set. Wiring the exporter is a
  follow-up.
- **C21, the stand-in.** `kn-module`'s `testing` platform filtered only with `eq`; kelta-io/kn-dev#720
  adds `neq`, `in`, `isnull`, `gt`, `gte`, `lt` and `lte`, so the conformance kit's job checks
  pass against a correct module. C21 ships in `kn-module` 0.42.0.
- **C22.** kn-alerting's CODEOWNERS also lists `src/ingest.rs` and `src/dispatch.rs`, the module
  files beside the two directories.

## 7. Contracts touched

- kn-alerting's own: `kn-module.src.json` (C1), `module-routes.json` (C2),
  `module/schemas/observation-batch.v1.schema.json` (C2), `module-settings.json` (C15), and the
  package records `permissions`, `job-types`, `scheduled-jobs`, `event-types`,
  `message-templates`, `collections` and `fields` (C17).
- kn-protocol: no change. The ports (`kn-notify.send`, `kn-billing.entitlements`), the broker,
  module events and module jobs are used as they are. The C6 rule change is kn-edge's and
  kn-core's behaviour, and spec p4/06's text is amended by a note in this PR.
- kn-sdk-rust `kn-module`'s public API: `update_if_match`, `ClientError::Stale` (C21).

## 8. Docs to update

- This status line; `specs/p6/README.md` row 02 (Spec column; Repos gains kn-edge, kn-core and
  kn-sdk-rust; the security-path column names C6's and C21's paths).
- Spec p6/01: C4's amendment and the hand-off note (C18). Spec p4/06: a note on C10 and C13 (1)
  pointing to C6.
- `inventory/features.yaml`: `alerting.availability-matcher`'s `why` (a module route, not an
  `ingest[]` subject) and notes (this spec). Its `status` turns green only at slice 11's gate.
- In the build PRs: kn-edge `CLAUDE.md` (the refusal), kn-core `docs/modules.md` (module routes and
  app principals), kn-sdk-rust `kn-module` docs (C21), kn-alerting `CLAUDE.md`, `README.md` (the
  poller's connected app, the settings, entitlement gating) and `.claude/docs/data-model.md` (C17).
