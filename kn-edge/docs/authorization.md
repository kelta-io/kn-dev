# Current tenant route authorization

P2/14 makes both platform and tenant Cedar sets necessary for every authenticated request.
Core generates the tenant document from its repeatable authorization/metadata snapshot. Edge
fetches it only at startup and from config handlers using the maximum durable minGeneration.
The authenticated principal contributes tenant/user/profile identity, user type, status and
the separately verified platform-admin fact. Both sets receive permission names from the
current Profile entity, including API_ACCESS and the matched route permission; cached
principal permission bags cannot restore a revoked grant. Platform forbids and PAT context
checks still apply. No per-request tenant-policy or per-user-policy RPC is added.

Tenant documents must match the shared strict schema and bound tenant identity, safe revision,
lowercase input hash, exact entity wire properties and typed profile/tenant references. Group
or share ancestry grants nothing. Missing/null/foreign profiles and any Cedar diagnostic on a
usable snapshot deny (`403`). A snapshot that cannot decide now (malformed or refused, closed,
behind its minimum, not loaded, a lost transport, a closed platform set) never allows and answers
`503 SERVICE_UNAVAILABLE` with `Retry-After: 1` (`EdgeError::PolicyUnavailable`). Each request holds the tenant publication read gate through both
policy decisions, inside the existing principal binding epoch guard.

A relevant config delivery closes the affected tenant before async work. Local build tickets
cancel responses that started before a newer standard input notification, even before its
canonical revision notification arrives. Durable watermarks never decrease. A disconnect,
gap or handler error immediately closes authorization and clears principal/PAT caches;
in-flight principal RPCs cannot authorize after that cache epoch changes. Resynchronization
requires the connected subscribed transport plus authoritative Core documents. Platform
policies use the same fail-closed rule: an invalid/older/obsolete reply keeps its previous
document only for diagnostics, never last-good admission.

| Approved spec14 regression | Repository fixture/evidence |
|---|---|
| Current grants override cached permission names; R9/C7 | tenant_policies current-grant unit and full pipeline warm-cache synthetic-route/API_ACCESS revoke fixture. |
| Out-of-order replies never lower watermark | Captured fake-Core lifecycle replies r/r+1 released in reverse order; below-watermark and obsolete follower epoch refuse publication. |
| Profile move rejects pre-invalidation principal RPC | Edge18 merged principal-cache fixture; production pipeline fixture additionally checks both new profile denial and failed bounded refresh. |
| Disconnect before revoke denies until resync | Tenant fixture observes transport loss before changing Core document, verifies no reload can reopen while disconnected, then current revoke remains denied after resync. Actual two-Core/two-edge outage fixture remains required. |
| A snapshot that cannot decide is `503`, never `403` (spec14 amendment 2026-11-10, gate 42808228438) | `tenant_policies::tests::a_disconnected_transport_is_503_not_403`, `::a_resynchronizing_follower_is_503_not_403`, `::a_closed_behind_or_failed_snapshot_is_503_not_403`, `::a_tenant_not_loaded_here_is_503_not_403`, `::a_closed_platform_set_is_503_not_403`, `::only_a_usable_snapshot_answers_403`; `pipeline::tests::a_snapshot_published_during_the_check_is_decided_again`, `::an_undecided_check_with_nothing_pending_is_503_after_one_more_check`, `::a_snapshot_closed_at_the_check_is_waited_for_then_decided`, `::a_closed_tenant_snapshot_without_a_wait_is_503_at_once`, `::a_new_tenant_before_its_policy_load_is_503_then_decided`; `errors::tests::an_undecided_route_check_is_503_with_retry_after`; `audit::it::a_closed_snapshot_is_not_a_denial`. |
| Platform route-policy change closes the platform set only (spec14 amendment 2026-11-05) | `pipeline::tests::route_policy_event_leaves_tenant_snapshots_and_caches_open` (no tenant document, principal or tenant fetch), `::route_policy_event_waits_and_decides_on_the_new_set_never_the_old` (the old set never answers; expiry `503`), `::route_policy_event_failed_fetch_closes_every_tenant_until_reloaded`, `::route_policy_event_without_a_wait_is_503_at_once`, `::route_policy_event_and_backstop_overlap_cannot_strand_admission`, `::reloaded_still_closes_every_tenant_before_it_reloads`. |
| A backstop never strands admission on one tenant (gate p2-b10) | `tenant_policies::tests::a_tenant_behind_its_watermark_during_the_backstop_closes_only_itself_until_retried`: `load_all` keeps loading past a tenant whose reply is refused (behind a watermark another replica's event raised), keeps that tenant closed and retries it alone, so the backstop succeeds and the follower stays open. A failed backstop closes every tenant until its retry (`events.subscribe.retry-ms`, 5 s), not a whole period (kn-nats `config::tests::a_failed_backstop_retries_after_the_subscribe_retry_not_a_period`, gate pair 45286621949). A full reload fetches tenants two at a time (`LOAD_CONCURRENCY`). |
| A burst of one tenant's events never holds the follower (spec p6/06 run, 2026-11-23) | `tenant_policies::tests::a_burst_of_a_tenants_events_coalesces_and_never_holds_the_follower`: `apply_isolated` returns once the event's `observe` has closed the snapshot and queues the tenant's reload, one per tenant at a time; events that arrive while it runs fold into one more reload after it. Provisioning a tenant emits about a thousand config events on the follower's inputs, two core calls each when reloaded inline, so every later event (another tenant's revocation, a new install's module routes) waited for the whole burst: a local stack served a public module route 30 to 45 s after the install. `::a_resynchronizing_follower_still_fails_the_delivery` and `::a_disconnected_follower_still_fails_the_delivery` keep the inline failure that recreates the consumer. |
| An invalidation refuses only the bindings it covers (p1/10 amendment 2026-11-05) | `cache::tests::invalidation_of_another_key_leaves_a_decision_current`, `::invalidation_during_a_fetch_blocks_only_its_own_key`, `::an_answer_older_than_the_record_is_refused`, `::clear_covers_every_key_and_forgets_the_record`, `principal::tests::another_bindings_invalidation_does_not_cancel_a_decision`. |
| R6 tenant/profile isolation | Strict entity binding and null/unknown/foreign profile cases; actual same-ID cross-tenant and multi-replica distribution tests remain required. |
| R10 apparent Allow with diagnostic | Overflowing forbid alongside permit must deny; malformed identity/hash/schema/entity/revision fixtures stay closed. |
| R1–R8/C2–C6 record/read/write behavior | Core owns these decisions, compiler oracle, query ReadScope, transactional revisions, metadata barrier and record/nested/define/revert tests. See kn-core docs/authorization.md complete spec ledger. |
| R11/R12 replica/realtime recovery | Core/edge joint revision/outbox, two-replica delayed-build and live subscription outage/revoke tests remain required. |

The 14 public acceptance cases are executable specs, not claimed passing for the unfinished
P2/14 distribution. Required current-head CI and final exact source-graph validation remain
mandatory. No retry/settle budget, deadline or assertion is relaxed, and no Phase2 tag/release
is created here.
