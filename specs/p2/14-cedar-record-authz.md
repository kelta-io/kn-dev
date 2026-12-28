# P2.14 — Tenant Cedar compiler and record authorization

> **Status:** ✅ Built (Phase 2; gated: `reports/p2-parity.md` records the gate as passed on
> both topologies, 2026-11-11, and the inventory rows `core.authz.policy-sync` and
> `core.authz.record-authz` are `complete`). Spec approved by Craig, 2026-11-02; independent
> security review clarified the revision, principal-binding and follower-health rules below. The
> compiler and record checks are in `kn-core/crates/core-authz`. Amended 2026-12-02: Core's
> backstop refreshes in place (amendment below; built in #938).
> **Security slice:** kn-core `crates/core-authz/**`, kn-edge authorization and internal clients,
> kn-protocol authorization contracts. The Phase 2 green-CI merge exception does not waive
> independent spec review. Craig approved the recommended design; merge only after the security
> review follow-up and every required check are green.
> **Repos:** kn-core, kn-edge, kn-protocol, kn-dev · **Extractor session:** parallel
> `authz_spec` agent, 2026-11-02 · **Security reviewer:** `authz_security_review`, same date.
> **Implementer session:** must be a different session from the extractor.
> **Reference:** `kelta-io/kelta` at `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505`.

Reference paths: `W/` = `kelta-worker/src/main/java/io/kelta/worker/`, `G/` =
`kelta-gateway/src/main/java/io/kelta/gateway/`, `H/` =
`kelta-test-harness/src/test/java/io/kelta/testharness/scenarios/`. The existing Next access
model is [p2/04](04-profiles-permissions.md#access-model); read scopes are
[p2/03](03-query-breadth.md). Cedar's [authorization rules](https://docs.cedarpolicy.com/auth/authorization.html)
and [validation](https://docs.cedarpolicy.com/policies/validation.html) are the language authority.

## 1. Scope

Inventory rows: `core.authz.policy-sync`, `core.authz.record-authz`. Also closes the **object**
enforcement portion of `core.authz.profiles`; field enforcement keeps that row open until 24.

Compile tenant profiles, object grants, permission catalog `dataActions` and collection
metadata to strictly validated Cedar. Enforce those decisions in process on the record gate,
metadata write hook and every read-scope consumer already built: list/get, include, aggregates,
metadata history/diff/revert and realtime. Replace Phase 1's permission-only authorization with
p2/04's access model. Preserve platform route policies and add tenant-bound edge policy sets.
Add `@p2-14` cases to `acceptance/authz/`; the full gate runs these on both topologies.

Dependencies 03/04 are merged. **04 and 14 must reach the same candidate distribution**: do
not roll out writable object grants while requests ignore them. No tags/releases until all of
Phase 2 passes its gate.

Out of scope: field visibility (24), owner predicates/caller types/guest access (25), field
protection (21), user-record history (30), custom rules/groups/shares/masking/delegated admin
(`later`) and simulator/preview-as (Phase 8). No Cerbos compatibility API, policy-editing API,
permission simulator, policy sidecar or new operator toggle that disables authorization.

### Decision contract

For an authenticated ACTIVE user with a profile, action is one of `read`, `create`, `edit`,
`delete`. Compile **exactly** p2/04 `allowed`, in this order:

1. A read-only collection forbids every write, even with an object grant or global permission.
2. A positive object-grant flag allows that action. False is absence of a grant, not a forbid.
3. On a system collection, an absent permission list allows; a present list requires any held
   name (`readPermission` for read, `writePermission` for writes). Empty present list denies.
4. On a data collection, any held catalog permission with that action in `dataActions` allows.
5. Otherwise deny. No implication between actions; create/edit/delete do not imply read.

`MANAGE_TENANTS` is the effective platform-admin grant, never a profile flag. It does not
implicitly grant data CRUD. `Actor::Platform`/`PlatformAdmin` are trusted internal pipeline
actors under the existing typed elevation rules; a user token cannot choose an actor. API
users never bypass read-only, protected-record or other metadata guards.

### Compiler and policy snapshots (recommended design)

- One immutable compiled snapshot per tenant contains schema, entities and policy sets, with
  a deterministic input fingerprint and the durable tenant revision defined below. Generate
  with `Db::begin_tenant_read` (REPEATABLE READ READ ONLY), reading the revision, profiles,
  system/object grants, permission catalog and collection/field metadata in that one snapshot.
  Ordinary READ COMMITTED transactions do not supply this guarantee. Read no foreign tenant
  rows; key all caches by `TenantId`, never profile UUID alone.
- Generate a deterministic strict Cedar schema from the served collection metadata. Declare
  principal/profile/tenant entities, record actions, and collection resource types/identities.
  Mapping collection names to schema identifiers must be injective and escaped; never splice
  untrusted names or values into Cedar source. All generated policies must validate strictly.
  Current grants depend on collection identity, not arbitrary record attributes; do not expose
  unused field values to Cedar. Slice 24/25 extends the schema when those policies need them.
- Reserve `Group` and a typed share relation with empty membership. No rule grants access
  through them in this slice; absence must not accidentally widen a collection.
- The compiler is a pure function of the snapshot, not SQL or NATS. Unit-test its Cedar
  decisions against p2/04 `access::allowed` for the cross-product of flag combinations,
  missing profiles, system/data/read-only collections and catalog actions. This oracle is a
  test, not a second runtime authorization path. `/api/me` reports the same snapshot/model.
- Startup loads tenant snapshots before readiness. Later cache mutation occurs **only** in
  `ConfigChanged` handlers for profiles, system/object grants, permission catalog, collections
  and fields, plus the existing `reloaded`/gap backstop. A new tenant is compiled by its config
  lifecycle delivery before becoming usable. No request-side cache fill and no writing-pod-only
  refresh. A platform enumeration opens distinct `TenantTx`s; no cross-tenant data query.
- **Durable revision.** Keep one tenant-scoped internal `authz_revision` row per tenant,
  with a nonnegative BIGINT revision bounded to JSON-safe integers (at most 9007199254740991),
  normal forced-RLS/tenant binding, no public CRUD route. Exhaustion fails the transaction;
  never wrap or reset the counter.
  Initialize it in tenant creation/upgrade before that tenant becomes usable. Every transaction
  that changes a compiler input bumps it once, using a row UPDATE whose lock lasts through
  commit, and writes the matching invalidation to the transactional outbox. This includes API,
  package install/upgrade, config apply and cascading cleanup paths; rollback persists neither
  bump nor event. A PostgreSQL sequence, clock, pod-local counter or fingerprint is not an
  ordering substitute. Settings and other tenants do not bump this tenant's revision.
- The outbox emits `ConfigChanged` for the internal resource `authz-generations` on
  `kn.config.authz-generations.changed.<tenantId>`; its `version` is required and equals that
  committed tenant revision. Existing config events remain, but this revision notification is
  the shared Core/edge authorization invalidation contract. Duplicate/out-of-order events take
  the maximum observed revision and never lower the invalidation watermark.
- A relevant delivered change invalidates the tenant before rebuilding. Capture the current
  local follower epoch and invalidation watermark; compile a repeatable snapshot at revision
  `r`. Publish schema/entities/policies/hash/revision atomically only when `r` is at least the
  current watermark and installed revision and the follower epoch is still current and ready.
  A slow build or RPC reply cannot reopen an invalidated generation. Failed/refused/older work
  leaves the tenant unusable until a current complete snapshot succeeds; no partial update.
- Pin the served registry's authorization-relevant collection/field metadata to the same input
  fingerprint/revision. Do not combine grants read at `r` with a lagging or newer registry.
  Publish only after the matching registry metadata is served; a resolved collection whose
  identity/authorization metadata does not match the compiled snapshot is denied until aligned.
- **Follower loss/gap.** As soon as a disconnect or replay gap is locally detected, bump the
  local follower epoch and mark its tenant authorization snapshots unusable. Every decision
  checks this readiness/epoch gate; old snapshots remain diagnostics only. Do not wait for a
  future `reloaded` delivery to close admission. Restore usability only after reconnect has
  resynchronized authoritative revision/inputs and published a matching complete snapshot.
  No new grace period, last-good fallback, request-side snapshot fill or authorization toggle.
  Detection uses the existing bounded transport health mechanism; tests trigger the observed
  loss transition rather than claiming instantaneous detection of an undetectable partition.
  Active realtime subscriptions must also stop delivering under that tenant on invalidation or
  detected follower loss; a previously issued ReadScope is not a permanent authorization lease.
  Resume/resync only through p2/02's existing current-scope mechanism after recovery.
- Missing/unusable snapshots and compilation, entity/request construction, partial-evaluation
  or diagnostic errors fail closed. Do not serve an older permissive generation after a revoke
  was observed. Retain it only for diagnostics, never as authorization fallback. Healthy NATS
  changes converge within the existing acceptance settle budget (default 5 s); readiness and
  reconnect tests must prove an unavailable config follower cannot authorize stale grants.
- Cedar skips an erroring policy. Therefore an apparent Allow with **any** diagnostic error is
  denied. Log bounded internal `authz.error` diagnostics; return the ordinary `403 FORBIDDEN`
  without policy text, profile contents or a credential. No permissive circuit breaker.
- **Convergence window (2026-11-04, integration run 41791575780).** Every config event on a
  compiler input closes the tenant's edge snapshot until the matching reload publishes, and a request in that window
  was a `403`: a transient internal state looked like a deny, and every suite that writes
  configuration and calls at once saw `403 Access denied`. Amended rule: before the route check,
  an edge request whose tenant snapshot is closed **because a refresh is pending** (transport
  connected and either the follower resynchronizing, that is not ready after a failed reload
  recreated the config consumer, or the entry known and not usable or below its minimum) waits on the publication of
  that refresh, for at most the platform setting `edge.tenant-policies.refresh-wait-ms`
  (integer 0–5000, default 5000, `0` disables the wait). It then runs the unchanged check on the
  published snapshot. On expiry it answers `503 SERVICE_UNAVAILABLE` with `Retry-After: 1`
  (spec p1/10 → "A 503 means retry"), never `403` and never an allow. The wait is not a grace
  period and not a request-side fill: it fetches nothing, serves no old snapshot, and the
  decision is made only on a snapshot that is current by the rules above. A usable snapshot
  keeps its existing answer (`403` on deny, instantly); transport disconnected, a missing entry
  and a wait of `0` answer `503` at once (amendment 2026-11-10 below). A real deny on a current
  snapshot is still `403`. The wait ends early when the transport disconnects. Milestone p2-b5: one failed reload of one
  tenant recreates the consumer and reloads every tenant, so a tenant creation closed all admission
  for about four seconds; that is why the wait covers a resynchronization and defaults to the settle
  budget. The default stays below the 5 s settle
  budget, which is unchanged; the budget is not raised to hide stale grants. A reload that
  fails leaves the tenant closed until the next event, so such requests answer `503` after the
  wait, not `403`.
- **Read-your-writes across replicas (2026-11-05, local milestone run on two replicas).** The
  convergence window above covers a refresh the replica already knows is pending. A write made
  through replica A and followed at once by a request through replica B reaches B before B's
  config event does: B's edge holds a usable, older snapshot and answers `403 Access denied`
  for the collection or grant just created, and B's core decides on an older bundle (`403`, or
  `503` after the previous amendment). The platform's guarantee is therefore: **a request is
  decided on authorization at least as new as the last durable change the database holds for its
  tenant when the request is served**, on every replica, with no client cooperation (no cookie,
  header or token).
  - *Core.* Every authenticated request already opens a tenant transaction to read the principal.
    The same transaction reads the tenant's durable head, `authz_revision.revision` (one more
    statement in the same round trip batch; no new connection). When the head is above the
    installed bundle's generation, core closes the bundle to that minimum (the same call a
    config event makes) and waits for the matching publication, for at most
    `api.authz-refresh-wait-ms` (integer 0–10000, default 5000, `0` answers at once), then
    decides on the published bundle; on expiry `503 DATABASE_BUSY` with `Retry-After`, never `403`.
    A head at or below the installed generation costs nothing more.
  - *Edge.* A route check that would answer **deny** for an authenticated principal of a known
    tenant, on a snapshot that is usable and current by the rules above, confirms the snapshot is
    not behind first: one call `GET /internal/tenants/{id}/authz-head` (internal token, the edge's
    existing 2 s internal timeout) answers `{"generation": n}`, the durable head. When `n` is above
    the snapshot's installed generation the edge treats it as a pending refresh with minimum `n`:
    it waits for the publication (the same `edge.tenant-policies.refresh-wait-ms`), runs the
    unchanged check once on the published snapshot and answers that result (`503 SERVICE_UNAVAILABLE`
    with `Retry-After: 1` on expiry). When `n` is not above it, the deny stands, at once. Only
    the deny path asks: an allow is unchanged (a revoke is bounded by the broadcast rules above,
    which this does not loosen), and a failed or timed-out head call leaves the deny as it was
    (`403`): the check never turns into an allow by any path except a newer published snapshot
    run through the unchanged evaluation. Head answers are shared per tenant for at most 100 ms,
    so a flood of denies costs the core at most ten calls a second per tenant per replica.
  - *Unknown tenant.* A request for a slug the edge's tenant registry does not know asks core once
    (`GET /internal/tenants/by-slug/{slug}`, the same internal token and timeout) before the `404`;
    a tenant created through another replica is routable at once. An unknown slug core also does
    not know keeps `404`, cached as unknown for at most 100 ms.
  - Test map: a collection, a field, a profile grant and a tenant created through one replica are
    readable and writable through the other on the first request (acceptance, two replicas);
    unit tests: the head above the bundle waits for the publication, the head at the bundle
    costs no wait, a head call that fails keeps `403`, a deny at the head is instant.
- **Platform route-policy change (2026-11-05, milestone p2-b8).** The platform set
  (`edge_route_policy`, written only by `migrate` when its text changed) is not a compiler input:
  a tenant document never reads it, so its change bumps no tenant revision and changes no
  snapshot. A delivered `kn.config.edge-route-policies.changed` used to run the whole-follower
  loss and reload every tenant, closing all admission for a time that grows with the tenant
  count, and dropping the principal and PAT caches, which do not depend on the set either.
  Amended rule: on that event, before the fetch, the edge marks a platform refresh pending and
  then closes the **platform set only**; tenant snapshots, the follower epoch and readiness, and
  both caches are untouched. The pending mark is part of `refresh pending` and wakes the waiters,
  so both the wait and the re-check after a deny see it. The request window is the convergence
  window above, unchanged in length, setting and answers: a request waits for the publication,
  then the unchanged check runs both sets; on expiry `503 SERVICE_UNAVAILABLE` with
  `Retry-After: 1`. A wait of `0` and a disconnected transport answer `503` at once, as in that
  window (amendment 2026-11-10 below). No path allows on the old set: **the old platform set is not served during the
  reload** (C5: a `forbid` being installed must not lose to the set it replaces). What stays open
  is each tenant's own current snapshot, so the cost is one fetch, whatever the tenant count. Any
  failure of that load (the fetch fails, the set is refused, the reply is older than the event's
  version or the installed set, or a concurrent close superseded it) closes the whole follower
  (`follower_lost`) before the pending mark clears, so no request sees a platform set missing on
  an open follower; the handler fails and the broadcast delivers `reloaded`. `reloaded` itself is
  unchanged: a transport loss, a replay gap, a failed delivery and the
  `cache.backstop-ttl-seconds` timer all close admission and reload every tenant, because a
  `reloaded` delivery cannot tell them apart. The backstop runs beside deliveries: a `reloaded`
  whose platform fetch an event superseded fetches once more, since an event that succeeds brings
  no `reloaded` and a failed backstop waits for its next tick. For the same reason the reload of
  every tenant keeps going past one tenant whose document it cannot publish (a replica behind the
  watermark another replica's event raised): that tenant stays closed and is retried alone, and the
  backstop succeeds; only a lost transport or a newer recovery fails it (kn-edge
  `tenant_policies::tests::a_tenant_behind_its_watermark_during_the_backstop_closes_only_itself_until_retried`;
  gate p2-b10's split run lost every tenant for one 600 s tick). A failed backstop still closes
  the follower at once, and is retried after `events.subscribe.retry-ms` (5 s), as a failed
  delivery is, not after a whole period (2026-11-24, gate pair 45286621949: a backstop that timed
  out on a loaded core left a replica closed for 600 s; kn-nats
  `config::tests::a_failed_backstop_retries_after_the_subscribe_retry_not_a_period`). A full
  reload fetches two tenants at once (kn-edge `LOAD_CONCURRENCY`): eight at once saturated that
  core. Test map: Edge
  `pipeline::tests::route_policy_event_leaves_tenant_snapshots_and_caches_open`,
  `::route_policy_event_waits_and_decides_on_the_new_set_never_the_old`,
  `::route_policy_event_failed_fetch_closes_every_tenant_until_reloaded` (fetch, refused, older),
  `::route_policy_event_without_a_wait_is_503_at_once`,
  `::route_policy_event_and_backstop_overlap_cannot_strand_admission`,
  `::reloaded_still_closes_every_tenant_before_it_reloads`.
- **A snapshot that cannot decide is `503`, never `403` (2026-11-10, gate 42808228438).** The
  rules above still answered `403 Access denied` whenever the edge's snapshot could not decide
  and no wait applied: a disconnected transport, a tenant entry or document not loaded yet (a
  tenant created through another replica and routable by slug before its lifecycle event), a
  wait of `0`, a closed platform set. A snapshot that published while the check read it was
  worse: the pipeline saw nothing pending, so the deny taken on the closed snapshot stood. Gate
  42808228438 (split) logged about 411 such denials in one run;
  `acceptance/identity/tests/refresh.spec.ts` got `403` for a new tenant's admin. A client
  takes a `403` as a real denial, while core answers busy `503` with `Retry-After` in the same
  situation. Amended rule:
  - Only a usable, current snapshot (both sets) decides. Its refusals stay `403 FORBIDDEN`: a
    missing grant, a policy deny, a Cedar diagnostic (above), an inactive principal, or a
    profile the snapshot does not hold.
  - Every other state answers `503 SERVICE_UNAVAILABLE` with `Retry-After: 1` (kn-edge
    `EdgeError::PolicyUnavailable`). These states are transport disconnected, follower
    resynchronizing, entry or document missing, snapshot closed or below its minimum, and the
    platform set closed. It is never an allow and never an `access.denied` event (p2/11). Fail
    closed is unchanged.
  - An undecided answer is never kept as a deny. With a refresh pending, the edge waits for the
    publication as above and decides again. With nothing pending, it checks once more on the
    snapshot installed now, which covers a publication during the check. A second undecided
    answer, a wait of `0` and expiry answer `503`. Confirm-before-deny still runs only on a real
    deny.
  - The guest gate is unchanged (p2/25): `503` for a closed tenant that had guests, else `401`.
  - Test map: Edge `tenant_policies::tests::a_disconnected_transport_is_503_not_403`,
    `::a_resynchronizing_follower_is_503_not_403`,
    `::a_closed_behind_or_failed_snapshot_is_503_not_403`,
    `::a_tenant_not_loaded_here_is_503_not_403`, `::a_closed_platform_set_is_503_not_403`,
    `::only_a_usable_snapshot_answers_403`;
    `pipeline::tests::a_snapshot_published_during_the_check_is_decided_again`,
    `::an_undecided_check_with_nothing_pending_is_503_after_one_more_check`,
    `::a_snapshot_closed_at_the_check_is_waited_for_then_decided`,
    `::a_closed_tenant_snapshot_without_a_wait_is_503_at_once`,
    `::a_new_tenant_before_its_policy_load_is_503_then_decided`;
    `errors::tests::an_undecided_route_check_is_503_with_retry_after` (kelta-io/kn-edge#61).
    The acceptance cases of observed loss (`acceptance/authz/tests/runtime-faults.spec.ts`,
    `acceptance/platform/tests/lost-event.spec.ts`) already accept `403` or `503`.
- **Core's backstop refreshes in place (2026-12-02, staging).** Every 10 minutes the
  `cache.backstop-ttl-seconds` timer delivered `reloaded` to Core's follower, which treated it as
  a loss. It closed every tenant's bundle and resynchronized into a new follower epoch. While a
  tenant rebuilt, its requests waited in the caller's `settled` wait (up to
  `api.authz-refresh-wait-ms`) and held their concurrency slots. Ordinary reads took about 1 s
  instead of 0.2 s, the tenant's next requests met `503 TENANT_CONCURRENCY_LIMIT` (spec p2/06
  C12a), and realtime view admission, which does not wait, logged `authorization is converging`.
  The close added no safety. Every observed loss already closes the follower through the
  subscription's invalidation hook before its `reloaded` arrives: a gap or reconnect, a failed
  handler, and a failed backstop (kn-nats `broadcast`). So:
  - A `reloaded` that finds the follower ready (resynchronized, with no loss observed since:
    `Snapshots::is_ready`) is the backstop. It closes nothing. Its reload compiles each tenant
    again in the current follower epoch, and the tenant's bundle stays usable until the new one
    publishes (`TenantAuthorization::refresh`). It is the same complete snapshot from the same
    committed revision as any rebuild. Unchanged inputs keep the same stamp, so evidence issued
    before the refresh stays current.
  - Any close observed during the refresh still wins. A config event on the tenant bumps its
    build epoch, so the refresh's older build is refused at publication, and the event's own
    rebuild reopens the tenant. A loss during the refresh fails it, and the follower resynchronizes
    as before. A tenant that is no longer routable is closed.
  - A `reloaded` on a follower that is not ready still closes every tenant and resynchronizes into
    a new epoch, as before. That covers the start, and recovery after a loss.
  - The edge's backstop is unchanged by this amendment (`reloaded_still_closes_every_tenant_before_it_reloads`).
  - Test map: core-authz `snapshot::tests::ready_means_resynchronized_with_no_loss_since`,
    `::an_in_place_build_keeps_the_bundle_until_it_publishes`; kn-core
    `authz_it::lifecycle_builds::a_backstop_reload_under_steady_reads_answers_no_503_and_no_stall`
    (production process, signed reads during five backstops: every answer `200` in under 1 s, the
    bundle never closed during a build, the stamp unchanged),
    `::a_change_during_a_backstop_refresh_is_not_published_over`,
    `::a_reloaded_after_an_observed_loss_still_closes_and_resynchronizes`,
    `::committed_seed_event_storm_loads_and_compiles_once_per_head` (a full reload on a ready
    follower keeps the stamp).

- **Durable-head observation and generation priority (Craig approved 2026-12-25, Phase 5
  gate [51817758897](https://github.com/kelta-io/kn-dev/actions/runs/51817758897)).** Both
  topologies failed during fixture setup with stale authorization revisions. An authenticated
  request's durable-head observation previously called event invalidation, which incremented
  the build epoch and could cancel the last in-flight build even when that build had already
  loaded the observed revision. The event handler then discarded the publication as superseded
  without another event to rebuild it. Instead, a durable minimum is raised atomically under the
  snapshot write lock, closes a behind bundle and preserves a matching in-flight build. A
  stale build still fails the publication watermark check; an ordinary config invalidation,
  loss or actual newer lifecycle event retains the existing epoch barriers. No request fills
  a warm snapshot. Identity admissions fence the durable revision before testing the profile.
  The internal edge document reads the authoritative head once and refuses a requested future
  generation without closing the current bundle. Its wait budget is unchanged.
  - Core also subscribes to durable `authz-generations` on an independent generation-only
    consumer. It runs the existing authorization observe/apply lifecycle and realtime suspension
    and recomputation without waiting for unrelated ordinary metadata handlers. The primary
    subscription remains the startup, transport loss, full reload and readiness authority; the
    priority consumer ignores reloads and cannot reopen a lost follower. Both subscriptions share
    delivery-ID deduplication and the entire tenant publication fence. Observation and in-flight
    apply registration are atomic under the config registry lock so a late duplicate cannot
    invalidate after publication. No new authorization decision or grant is evaluated on stale data.
  - Tests: `snapshot::tests::a_durable_minimum_does_not_cancel_a_matching_in_flight_build`,
    `::a_newer_durable_minimum_refuses_a_stale_build_and_cannot_reopen_after_loss`,
    `kn_nats::config::tests::unseen_observation_is_atomic_with_apply_registration`, and
    `authz_it::lifecycle_builds::durable_head_observed_during_last_row_event_keeps_its_publication`
    (the final row delivery races a request reading the durable head), and
    `::priority_generation_converges_before_primary_backlog_drains` (real generation delivery,
    blocked primary, revocation and observed-loss refusal). The
    existing no-event/no-publication and lost-follower tests retain their refusal behavior.

- **Initial tenant seed-burst publication (Craig approved 2026-12-27, Phase 5).** A cold
  tenant creation committed its package normally but its response took 59–64 seconds. Local and
  broadcast delivery of the same committed seed burst could repeatedly supersede the first full
  authorization build. The ordinary delivery path for a tenant with no installed bundle may
  retry publication of its compiled complete candidate at most three times. Every observed
  event continues to close admission and every receipt is echoed. An obsolete ticket is never
  used to publish. A retry captures a new ticket in the same ready follower epoch and reads the
  authoritative durable generation and routable status after taking it. The candidate is
  eligible only at exactly its compiled generation. Publication atomically checks the current
  ticket, all watermarks and that no competing bundle has been installed. A different head,
  loss of readiness, competing installation or exhausted retry discards the candidate and
  admission remains governed by the ordinary follower. Refresh and recovery retain their
  existing publication lifecycle and request deadlines.
  The state-machine tests cover newer generations, superseded tickets, competing publication
  and loss; `authz_it::lifecycle_builds::committed_seed_event_storm_loads_and_compiles_once_per_head`
  supersedes the real initial seed build and asserts a single full compilation at the matching
  committed head.

- **Installed bundle reuse during a committed burst (Craig approved 2026-12-28, Phase 5).**
  The initial-publication retry let the all-in-one gate create its tenant inside the existing
  30-second CLI deadline. The split gate still timed out; a fresh split diagnostic returned
  `201` in 61.9 seconds and recorded 234 complete authorization input loads across the replicas.
  When an ordinary same-head delivery has an obsolete ticket and an installed complete bundle,
  it may retry revalidation at most three times. Each retry requires a strictly newer ticket in
  the same ready follower epoch, a matching installed generation and served metadata, and all
  watermarks. It reads authoritative head and routable status after obtaining that ticket and
  atomically revalidates only at the matching generation with all publication fences current.
  A different head, incomplete bundle, mismatch, follower loss or exhausted retry uses the
  ordinary full rebuild/refusal path. Every notification still invalidates and gets its echo.
  `snapshot::tests::same_head_revalidation_preserves_complete_value_and_rejects_stale_tickets`
  and `::reuse_cannot_cross_loss_or_restore_partial_or_changed_metadata` cover the retry barriers;
  the real `committed_seed_event_storm_loads_and_compiles_once_per_head` regression supersedes
  both the initial-build and a subsequent installed-bundle ticket and asserts one full compile.

### Read/write integration and partial evaluation

`core-authz::read_scope` remains the sole production maker of `ReadScope`. The gate and the
metadata access hook use the same compiled decision, including writes reached through
`collection-definitions`, nested/cascade operations and `_revert`. A granted parent does not
implicitly authorize an independently gated child write. Existing explicitly trusted cleanup
steps keep their actor contract and transaction boundaries.

Partial-evaluate the compiled read policies for the tenant/profile/collection before querying.
For this slice every valid policy reduces to allow-all or deny: grants are collection-level.
Allow yields an all-row scope; deny yields the existing `403` at the primary collection gate.
An unexpected residual is denied and diagnosed, never silently treated as true. This is the
smallest sound row-predicate seam; slice 25 adds the typed, bound SQL conditions its owner
policies require. Do not invent a general Cedar-to-SQL parser for policies no current job uses.

Every query applies the authorization scope **before** filtering, ordering, pagination and
aggregate calculation. No post-filtering pages or count repairs. Include resolves each target
collection through its own scope: denied targets and descendants produce no included resources
and run no query, while the permitted primary data and its ordinary relationship linkage stay.
No include can be used as a permission probe for target attributes. Read scope reaches realtime
subscription and resync as well as HTTP. After a revoke, existing subscriptions must stop
emitting that collection within the same settle budget (existing p2/02 mechanism).

### Tenant-bound edge policies

Keep the Phase 1 platform set and its route permissions/API admission: object access cannot
bypass `API_ACCESS`, PAT scope or route-specific system checks. Core owns compilation; the
edge does not grow its own grant compiler. Add a tenant policy document served at
`GET /internal/tenants/{tenantId}/edge-route-policies`, protected by `KN_INTERNAL_TOKEN`, and
installed only by config handlers. It
contains the tenant identity, generation/fingerprint, generated schema/entities and validated
route policies. Extend the existing route policy contract to represent the tenant/profile
binding without accepting caller-supplied Cedar or a caller-selected tenant.

The platform and matching tenant set must both allow. Deserialize the existing internal
principal contract's `profileId` into edge `Principal`; take tenant, user and profile identity
only from that authenticated principal, never token/custom headers/URL parameters supplied as
a profile selector. Resolve the profile inside the matching usable tenant snapshot; null,
unknown or foreign profiles deny. Construct request entities against that snapshot's profile
grants. Do not copy `Principal.system_permissions` into the decision as the authority for
current grants: an old principal cache entry may outlive a system-grant change.

Both `API_ACCESS` and any matched route-specific system permission must be evaluated from the
current compiled profile grant set, even when the cached principal still carries the revoked
name. Preserve existing platform forbids, PAT/credential checks, and authenticated user-type
facts. Preserve effective platform-admin status as a separate trusted principal fact with its
existing typed source/invalidation, never inferred from a profile permission and never a data
CRUD override. Feed the platform check current snapshot-derived system grants too, so an old
boolean cannot keep admission open or cause an avoidable stale denial after re-grant.

A user/profile reassignment or status change follows the existing principal invalidation
channel. After its invalidation is observed, discard that binding and prevent an in-flight
pre-invalidation principal fetch from authorizing through the old profile, even if it is not
reinserted in the cache. Use the existing principal-cache invalidation epoch for this check;
refresh authenticated principal facts through its existing bounded loader, failing closed when
that refresh fails. Do not compile all users or add a second durable membership counter.

The edge does not independently reinterpret a URL segment as an object grant: Core owns the
resolved collection decision, and unknown collection routing keeps Core's existing not-found
contract. There is no new remote call per request. Startup, new tenants, invalidation and
reconnect follow the revision/health rules above. Request a minimum revision when fetching a
snapshot and reject an older response, mismatched tenant or obsolete follower epoch. Do not
fall back to the platform set alone. Existing platform policy `forbid` semantics remain.
The implementer must put the new internal endpoint/schema/event contract in kn-protocol first.

## 2. Behavior to keep

| # | Observable rule | Reference |
|---|---|---|
| R1 | A profile with API_ACCESS and no grant/global data action is refused list/get/create/edit/delete of a data collection with `403 FORBIDDEN`; the detail remains `Insufficient permissions for <action> on <collection>`. | `H/CerbosGeneratedPolicyIT.java:166–171`; `G/authz/RouteAuthorizationFilter.java` object check; p1/08 |
| R2 | Each of four object flags admits only its action; a create-only user may create but may not read, edit or delete even its own record. | `H/CerbosGeneratedPolicyIT.java:145–171`; reference authz/profile-permissions suite |
| R3 | Global data actions grant exactly the catalog actions, and do not grant system-collection permissions. Read-only wins; a positive system object grant may admit without the system override permission. | `W/service/CerbosPolicyGenerator.java:250–283`; p2/04 access model |
| R4 | `/api/me/permissions` CRUD flags and actual requests agree after synchronization, including no-profile denial, absent/empty system permission lists and effective platform-admin treatment. | p2/04 Access model; reference authz/effective-permissions suite |
| R5 | Revoking or granting an object/system grant affects the existing user's token and every service replica without restart or re-login; a new collection is denied until granted. | reference authz/effective-permissions suite; `W/listener/ProfilePermissionSyncHook.java:63–83` |
| R6 | One tenant/profile's grants never authorize another tenant/profile, even for the same collection name or resource ID. | `H/CerbosGeneratedPolicyIT.java:166–182`; reference tenant scoping scenario |
| R7 | Every read path authorizes its own collection; denied primary list/get/aggregate is `403`, denied include targets yield no target attributes; page totals and aggregates derive only from scoped rows. | `W/interceptor/CerbosRecordAuthorizationAdvice.java:32–46,428–474,540`; p2/03 Access contract |
| R8 | Every write path checks its record action before writing; denied writes change no record/history/outbox, including schema definition and metadata revert. | p1/08 CollectionPermission contract; reference CRUD authorization matrix |
| R9 | API_ACCESS and existing PAT/route checks remain necessary even with full object grants. Anonymous requests remain unauthenticated until slice 25; no user-selected trusted actor. | reference authz/profile-permissions suite; p2/01; p1/10 |
| R10 | A Cedar error never turns a deny into allow; missing/invalid/currently rebuilding snapshots fail closed and do not serve stale grants after invalidation. | Next edge `authz::evaluate`; Cedar official authorization semantics; reference fail-closed intent |
| R11 | Only committed config changes rebuild the matching tenant; failed transactions do not change authorization. Duplicate/gap/reconnect deliveries converge without installing older grants. | p1/03 transactional ConfigChanged; p2/04 Events/caches; rule 3 |
| R12 | Existing realtime streams stop receiving data when read authorization is revoked; recovery uses the current read scope. | p2/02; p2/03 shared ReadScope |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | Compile and evaluate Cedar in process, with strict validation and tenant-scoped immutable snapshots; no Cerbos sidecar, push API, admin password or leader heartbeat. | Operationally | ROADMAP; isolation, fewer failure modes, no single-pod policy push |
| C2 | Apply read authorization before SQL pagination/count/aggregate; denied include branches never query their targets. | yes | Correct totals/limits and no leaked target data; replaces response filtering |
| C3 | Take global data actions and system permission lists from metadata; no hard-coded System Administrator/VIEW_ALL_DATA shortcuts. | yes | p2/04 reviewed model is the source of truth; tenant/module catalogs can extend it |
| C4 | Read-only is an absolute write denial, false flags do not forbid a global positive grant, and no action implies another. | yes | Explicit p2/04 decision order and predictable independent flags |
| C5 | An observed failed/rebuilding generation or follower loss/gap denies instead of using its previous allow set. | yes, temporary refusal | Revocation must not fail open; no PDP breaker timeout that admits a request |
| C6 | Partial evaluation is constant for this slice; nonconstant policies are not accepted until a later slice supplies a safe typed lowering. | no currently supported behavior | No owner/custom/ABAC policy exists in this slice; preserve the read-scope seam without unused general machinery |
| C7 | Tenant-bound edge sets supplement platform admission; the edge does not duplicate Core's collection resolver or grant decision. | no for authorized callers | Prevent tenant fallback and avoid two independently drifting object-authorization models |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Cerbos admin/push endpoint, password, coalescing leader/heartbeat, remote batching limit and remote-failure breaker | In-process compilation replaces remote PDP; no unused network retry machinery | `core.authz.policy-sync` inventory; ROADMAP spike b |
| Custom ABAC/CEL rules and own-record restrictions | Respect Phase 2 usage boundary; owner scope is 25; custom rules are `later` | p2 README Not in Phase 2; `H/CerbosGeneratedPolicyIT.java:195–256` |
| Group/share widening and masked fields | Reserved seam only; not used enough to port now | p2 README usage re-decision |
| Permission tester endpoint and browser Cedar | Phase 8; this slice's unit oracle and real requests prove decisions | p2 README slice 38 |
| Reference endpoint-name/collection-ID inconsistencies and post-filtered totals | Replace with one resolved metadata identity and scoped SQL | `W/service/CerbosPolicyGenerator.java:192–210`; C2 |

## 5. Open questions

No unresolved product question is required to preserve the reviewed p2/04 access model.
Craig approved C5's fail-closed invalidated snapshots, C6's constant partial evaluation and
C7's edge/Core responsibility boundary on 2026-11-02. Independent security review resolved
the ordering/current-grant/health gaps with the concrete rules above. Required CI and the
review follow-up must pass before merging this spec; implementation remains a separate task.

## 6. Test map

Public cases are in `acceptance/authz/tests/record-authorization.spec.ts`, gated and tagged by
`forSlice('p2/14')`. They are added as executable specs, not claimed passing against Phase 1 or
an unfinished Phase 2 stack. Fault injection belongs in repository integration tests, never a
production debug authorization endpoint.

| Rules/changes | Required tests | Where |
|---|---|---|
| R1, R2, C4 | no grant denies every verb; independent object action matrix | acceptance/authz |
| R3, C3, C4 | catalog global actions; system-object grant; read-only remains denied | acceptance/authz; core-authz compiler oracle unit |
| R4 | request path matches me permissions | acceptance/authz; compiler oracle unit for all input combinations |
| R5, R11 | live grant/revoke and newly created collection | acceptance/authz; two-Core/two-edge replica integration |
| R6 | different profiles remain isolated | acceptance/authz; cross-tenant identical-ID/compiler-key tests in Core/edge |
| R7, C2 | denied aggregate; unreadable include target omitted | acceptance/authz; existing p2/03 scope propagation/SQL tests with Cedar scopes |
| R8 | denied write leaves record unchanged; denied metadata history/revert | acceptance/authz; pipeline integration for nested/cascade/define/rollback outbox |
| R9, C7 | no API_ACCESS; revoke API_ACCESS with a warm principal cache; move the existing-token user to an ungranted profile | acceptance/authz; edge current-snapshot grant and principal-epoch tests below |
| R10, C1, C5 | invalid generation, unknown principal, diagnostics with an apparent Allow, unlowered residual all deny | compiler/edge unit and outage integration |
| R11, C1, C5 | commit/rollback, duplicate/out-of-order, new tenant, reconnect/gap and cross-tenant rebuild isolation | Core config-handler integration; two-replica acceptance |
| R12 | read grant revoke on an existing subscription stops delivery | existing p2/02 realtime integration extended with Cedar grants |
| C6 | partial decision equals direct Cedar decision and p2/04 oracle; residual cannot return all rows | compiler/ReadScope unit |

Mandatory fault/race regressions use repository test fixtures; no public fault/debug API:

| Required regression | Fixture/control and assertion |
|---|---|
| Core `authz::it::revision_is_transactional_and_serializes_writers` | Two transactions change different relevant inputs; row-lock/commit order gives increasing committed revisions. Rollback changes no revision/outbox; repeated writes in one transaction bump once; every API/install/apply/cascade path is exercised. |
| Core `authz::it::compiler_reads_one_revision_and_matching_metadata` | Pause compilation between input reads while grants/metadata commit; repeatable snapshot and registry publication barrier cannot publish mixed inputs. |
| Core `authz::it::older_build_cannot_reopen_revoked_generation` | Pause build at r, observe revoke r+1, complete r after the newer build/invalidation; r cannot become usable. Repeat across two Core replicas. |
| Edge `authz::it::out_of_order_snapshot_replies_never_lower_watermark` | Test Core client delays replies r/r+1 and reverses them; duplicate/older replies and replies from an obsolete follower epoch cannot replace r+1 or reopen an invalidated tenant. |
| Edge `authz::it::current_grants_override_cached_permission_names` | Keep an authenticated principal cache warm with API_ACCESS and a synthetic matched route permission; install the revoked profile revision. Both admission checks deny despite the stale names; tenant/profile mismatch denies. No new production route is needed. |
| Edge `principal::it::profile_move_rejects_pre_invalidation_rpc_answer` | Delay principal RPC, observe a user/profile invalidation and complete the old reply; it cannot authorize under the old profile. Current refresh restores only the new profile's grants. |
| Core/edge `authz::it::disconnect_before_revoke_denies_until_resync` | With an allow snapshot warm, disconnect the test config follower and observe its loss transition before committing revoke elsewhere. Requests deny and existing subscriptions stop emitting while disconnected; reconnect/gap replay restores service only after a current revision/registry pair, and the revoked action stays denied. Exercise two Core/two-edge instances. |

The public existing-token cases do not themselves pin a particular replica or inject these
faults; passing them does not replace the required repository race/outage regressions.

Implementer uses descriptive test names for the internal rows in the PR and records actual
runs. ReadScope-constructor source guard remains; do not weaken existing route/body/tenant
checks, increase settle budgets to hide stale grants, or skip deny tests to obtain a green gate.

### Implementation evidence and remaining acceptance (2026-11-03)

Core's combined runtime [PR76](https://github.com/kelta-io/kn-core/pull/76) and Edge's
[PR21](https://github.com/kelta-io/kn-edge/pull/21) merged after their exact current-head
required checks passed. This establishes repository implementation evidence, not integrated
P2/14 acceptance. The follow-up Core [PR79](https://github.com/kelta-io/kn-core/pull/79)
was merged after all required source checks passed.
Its actual-install counters assert no transient obsolete publication, no obsolete readiness
callbacks, and only a fresh denied generation on both controllers. See Core
`docs/authorization.md` for the complete internal rule-to-test map.

| Fault/race rows above | Concrete fixture |
|---|---|
| Convergence window | Edge `tenant_policies::tests::request_waits_for_pending_refresh_then_checks_the_published_snapshot`, `::wait_expiry_is_503_retry_after_never_403_or_allow`, `::revoke_published_during_wait_denies`, `::zero_wait_keeps_the_immediate_answer` (an undecided `503`, amendment 2026-11-10), `::follower_loss_ends_the_wait`. Dev `acceptance/authz` setup calls after a config write no longer see `403`. |
| Transaction serialization/rollback | Core `authz_it/revisions.rs`: `revision_is_transactional_and_bumps_once_per_transaction`, `revision_serializes_concurrent_writers_in_commit_order`, and package/input/exhaustion cases |
| Repeatable input snapshot and obsolete build | Core `authz_it/lifecycle_builds.rs`: `actual_replica_dispatchers_ignore_pending_duplicates_and_discard_revoked_snapshot_builds`; real broker/config handlers, paused SQL readers and locked relay partitions |
| Loss before remote revoke | Core `authz_it/runtime_faults.rs`: `two_core_replicas_close_on_observed_loss_and_recover_to_committed_revoke`; two production HTTP processes and an actual broker restart |
| Two-Core/two-Edge requests, missing notification and active realtime | Dev `acceptance/authz/tests/runtime-faults.spec.ts`, invoked explicitly with `playwright.runtime.config.ts` through `runtime-faults.sh`; exact candidate image verification, real API201 plus queued production outbox row, observed outage before SQL grant/revision mutation, replay and a later positive realtime barrier on both consumers |
| Initial startup drain/subscription/snapshot ordering | Edge `startup::tests::core_initialization_precedes_subscription_and_initial_snapshot_without_hiding_live_revocation`: blocked Core export proves no config consumer yet; historical event, immediate forwarding without policy RPC, then real live revocation→installed generation+403. `tenant_policies` tests cover empty/future tenants, malformed preflight and observed5→older4 rejection→current6 revoked install. Edge28 source4b90f584 required CI passed321/321, zero skips (run41705277363); exact-main qualification and deployed acceptance are separate. |
| Real first-login and internal delivery replay | Dev `kn/tests/edge.rs::a_request_through_the_edge_reaches_core_as_the_user`, `kn/tests/process.rs::identity_markers_are_relayed`, and `kn/tests/notify.rs::notify_send_reaches_smtp_sink_through_the_loopback_listener`. The original immediate HTTP200/forged-header assertions stay unchanged; actual replay against the merged startup repair is pending. SMTP protocol-sink evidence is distinct from mandatory milestone Mailpit. |

The Dev runtime fixture and all 14 public cases remain **pending live execution on both
split and all-in-one candidate topologies**. Typecheck, discovery, tooling checks and
repository CI cannot satisfy that requirement. The runtime config selects one destructive
case with zero retries; ordinary authz configuration retains the public cases separately.
The cumulative Phase 2 platform lost-event case deliberately requires ordinary HTTP writes
to fail closed during observed transport loss; its historical Phase 1 expectations remain
available under the Phase 1 slice selection. No selected skips or widened deadlines stand
in for these results. Ship 04+14 together only after their actual acceptance. Under Craig's updated release policy,
completed coherent milestones may tag/release after their integration passes; the
[completed-source milestone](milestones/formula-picklist-notify.md) is distinct from the
official complete Phase 2 gate.

## 7. Contracts touched

Contract-first PR in kn-protocol before service consumption:

- New `cedar/record.cedarschema` generation contract and a schema/input example for the tenant
  record compiler (actions, entity layout, metadata-name encoding, reserved Group/share seam).
- Internal tenant route-policy endpoint in `openapi/internal/edge.yaml`, with
  `schemas/internal/tenant-edge-route-policies.v1.schema.json`: `tenantId` (UUID),
  `generation` (integer 0–9007199254740991), `inputHash` (lowercase SHA-256), `schema` (Cedar text),
  `policies` (Cedar text) and `entities` (Cedar entity JSON). Authenticated by `KN_INTERNAL_TOKEN`,
  `generation` is the durable committed `authz_revision`, not a compiler/pod counter. The
  request accepts nonnegative `minGeneration`; return 503 until a usable generation at least
  that revision exists. Never public-routed; 404 for an unknown tenant.
- Internal `GET /internal/tenants/{id}/authz-head` (`openapi/internal/edge.yaml`): `200`
  `{"generation": n}`, `n` the durable committed `authz_revision` read from the database in the
  call's own transaction (never a pod counter, never the installed bundle); `401` without
  `KN_INTERNAL_TOKEN`, `404` for an unknown tenant, `503` when the database is unavailable. Never
  public-routed.
- Internal `GET /internal/tenants/by-slug/{slug}`: the tenant's routing document as the tenant
  feed serves it, `404` for an unknown slug; same authentication; never public-routed.
  Validate tenant/profile/generation explicitly; generated data contains no credentials or record values.
- Extend `cedar/edge-route.cedarschema` and its strict `kn-routes` copy for authenticated
  tenant/profile binding and snapshot-derived current system grants. Consume the already
  required `profileId` in `schemas/internal/principal.v1`; preserve its authenticated source,
  existing user invalidations and separate platform-admin fact. Document bounded inputs and
  failure behavior.
- Existing profiles/grants/permissions schemas and their `ConfigChanged` subjects stay; no
  editable `policies` collection and no manually supplied policy text API. Add the
  required internal `authz-generations` ConfigChanged notification described above, including
  its required committed revision in `version`, tenant binding and transactional outbox. No
  direct pod RPC, optional revision or independently ordered generation.
- Record OpenAPI permission descriptions and 403 examples reflect R1–R9; JSON:API envelopes
  and record action spelling remain unchanged.

## 8. Docs to update

kn-core `CLAUDE.md`, `docs/authorization.md` (new compiler/snapshot lifecycle and all entry
points), kn-edge `CLAUDE.md` and operations docs (tenant set startup/reconnect behavior),
kn-protocol README/contracts. Update p2/04's enforcement seam, p2/03's read-scope status,
authz suite README, the two inventory rows' delivery notes and p2 README only after green
merges and acceptance evidence. Reference inventory `status` is not Kelta Next delivery state.
Do not claim the full Phase 2 gate from repo unit tests. Keep 04+14 together, source commits
for candidates, and the phase-wide tag/release hold.
