# P2.18 — Rate limits (security)

> **Status:** ⚪ Draft for Craig and independent security review. No implementation approval;
> no live acceptance result. The extractor must not implement this slice in Rust.
> **Repos:** kn-edge, kn-core (background durable ledger + vendored definitions), kn-identity (owned definition), kn-sdk-rust
> (shared mechanism if needed), kn-protocol, kn-dev · **Extractor:** authz_implementation,
> distinct slice18 extractor task, 2026-11-03 · **Implementer:** a different session, unassigned.
> **Reference:** `kelta-io/kelta` at `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505`.
> Historical acceptance: `kn-acceptance` `222d884`, `platform/tests/rate-limits.spec.ts`.

**Architecture decision — 2026-11-03:** Craig selected **synchronous shared admission**
(alternative A), accepting up to two bounded Core calls on finite-budget request paths and
Core/database availability as part of admission. See the [decision record](18-admission-decision.md).
This is architecture direction, not approval of every rate/burst/exemption policy or of a
finished implementation spec. D1–D3, complete contracts, independent security review and
actual throughput/fault proofs remain outstanding.

**Technical rewrite in progress:** the previous no-hot-quota-RPC/background-credit mechanism
below is superseded and must not be implemented. Its job inventory, accuracy oracle, B1,
cold/paired-key cases, policy bounds and cardinality requirements remain requirements; they
cannot be relaxed to make the new implementation pass. The old mechanism is retained only
as review history until the synchronous spec replaces it. See the
[executed counterexamples and alternatives](18-admission-alternatives.md).

Abbreviations: `G/` = reference `kelta-gateway/src/main/java/io/kelta/gateway/`;
`A/` = `kelta-auth/src/main/java/io/kelta/auth/`. Reference paths below are evidence of jobs,
not compatibility requirements. Next inputs: spike `h-no-redis/RESULT.md` §4/Recommendations;
`specs/p1/04-settings.md` Appendix A; p2/06, p2/13, p2/14 and p1/10. Proposed design/product
choices below require the reviews in §5 before an implementer starts.

## 1. Scope

Inventory: `edge.rate-limiting`, plus the API-rate/usage part of
`core.tenancy.governor-limits` (the rest is slice06). Protect a tenant from a runaway member,
protect unauthenticated paths and sign-in pages from a single client, let operators exempt
trusted infrastructure and change budgets live, and tell a rejected client when to retry.
No Redis, external rate-limit service or network call on a request's rate decision.
Next-only black-box cases: `acceptance/platform/tests/rate-limits.spec.ts`, tagged `@p2-18`.
They are executable proposed requirements; typecheck/discovery is not a live pass.

### Budget semantics (recommended; D1/D2 need Craig)

For finite effective `quota.api-calls-per-day = D > 0`, the fleet sustained rate is
`r = D / 86400` requests/second. Burst is `B = max(1, ceil(r × burst-seconds))`.
Default burst-seconds is 10 (spike recommendation), rather than five minutes of accumulated
work. GCRA consumes only admitted work. User rate is `r × user-share`, and user burst is
`max(1, round(B × user-share))`, capped at B, with half rounded upward; share1 disables the
extra user check. JWT and PAT for the same verified `(tenant UUID,user UUID)` share one key.
`D = null` skips tenant/user rate checks; metering continues. `D = 0` refuses every otherwise
admissible tenant API call, even the first: no implicit minimum-one loophole. IP protection
still applies independently. A finite GCRA wait produces `Retry-After: ceil(wait seconds)`,
at least1. With zero capacity no finite retry time exists, so omit Retry-After/reset and
explain that a budget change is required. A platform admin recovers a tenant via slice06's
cross-tenant settings route from the platform tenant; there is no rate-limit bypass of Cedar.
Do not set the platform tenant to zero without an operator recovery plan.

This is a **rate envelope derived from a daily allowance**, not an exact UTC-day hard cap.
The existing UTC-day usage is advisory: edge `ApiCalls` already counts forwarded API calls
and sends each delta batch once to `/internal/quota-usage` (p2/06). No query of that eventually
consistent number may authorize a request. An exact daily financial/entitlement cap would
require a separate reservation/durability design and changes to approved06; D1 asks Craig
explicitly rather than silently promising it. `tenancy.request-concurrency` remains a
separate Core per-process in-flight cap (`503 TENANT_CONCURRENCY_LIMIT`), never a substitute.

### Settings and runtime inputs

Definitions are protocol-first. Use the existing setting API, precedence, protected-value
checks and ConfigChanged invalidation; no bespoke rate-limit CRUD route or environment knob.
P/T/N mean platform/tier/tenant; all schemas reject unknown properties. Definitions are
owned by kn-edge except the existing planned identity key, owned by kn-identity. The Edge
reads that key just as identity reads Edge's request-body limit (13). This avoids a second
limiter on issuer traffic and a new forwarded-IP trust contract.

| Key | Scopes / exposure | Schema and seeded default |
|---|---|---|
| `quota.api-calls-per-day` | P/T/N, protected/admin | existing06 integer≥0 or null; existing tier defaults unchanged |
| `edge.rate-limit.user-share` | P/N, admin | number >0 and ≤1, default0.9; tenant may tighten or disable the extra member cap, never increase the tenant rate |
| `edge.rate-limit.burst-seconds` | P/T/N, protected/admin | integer1–300, default10; one conserved burst per fleet key, not per replica |
| `edge.rate-limit.exempt-cidrs` | P, protected/platform | unique literal CIDR/host array, max1000, default[]; IPv4/IPv6 including mapped IPv4, no DNS |
| `edge.rate-limit.ip-path-budgets` | P, platform | array max256 of `{surface,pathPrefix,requestsPerMinute,burst}`; surface `app`, `issuer`, `global`; absolute normalized prefix≤1024 bytes; positive integers1–1000000; burst≤requestsPerMinute; unique surface/prefix |
| `identity.rate-limit.login-page-per-minute` | P, platform | integer0–1000000, default60; 0 disables only this GET/login rule; burst=min(limit,10) when enabled |
| `edge.rate-limit.sync-interval-ms` | P, protected/platform | integer100–5000, default1000 |
| `edge.rate-limit.member-ttl-ms` | P, protected/platform | integer300–30000, default3000; at least3× sync interval, validated as a coherent snapshot |
| `edge.rate-limit.max-active-keys` | P, protected/platform | integer1–4096, default1024 per replica; never silently evict outstanding debt |
| `edge.rate-limit.idle-seconds` | P, platform | integer60–86400, default300; eviction also requires fully refilled debt |

IP defaults retain planned p1/04 jobs: global `/actuator/health` 100/min burst10;
app `/api/modules/webhooks`300/10, `/api/modules/.well-known`120/10, `/api/webhooks`300/10,
`/api/webhooks/mail`600/10, `/api/webhooks/ses`600/10. Later module/webhook readers are not
implemented here; a policy for an unrouted path never creates a route. Explicit empty list
turns off just these generic IP rules. Future Phase5 owns portal/federation/reset definitions
and live endpoints, listed in §4; they join the same mechanism when those routes exist.

`surface` uses Edge's validated request-scope classification: app paths exclude a resolved
or syntactically valid tenant slug; issuer paths exclude its configured issuer base and
optional tenant slug; global paths are origin-relative. Match the canonical path used by
routing, ignore query, require a segment boundary (`/a` matches `/a` or `/a/...`, not `/ab`),
and choose the longest prefix. Reject ambiguous duplicate/encoded/dot-segment setting paths;
malformed request paths remain existing400s. Policy keys include surface + prefix, not raw
unbounded URL or query. IP keys are shared across tenant slugs for the same policy so rotating
slugs cannot multiply a source's public budget. Authenticated quotas use verified UUIDs,
never user-supplied identity headers, email, token ID or IP.

All public entry uses Edge. Limit GET of the canonical issuer `/login` page for every tenant
with the identity setting; password-form POST is not counted by that special rule (identity's
existing credential/account lockout is separate). No claimed protection of a direct externally
exposed identity listener: deployment must keep that listener private, as the existing topology
requires. Internal service routes and liveness/readiness probes remain exempt; root health
may use its default generic policy. CORS preflight remains Edge's local preflight, with no
API quota charge; a normal OPTIONS forwarded as an API route counts normally.

### Admission and lifecycle invariants

1. After existing framing/path normalization and the existing trust-aware client-IP resolver,
   evaluate a matching IP bucket before credential/tenant-dependent expensive work. Do not
   trust arbitrary X-Forwarded-For/Real-IP or turn an exemption into an authentication bypass.
2. After existing current tenant/principal/Cedar admission, evaluate user and tenant budgets.
   Check all applicable local GCRA states before committing their charges; a rejected request
   consumes no other member/tenant budget. IP attempt charging remains separate, because
   unauthenticated/rejected traffic is precisely the work it protects.
3. Charge once when forwarding a tenant API request, regardless of upstream response status;
   Edge-local errors and rate refusals add no API usage. Never retry/duplicate a write to spend
   another allowance. Upstream response headers cannot override Edge's limiter headers.
4. Exempt CIDRs bypass tenant/user and generic IP buckets, preserving the reference job, but
   not identity's login protection unless explicitly approved in D3. They never bypass14,
   tenant suspension, protected settings or ordinary request guards. Default exempts nobody.
5. A live setting change updates every replica only via the existing ConfigChanged path.
   Preserve outstanding GCRA debt on policy/share changes and membership changes: changing
   a value, deleting/recreating its value, joining or restarting must not mint a fresh burst.
   A newly observed key starts drained while peers report activity. Stale policy epochs cannot
   publish shares after a newer settings snapshot. Invalid source snapshots make affected
   admission503; never keep an obsolete allow-all policy.
6. Membership/demand heartbeats are soft state, but admitted-credit reservations and debt
   are durable state. Use the protocol below; heartbeat TTL or a fresh incarnation cannot
   reset a budget. Offered demand is scheduling input only, never permission to mint tokens.
7. On config loss, incomplete replay, missing ledger, ambiguous reservation or expired lease,
   affected local admission is503 `RATE_LIMIT_UNAVAILABLE`. Existing14 closure always wins.
   A known conservative reservation may be used only while all required policy/follower guards
   and its own deadline remain valid; no cold fallback to a full in-memory bucket. Restore
   those barriers before reopening. Ordinary429 means an exhausted usable budget, not an
   unknown/missing allocation masquerading as a proven global limit.
8. Bound demand heartbeat bytes to512KiB and active keys to the setting; also bound each
   durable head to64KiB/64 active reservation owners and bounded exact numeric fields.
   At capacity, new keys receive503, existing safe reservations continue. Never evict debt
   or silently truncate a heartbeat to make room. Only fully refilled, unreserved idle heads
   can be collected under the protocol below. Metrics distinguish429, unavailable state,
   cardinality, sync/ack age, peers and lost advisory usage batches without raw identity keys.
9. Success on a finite tenant budget carries `X-RateLimit-Limit` (fleet burst),
   `X-RateLimit-Remaining` (this replica's approximate usable remaining, 0..burst), and
   `X-RateLimit-Reset` (Unix seconds when that local burst refills). A429 reports the denying
   policy's corresponding values, remaining0 and true finite Retry-After; API errors follow
   JSON:API1.1, code `RATE_LIMIT_EXCEEDED`, no record changes. Non-API/page responses use the
   existing Edge error renderer, status429; do not return a JSON:API body as successful HTML.
   Headers are approximate, never a proof of global remaining capacity. CORS exposes the
   existing X-RateLimit-* and Retry-After list. Auth failures preserve401/403/404 and14 rules.

### Durable whole-credit reservation protocol (proposed, requires independent review)

The spike's demand-weighted fractional shares are **not** sufficient for B=1 or a whole-fleet
restart. Replace fractional burst ownership with a durable credit ledger around the same
continuous-refill/GCRA-equivalent rate envelope. The local request gate spends whole credits;
background workers coordinate/refill/transfer them. This is a design proposal, not measured
proof or permission to weaken the oracle.

**One authority per typed key.** Recommend a PostgreSQL reservation ledger behind existing
Core's authenticated internal background API, not a new service. NATS carries soft demand
and membership only. Each hashed typed key has a versioned head containing a never-reused
ledger UUID, policy epoch/parameters, exact checked balance `c`, fenced coordinator identity
and epoch, and reservation UUID/owner-incarnation/version records. A reservation records
cumulative granted `g`, acknowledged spent `s`, and returned `u`; outstanding is `g−s−u`.
At most64 owners/head; represent exact ranges/counts, not one document per token. Checked
arithmetic never rounds fractional capacity up. Every mutation conditionally updates the
expected head revision and coordinator epoch in one durable transaction. Conflicts reload
and recompute only in the supervised background worker. No request calls Core, SQL or NATS,
or waits for remote allocation; no usable local credit means503 and bounded retry hint.

Tenant/user heads use target-tenant RLS/TenantTx; anonymous global-IP heads use a separate
infrastructure table and labelled platform transaction, never a sentinel tenant or promoted
API actor. The closed internal endpoint authenticates service identity, validates typed key,
current policy and coordinator fencing, and is absent from public Edge routes. Group a batch
by tenant and keep global infrastructure batches separate; no cross-tenant executor leaks.
Commit must precede a grant response. Lost responses reconcile the same operation UUID and
cumulative counters; they never allocate a replacement as if the first commit did not happen.
Holding reservations across user/tenant heads is safe without a cross-head SQL transaction:
only the local atomic two-key admission spends them, while unused holdings occupy capacity.

**Persistence/fault model.** Current `compose/infra.yaml` pins NATS2.11.9 at
`sha256:777787bbb4c7c4083ec2213b0b8b14151617610a3e0d85776bd995cd46599c73`, single server,
JetStream/store-dir enabled, with no sync override. FileStorage and replica count alone do
not make PubAck power-loss durable ([official NATS durability warning](https://docs.nats.io/learn/jetstream/surviving-node-loss)).
Pinned2.11.9 parses `sync_interval: always`, but defaults to two-minute syncing; source also
contains a flush-path Sync call whose error is not propagated. Setting that option alone is
not an audited durable-ACK proof ([pinned parser](https://github.com/nats-io/nats-server/blob/v2.11.9/server/opts.go),
[pinned filestore](https://github.com/nats-io/nats-server/blob/v2.11.9/server/filestore.go)).
The spike and healthy-OS process restart therefore do not qualify NATS as the debt authority.
A future NATS alternative needs separate reviewed ACK/fsync/failure evidence and full-cardinality
measurements with its actual persistence settings; it cannot silently replace this authority.

The existing PostgreSQL15 deployment is the recommended durable authority, conditional on
verified `fsync=on`, `full_page_writes=on`, effective `synchronous_commit=on`, persistent storage
and a storage stack honoring flushes ([PostgreSQL15 WAL durability contract](https://www.postgresql.org/docs/15/runtime-config-wal.html)).
Verify these at startup and enforce the effective ledger transaction commit setting through
a closed SDK operation. Unknown/off settings close allocation. Supported faults include process,
OS/power restart with intact flush-honoring storage, delayed/lost responses and network partitions.
An HA promotion must retain every acknowledged ledger commit through synchronous durable
replication, or stay closed; asynchronous failover is not covered. Destruction of durable media,
PITR/snapshot rollback and Byzantine storage/clocks are outside transparent recovery. A bucket
or database UUID alone cannot detect restoration of an older head with the same identity.
Such restoration requires operator fencing of all old owners and a reviewed recovery generation/
maximum-debt-horizon procedure before allocation; no automatic empty/full-burst reprovisioning.
Fault fixtures must distinguish process restart, actual durable-storage recovery and unsupported
rollback, and demonstrate closure for the latter rather than advertise impossible detection.

Let `o` be the sum of **all outstanding whole credits**, including spent-but-not-acknowledged
credits. Always maintain `0 ≤ o ≤ B` and `c ≤ B−o` (c may be negative while preserving older
policy debt). The capacity occupied by an outstanding credit cannot refill somewhere else.
At a conservative elapsed interval Δ, refill `c = min(B−o, c + rΔ)`. Each CAS does refill before
its other operations. A reservation of k whole credits requires `floor(c) ≥ k`, subtracts k
from c, and adds k to o in the same CAS. That reservation may then authorize at most k local
successful spends, atomically under the local user+tenant gate; refusals spend neither.
For IP rules, attempt charging remains independent. No demand/share rounding is in this
permission calculation.

**Spend acknowledgments and returns.** Each command carries reservation UUID, owner incarnation,
policy/coordinator epoch, monotonic owner command version and cumulative spent/returned counts
(or exact disjoint ranges). Every CAS checks `0 ≤ s+u ≤ g`, nondecreasing s/u/version and
no overlap between spent and returned credits; inconsistent commands reject atomically.
An accepted spent delta decreases o without increasing c: refill starts at ledger acknowledgment,
not an untrusted caller timestamp. Before reporting unused returns, permanently fence those
credits under the local spend mutex. Only the newly accepted cumulative returned delta decreases
o and increases c. Duplicate commands and lost-reply retries carry identical cumulative values
and return the prior result/no delta. On CAS conflict, recompute against current s/u; never replay
a previously calculated refund delta. Owner command versions cannot skip an earlier outstanding
range into a contradictory spend. Unknown/closed/old-epoch commands cannot create credit.
A crashed/expired owner's ambiguous remainder is consumed, not refunded: after its spend
window is certainly fenced, reduce o with c unchanged. Preserve terminal counters/tombstones
until no command can affect a live ledger generation; UUIDs are never reused.

**Lease timing and pause safety.** Each owner records its local spend deadline **before**
sending its background reservation/renewal request: `start + L`, never response-time + L.
A delayed reply must match its live nonce, policy/follower epoch and incarnation, and arrive
before that original deadline or it is discarded. Renewing retains consumption counters; it
never replays the original granted count as fresh credits. Every local spend checks deadline
and epochs in the same local critical section as debit, even after SIGSTOP or a long pause.
The operation is ordered deliberately: check all required whole-credit availability, make an
irreversible-for-rebalancing tentative bundle debit, THEN take the final continuous-clock/
epoch samples. Only a successful final validation commits admission at that earlier debit
point; no forwarding occurs before it. A pause between debit and validation therefore denies
on resume after expiry. A pause after successful validation delays an already-admitted request,
not a new spend after transfer. Failed validation fences/returns only proven-unused credits
through the protocol above; ambiguous expired state may be conservatively burned, never
refunded. Ordinary member/tenant denial with no available bundle does not debit another key.
Tests must pause at both instruction boundaries and measure admission time, not completion
or delayed network-forward time. Reading a lease clock first and decrementing after a pause
is invalid; a mutex by itself is not a remote fencing proof.
Use a suspend-aware continuous monotonic clock. On Linux use the CLOCK_BOOTTIME semantics,
not a suspend-stopping CLOCK_MONOTONIC/ordinary timer assumption ([Linux clock contract](https://man7.org/linux/man-pages/man2/clock_gettime.2.html)).
An unsupported/unhealthy clock closes admission; wall-clock corrections cannot lengthen a
lease. The trusted-host assumption is explicit: continuous-clock relative rate error is bounded
byρ=0.001, including VM clock behavior. Failure to meet that bound or detected discontinuity
requires closure/resynchronization, not a guessed peer time. Arbitrary/Byzantine host clocks
are outside this lease model and may not be advertised as tolerated.

A reclaimer first observes a specific reservation version/revision and starts its own
continuous-clock timer AFTER that read. It may close/reassign only after at least
`L × (1+ρ)/(1−ρ)` local elapsed time, then CASes a current head that still contains exactly
that reservation version. Any renewal/new version cancels the old timer. This conservative
observation wait proves that the original owner's pre-request deadline has passed without
using either peer wall clock. A paused reclaimer may wait too long, never too little. A stale
CAS cannot overwrite a renewal or handoff. An old owner resumed after transfer finds its
local deadline expired; it cannot spend an old credit before its next async callback runs.

**Coordinator/recovery.** Exactly one active fenced coordinator identity/epoch owns a key
(or shard whose ownership is checked by each head). All grant, ack, return, renewal and policy
commands serialize through it. In healthy operation batch commands into ONE CAS per interval A;
per-event writes cannot repeatedly discard the refill interval. Ownership changes use conditional
revision updates and a new fencing epoch; an old coordinator reading a newer head cannot adopt
that epoch. Its old in-flight mutation either commits before the fencing update and is retained,
or fails. Replaying an unconfirmed grant never creates a fresh reservation.

Refill Δ is nonzero ONLY when the current head revision equals this coordinator's EXACT last
successfully acknowledged revision, identity and epoch. Measure local continuous elapsed time
AFTER that acknowledgment and BEFORE sending this CAS, divide by `(1+ρ)`, and round down.
Those endpoints lie between durable commits. Any intervening writer, conflict, new read,
unacknowledged response or coordinator change discards that unproven interval and reanchors
at zero; a read is never proof of elapsed refill. Takeover restarts conservative reservation
observation timers. No peer/server absolute wall timestamp refunds or expires credits.

**B=1, fairness and availability.** Exactly one whole credit can be outstanding in the entire
fleet, not1/replica and not a fraction rounded down forever. Offer-only demand messages may
request ownership; the coordinator gives the single credit to a live demanding owner and
uses FIFO/age-fair rotation to transfer proven-unused ownership. A nonowner with
no local grant returns503, triggers only asynchronous demand, and gets a bounded reallocation
retry hint; it does not report a fictitious429 or round itself up to1. Under continuous demand,
use a finite FIFO/age-fair rotation with no overtaking by newly demanding owners. For N stable
continuously demanding owners, a requester with q owners ahead waits at most `(q+1)/r_eff`
plus N conservative lease/control handoffs after prior debt drains, with q<N and measured
healthy service rate r_eff. The bound scales with GLOBAL whole-credit refill intervals: at
one credit/day, four owners require roughly four days per full rotation, not one day. No
finite healthy bound is promised during partitions, coordinator recovery or unbounded churn;
recovery resumes retained order, not a reset that perpetually starves the same owner. Tests
must pin each replica, not rely on random load-balancer luck.
This trades a transient retry on low-burst nonowners for no minted capacity; the operational
contract must say so. B=0 gives no reservation; null skips this ledger but still meters usage.

For larger B, allocate whole-credit pools using current offered demand (spike EWMAα0.3 and
ε5% are starting scheduling recommendations). Only valid ledger balance authorizes allocation.
Idle owners return fenced unused ranges to satisfy others; member TTL/departure is just a
reclaim hint, never permission to refund. Tenant demand excludes attempts that already lack
user permission/credit, so a denied hot member cannot hoard other members' tenant allocation.

**Policy epochs and GC.** A settings observation closes the local gate first. Put the head in
DRAINING; no new reservations. Fence/close all old versions, conservatively charge ambiguous
ones as above, and only then activate the new parameter epoch. A returned credit racing a
new epoch is accepted only against its still-open exact old reservation; otherwise ignore it,
never add it to the new ledger. Preserve the old virtual completion/debt duration in checked
exact arithmetic when converting rate/burst parameters. After old outstanding reservations
are closed, let `d=(B_old−c_old)/r_old`; for positive new rate use
`c_new=min(c_old, B_new−r_new×d)`. This preserves both prior absolute capacity and debt
time, rather than granting a new burst. During zero/null retain the last finite shadow
ledger and conservatively age its debt; do not delete it and restart full on reactivation.
If the preserved debt exceeds the new burst horizon, c stays negative until that debt drains.
Null/zero transitions do not erase old debt or reopen14. New observed policy records supersede
old ones monotonically; delayed prior-epoch compiles/replies cannot install afterward.

Do not TTL the durable heads. GC requires no open reservation, all conservative owner deadlines
passed, no draining epoch, full refill/debt cleared and idle threshold reached; CAS-delete the
exact head. Unknown old reservation IDs remain non-refunding no-ops. Never reuse ledger UUIDs.
Loss/recreation of the ledger is not a new installation: register its generation in Core's
infrastructure state at provisioning; missing/mismatched state closes allocation. This detects
missing/recreated state, not same-identity historical rollback; apply the recovery fault model
above. Migrations/bootstrap reruns cannot reset balances or generations.

**Throughput budget and mandatory measurements.** In the healthy batched coordinator, A is
local continuous-clock seconds waited AFTER its last successful durable CAS reply before the
next send; `A = min(sync-interval, (B/r)/50)`. J is an upper bound in the same clock units on
full Core HTTP + SQL durable-commit roundtrip, including real storage flush and scheduling.
Require measured J≤A/20 and owner acknowledgment age≤2(A+J). Credited time is at least
A/(1+ρ); the real cycle is at most (A+J)/(1−ρ). Thus timing alone gives
`r_eff ≥ r × (1−ρ)/(1+ρ) × A/(A+J) ≥ 0.950r` for ρ=0.001, not0.951r.
This conditional calculation is not a measured total-throughput proof: reservation occupancy,
integer scheduling, competing traffic and clock instrumentation must fit inside the remaining
margin. The actual central-oracle requirement remains UNCHANGED ±10% in every specified
measurement window. Default10s burst gives A≤200ms; low B follows its actual B/r horizon.
Measure real durable Core/PostgreSQL operation at maximum configured cardinality, both
topologies, including coordinator failover, cold keys, delayed ack/return and sustained B=1
fairness. The cheap spike heartbeat is not this benchmark. Failure means revise the mechanism
or explicitly reviewed supported limits; never widen the oracle, hide starvation or claim pass.

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | Shared tenant budget, independent of source IP and credential type; another tenant has its own. | `G/ratelimit/RateLimitFilter.java:118-192`; historical Tenant API budget cases |
| R2 | One member cannot exhaust the entire tenant allowance; rejected member traffic does not spend tenant allowance; default share0.9, share1 disables extra cap. | `G/ratelimit/RateLimitFilter.java:51-103,164-216`; archived hardening landed notes |
| R3 | Public path limits use the longest configured prefix and independent per-IP/prefix keys; another IP/prefix still works. | `G/filter/IpRateLimitFilter.java:33-43,161-218` |
| R4 | Trusted infrastructure CIDRs may bypass gateway rate limiting; default none, literals only, IPv4/IPv6 supported. | `G/ratelimit/RateLimitExemptionService.java`; reference README env table |
| R5 | Per-IP sign-in page protection does not consume the password-form POST; login lookup abuse is bounded. | `A/filter/PortalPublicRateLimitFilter.java:61-64,297-312` |
| R6 |429 has an honest retry delay; continued rejects must not perpetually extend the wait. | `G/ratelimit/RedisRateLimiter.java:31-50,100-134`; `RateLimitWindowIntegrationTest` |
| R7 | Tenant admins cannot raise protected plan quotas; tier defaults and target-tenant overrides resolve live. | historical Tenant API budget cases; approved06 R1/R3/R11 |
| R8 | Accepted forwarded API work updates tenant UTC-day usage, including unlimited tenants; rejected work does not. | `G/ratelimit/RateLimitFilter.java:241-242`; Next `usage.rs`; approved06 R13 |
| R9 | Fleet replicas share one effective allowance, including joins, skewed traffic and broker interruptions. | reference Redis shared-key mechanism; inventory's missing two-replica proof; spike h measured scenarios |

## 3. Deliberate changes

| # | Change | Visible? | Why |
|---|---|---|---|
| C1 | GCRA-equivalent continuous refill with durable whole-credit reservations instead of fixed windows; exact nominal D/86400 rate and configurable10s burst replace `(D/288)*5` per300s. | yes | reference formula admits about5× nominal day; spike h recommends smoothing; D1/D2 need approval |
| C2 | UUID binding and atomic user/tenant charge, no spending user budget on a tenant refusal. | yes | changing JWT/PAT/email must not double capacity; reject traffic cannot sustain lockout |
| C3 | Settings replace env grammar; bad CIDR, duplicate/path or inconsistent timing rejects whole write/snapshot rather than silently skipping protection. | operators | existing settings contracts; no partly disabled typo |
| C4 | Edge owns public issuer-page enforcement, all GET/login pages protected; source trust is the existing Edge resolver. | yes | Next has one public entry, unlike separate reference auth ingress; no new unsigned IP forwarding trust; no duplicate limiter |
| C5 | Approximate bounded fleet envelope (±10% in defined measured windows), not a strict global counter; unavailable safe state is503, not fail-open. | yes | spike h result, security, no synchronous network on hot path;14 always wins |
| C6 | JSON:API errors on API paths, unified `RATE_LIMIT_EXCEEDED`; remove reference public `error.status` numeric envelope and fixed-window header claims. | yes | Next standards/contracts; genuine finite Retry-After and approximate headers |
| C7 | Boundary-aware canonical prefixes, explicit surface, bounded hashed keys, unchanged probes. | yes | avoid sibling-prefix/encoding bypass, preserve operational availability and bound anonymous cardinality |
| C8 | `null` unlimited and0 denied; usage remains advisory existing06 batches, not a newly advertised strict UTC-day ceiling. | yes | approved06 schema/consumer seam; no minimum-one surprise or false accounting guarantee; D1 |

## 4. Not ported

| What | Why | Evidence / destination |
|---|---|---|
| Redis Lua windows, Redis health/deployment dependency | replaced by in-process admission + Core/PostgreSQL background reservations, no per-request remote counter | ROADMAP/spike h |
| Governor-limits endpoint/page; fire-and-forget daily Redis counter | existing generic settings usage/tier admin routes and Edge batching | approved06; current Edge `usage.rs` |
| Portal signup/magic-link/challenge, federation and password-reset endpoint budgets | jobs retained with their engines in Phase5; no fake routes/unused implemented readers now | p1/04 A identity rows; p2 README phase boundary |
| ALTCHA/honeypot, WAF/behavioral bans, deployment ingress annotations | separate portal/deployment scope; a limiter does not replace those controls | archived hardening §1/landed notes |
| Per-route authenticated entitlement multipliers | reference explicitly skipped unused shape; per-path public budgets + tenant/user rate already cover jobs | archived hardening landed notes |
| AI request quotas and other module-specific keys | same mechanism can be reused when their engines ship | spike h inventory row5; later modules |
| Strict UTC-day transactional billing cap | not provided by the reference or approved06's advisory reporting | D1 explicitly asks product scope; requires separate contract if chosen |

## 5. Open questions — Craig, after reviewing this draft

These are product decisions, not implementer permission to choose silently. Recommend:

- **D1 — allowance meaning.** Keep approved06's approximate rate envelope with advisory UTC-day
  usage, and describe it honestly in quota/help text. A strict reset-at-midnight hard cap is a
  different product promise and requires durable reservations/report idempotency before code.
  Confirm whether that stricter promise is required now.
- **D2 — throughput/burst.** Correct the reference5× formula to nominalD/day and default10s
  burst, with protected tier/tenant override up to300s for bulk integrations. This changes
  observable throughput and requires reviewing tier values against real integration needs.
  For PROFESSIONAL's current100000/day, this means about1.16/s and a12-call burst instead of
  reference1735 calls per5min. Measure normal admin-page startup fan-out and bulk jobs before
  choosing values; the proposal must not silently break those user jobs.
  Alternative: temporarily preserve5× throughput via explicit seeded quota values, never an
  unexplained multiplier. Confirm recommended nominal rate/default burst.
- **D3 — exemption breadth.** Preserve gateway tenant/user/public-IP exemptions but keep the
  login-page limiter non-exempt, so a broad infrastructure CIDR cannot disable sign-in abuse
  protection. This is narrower than an exemption for every budget; confirm the distinction.

Independent security review must inspect identity/source trust, debt conservation on setting
changes/restart, bounded state and membership/outage behavior, protected settings, the exact
measurement oracle and the cumulative14 fail-closed relationship. No merge as approved, no Rust
implementation and no acceptance claim before Craig's spec approval and that review resolve.

## 6. Test map

Every R/C row maps below; tests named `it::...` are mandatory implementer tests, not already
existing/passing claims. Full proposed black-box cases are in this PR.

| Rules/changes | Test | Where |
|---|---|---|
| R1,R7,C1,C8 | `rate-limits.spec.ts › finite tenant rate returns429 with coherent headers and another tenant remains usable`; `› zero blocks while null is unlimited and target settings can recover it` | Next platform HTTP |
| R2,C2 | `› one verified user cannot consume the tenant by rejected hammering`; `it::jwt_pat_same_uuid_and_atomic_two_budget_commit` | Next HTTP; Edge unit with fake monotonic clock |
| R3,C7 | `› public IP policies choose the longest canonical prefix without sibling or tenant multiplication`; `it::encoded_paths_and_trusted_proxy_chain`; `it::ip_other_prefix_and_other_ip` | Next HTTP; Edge integration |
| R4,C3 | `› trusted-network exemption skips rate budgets but never authentication`; `it::ipv4_mapped_v6_cidr_and_untrusted_forwarding_do_not_exempt`; `› definitions reject invalid policy/CIDR/share inputs atomically` | Next HTTP; Edge unit |
| R5,C4 | `› sign-in GETs have their own IP budget while password POST keeps its ordinary response`; `it::issuer_host_and_path_share_one_normalized_login_budget` | Next HTTP; Edge/identity integration |
| R6,C1,C6 | `it::rejected_hammering_does_not_extend_gcra_wait`; `it::retry_after_rounding_and_zero_no_infinite_header`; HTTP429 envelope/header checks | Edge virtual-clock unit; Next HTTP |
| R7,C3 | `› definitions are runtime settings with protected quota and burst controls`; existing06 tier/target override cases; `it::all_replicas_apply_new_policy_epoch_without_fresh_burst` | Next HTTP; Edge integration |
| R8,C8 | `it::only_forwarded_api_work_counts_once_even_upstream_error`; existing `usage::tests` UTC rollover/batches/drop tests; `› zero blocks while null is unlimited and target settings can recover it` | Edge unit; Next HTTP |
| R9,C5 | `it::three_replicas_weighted_demand_matches_central_gcra_within_ten_percent`; `it::join_leave_crash_and_restart_preserve_debt`; `it::one_credit_has_one_owner_and_bounded_fair_handoff`; `it::disconnect_stalled_echo_gap_never_mints_full_shares`; `it::rate_state_cannot_reopen_authz14_loss` | durable Core/PostgreSQL ledger + NATS demand + three production controllers, deterministic workload oracle; actual proxy fault fixture |
| C5,C7 | `it::cold_membership_is_unavailable_until_coherent_echo`; `it::max_keys_payload_and_idle_eviction_never_drop_debt`; `it::stale_policy_build_cannot_publish_after_newer_epoch`; `it::delayed_grant_sigstop_suspend_and_leader_change_are_fenced`; `it::return_ack_epoch_gc_races_never_refund_twice`; `it::missing_ledger_identity_never_cold_resets`; `it::exact_ack_anchor_and_fenced_batch_coordinator`; `it::duplicate_return_conflict_and_lost_reply_refund_once`; `it::four_owners_one_daily_credit_fair_rotation`; `it::durable_commit_restart_and_unsupported_rollback_close` | Edge unit plus real durable-ledger integration |
| C6,C7 | `it::rate_headers_override_upstream_and_remain_cors_exposed`; existing framing/tenant/body/auth route tests unchanged; `it::probes_internal_preflight_do_not_spend_api_budget` | Edge integration |

Fleet accuracy is **not** asserted by a few successful HTTP calls. Implementer must retain the
spike's central-GCRA oracle and fixed offered workload, three processes with70/20/10 skew,
0.8×/1.2×/2× load, hot-user/public-IP/exempt scenarios, joins/leaves/crash,15s broker loss plus
demand shift, full recovery and measured heartbeat cardinality at the configured limit.
Record every60s post-warmup window, require offered underload not needlessly rejected beyond
10% and accepted counts within±10% of the central oracle. Record short transient windows
separately: never hide overspend in a long average or extend bounds after a failure. Virtual
clock tests prove no lockout/debt loss exactly; genuine multi-process runs prove the actual
transport. Tighten/revise the design through review if those tests fail; no retries, skipped
deny cases, extra replicas used as an accidental throughput multiplier, or fake shared state.

A final candidate must run public HTTP cases and real multi-replica fault scenarios in split
and all-in-one topologies, with exact candidate provenance (39) and zero selected skips.
Draft/extracted tests have not run live.14 acceptance remains a separate required gate.

## 7. Contracts touched

Protocol-first follow-up after approval (this draft does not change runtime contracts):

- `packages/system-modules/kn-edge/platform/setting-definitions.json`, identity-owned login
  definition in `kn-identity` package; strict schemas for structured IP policies and timing
  validation, defaults as above, matching Core vendored and service copies.
- Error catalog:429 `RATE_LIMIT_EXCEEDED`;503 `RATE_LIMIT_UNAVAILABLE`; OpenAPI shared error
  responses document finite Retry-After/approximate X-RateLimit-* and zero-budget omission.
- Versioned bounded rate-demand and durable CAS-head/reservation schemas, incarnation/policy
  epoch, cumulative spend/return counters, hashed typed keys and exact debt arithmetic;
  Core internal batch API, tenant-RLS and separate global infrastructure tables, conditional
  coordinator/head fencing and ledger-generation validation. Durable commit/HA/recovery fault
  model, continuous-clock lease assumptions and non-TTL debt retention documented.
  No public inspection/reset endpoint, caller-selected policy text or arbitrary ledger-key API.
- Existing `openapi/internal/quotas.yaml` remains delta-once/advisory. A D1 strict-cap decision
  must revise it explicitly; do not retry it into a supposed exact admission counter.
- Existing Kn-Assertion/principal/tenant Cedar contracts stay authoritative. No caller-supplied
  IP exemption or identity boolean is added. Public route classification uses the existing
  route registry and reserved API prefix contract (13), with no service hardcoded route list.

## 8. Docs to update

Edge authorization/operations and settings docs: actual scope/order, trust, grace/membership
rules, capacity, approximate headers and measurement evidence; identity sign-in protection
and private listener boundary; Core quota help text/settings provenance; protocol contracts;
SDK mechanism docs if extracted. This spec's reviewed/build status, authz14 interactions,
platform suite README and inventory delivery notes follow actual merged code and live results.
Root owns the shared Phase2 delivery table. No distribution update, tag or release is part of
this draft. Later implementer must be a different session because this extractor read Java.
