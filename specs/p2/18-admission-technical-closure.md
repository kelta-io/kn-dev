# P2/18 technical closure proposal — not implementation approval

**2026-11-06:** Craig's limits decision makes every budget but the guest budgets unlimited by default. All of this file
applies only on a path with a finite limit; an unlimited path uses none of it (spec → What applies
only once a limit is set). Where an older sentence here disagrees, the spec wins. The preauth bundle's
keys are now `generic-ip`, `login-ip` and `pat-ip`, at most two of them on one request.
An anonymous request on a tenant open to guests sends the request kind `guest` in the postauth place, in
the tenant realm, with the keys `guest-calls` and `guest-records` and no user (spec → Guest budget); its
decision's phase is `postauth`. Core derives those keys from the method, and answers the stale-revision
`503` unless both guest budgets are finite.

This supplements the synchronous draft. It proposes concrete wire/state bounds, separates
actual missing mechanisms from later measurements, and takes its product decisions from spec §5. All13 jobs and
original ±10% windows remain unchanged except the explicitly approved unknown-clock
availability window below and the no-context window (spec §5, P5). The extractor writes no Rust.

The [independent Next-only security review](18-security-review.md) supplies normative trust,
reply-correlation, lock-order and provider requirements, plus unresolved feasibility evidence.
It does not grant security or full-spec approval.

## Closed internal wire contract

[Machine-checkable draft shapes](fixtures/18-admission-contract.schema.json) are provisional
protocol inputs, not published routes. Recommend `/internal/rate-admission/contexts` POST
(create), `/internal/rate-admission/contexts/renew` POST, `/internal/rate-admission/close-through`
POST and `/internal/rate-admission` POST. These must stay absent from Edge's public route table.
`recovery-evidence` is a structured acceptance/operations event shape, NOT a new inspection
endpoint. It records exact rational debt/elapsed; stage active additionally requires complete
scan/fencing and elapsed≥H and the drift-adjusted dispatch horizon by relational checks. Each body is a closed object with a `kind` discriminator; JSON integers never exceed2^53−1.
Create/renew returns201/200 context; admission returns200 allow/deny decision; close returns204.
Invalid shape/fingerprint/sequence is400, unauthenticated transport/assertion401/403, obsolete
context/policy or unsafe authority503. These private statuses are not public rate decisions.
Core maps a proved deny to its structured result; Edge renders429 using the existing renderer.
No arbitrary SQL, caller-supplied rate, caller-supplied exemption, inspection or reset operation.
Edge-side omission of an unlimited bundle, or one with no key left after exemption, is the trusted
service's own decision; no request field asserts it. Exemption is per key: within a preauth bundle
Core computes it from the trusted `clientIp` and its own `exempt-cidrs` (never the login, `pat-ip` or
issuer-surface keys), so `pat-ip` alone from an exempt address matches Core's recomputed set. `patLookup` is true only on a route that authenticates a PAT, and Core refuses it
elsewhere (400).

Limits: request body32KiB after transfer decoding, reply2KiB, no content compression; reject
before allocation/JSON decode. Path is canonical routing path, no query, ≤4096 UTF8 bytes,
matching13's existing maximum request-target ceiling; `maxLength` is additionally checked in
bytes. IP must parse as one canonical literal (mapped IPv4 normalization identical to Edge),
never DNS. `loginGet` must agree with method/surface/canonical issuer-route identity. Actor
assertion uses existing headers and their bounds; the postauth tenant/user fields must match
the original assertion and current14 admission, not merely a service token. Policy revision
is SHA256 of canonical resolved policy plus authoritative revision; it is not an allow token.
Core recomputes match/rates and exemption from current policy, and the revision covers `exempt-cidrs`. No client request headers select context,
sequence or closed-through. UUIDs are lowercase canonical and never reused.

Semantic invariants beyond JSON Schema: deny has a denying key and remaining0; allow has
limitingKey none. A disabled/unlimited bundle is omitted by Edge, not fabricated as a finite
allow. Zero denial has burst0 and null retry. Every finite nonzero decision has checked exact
burst/remaining within0..burst, and any finite retry is conservatively ceiling-rounded. API
output limits must be encoded exactly; integer-overflow policy is503, never saturation that
mints capacity. Fingerprints bind all shape fields except the cumulative close watermark;
raising that watermark on an identical retry must not change or reapply its quota debit.
Server-computed fingerprint also includes verified actor/AMR and context clock epoch.

## Bounded sequence window instead of rate×TTL receipt storage

Retaining every receipt for60s at maximum rates is wasteful. Recommend a **4096-slot sequence
window per (context, realm)**. Realm is global-IP for preauth, target tenant UUID for postauth;
it is derived by the server, never an arbitrary string. Edge maintains independent strictly
increasing sequences per realm. First sequence1 needs no realm-registration RPC: its state
is created atomically with the first admission. The context is registered once, when the
authority is installed or at startup after that, not once per tenant/key. Context lifetime60s, supervised renewal after20s, no renewal after
expiry or unknown clock epoch. An unavailable context answers503 on finite paths; readiness never
fails on it. Existing
context is renewed in place; restart or a lost context creates a new incarnation/context with zero credits (spec → Id-once).

Each durable realm head holds `closedThrough` and highest issued sequence, both 53-bit integers.
An operation must satisfy `closedThrough < sequence <= closedThrough+4096`. Duplicate sequence
must match fingerprint and returns its existing result without another debit. A gap is allowed
within the window. Edge may advance closedThrough only after EVERY sequence through that
number is permanently terminal locally: no retry, no pending callback and no future forwarding
can occur. Edge burns canceled/unknown outcomes and permanently fences their callbacks first.
It piggybacks its monotonic cumulative watermark on the next bundle; idle realms use one
coalesced background close request, bounded separately and never per key/credit. This is an
explicit control RPC, not a hidden third synchronous admission call.

The cumulative watermark must be strictly below the accompanying admission sequence;
advancing beyond or through that very operation rejects before mutation. Core serializes
watermark advance, duplicate lookup and admission within the same realm
transaction. It deletes only receipts ≤the durable watermark and rejects those sequences
BEFORE missing-receipt handling forever while the context can exist. Thus absence after GC
cannot become a new charge. Watermark does not refund debt. Closing an ambiguous operation
may discard its receipt, but cannot undo its committed debit; a subsequently arriving original
transaction either serialized before closure or rejects after closure. A reply already in
flight cannot forward because Edge fenced the sequence before closing it. Persist both fence
and debit history; a plain deleted receipt with no closed watermark is forbidden.

Expiry/fence excludes all future realm operations and renewal; old realm rows can be collected
only after context fencing is durably ordered against all transactions, not merely a wall TTL
or cancellation request. Active operations hold a shared context validity guard and realm-row
lock; context fence takes an exclusive guard. Cancellation/DB stall can delay GC, never license
unsafe deletion. Tenant operations still use target TenantTx; implementing this global read/
shared guard without platform business writes requires a narrow SDK/Core-reviewed read seam,
not a broad PlatformTx→TenantTx conversion. Core's existing Db keeps its pool private and
currently defaults to20s acquire/30s tenant statements: neither meets proposed250ms admission.
The implementation needs deadline-aware begin/lock/statement/commit handling, not only an
outer timeout that leaves an untracked transaction using the connection.

Concrete proposed resource constants for review: at most4096 live contexts/deployment;
at most4097 realm heads/context (4096 active-key tenant realms plus the one IP realm);
at most4096 receipt slots/realm; each receipt≤1024 encoded bytes, realm head≤256 bytes,
ledger head≤1024 bytes. Core global ledger-head cap2^25, retained realm-head cap2^24 and
receipt-slot cap2^26 are explicit infrastructure capacity limits, not entitlement/rate policy.
Cap allocation is atomic; never overshoot, evict debt or remove live closed fences. At capacity
return503 and emit bounded reason metrics. These are proposals requiring memory/storage and
full-cardinality benchmark review, NOT evidence that every simultaneously saturated combination
fits the deployment. No lowering a cap/workload to turn a failed oracle green. Short per-realm
window is a real backpressure bound; demonstrate watermark batching can sustain the maximum
allowed workload without avoidable503, including paused oldest operation. Otherwise this
proposal fails feasibility review and must change before approval. The sequence window avoids
the claimed necessity of retaining rate×60s receipt data, but does not prove throughput itself.

## Clock: concrete recommendation and approved conservative recovery

Observed infrastructure: `compose/infra.yaml` pins stock postgres15 with one persistent data
volume; it has no clock extension, cross-host clock witness or HA promotion controller. Current
SDK timing uses ordinary process/system clocks; no searched shared monotonic DB clock API.
PostgreSQL exposes actual wall time and transaction/statement timestamps, not a documented
cross-reboot bounded elapsed-time oracle ([PG15 datetime](https://www.postgresql.org/docs/15/functions-datetime.html)).
Linux CLOCK_BOOTTIME includes suspend and avoids wall-clock steps; its origin is system boot,
so it does not provide elapsed continuity across boot or unrelated HA hosts ([Linux clock API](https://man7.org/linux/man-pages/man2/clock_gettime.2.html)).
Frequency error still needs a justified bound; the clock name is not a drift guarantee.

Recommend a DB-host clock provider sampled INSIDE the ledger transaction after locks, exposing
`{domainId, bootId, tickNs, lowerElapsedNs, upperElapsedNs, evidenceRevision, healthy}` through
a narrow audited DB function. A small PostgreSQL extension reading CLOCK_BOOTTIME could supply
the same-boot tick/bootId part; this is a new image/extension dependency, not stockPG behavior.
A process-local Core clock cannot replace it across independent Core replicas. Same-boot state
can survive Core/DB process restart and suspend; row updates retain exact anchored tick/domain.
Migrations never require this provider (spec → Installing the rate authority).
Foreign clock epoch closes admission until the conservative recovery below completes;
unknown durable history remains separately closed.
A global sampled logical-clock row on every admission would serialize all tenants and must
not be silently introduced as a cheap witness.

A cross-boot/HA bridge with independently bounded elapsed evidence remains optional for
better availability. Without it, use the approved conservative drain below. The historical
[executed indistinguishable-history diagnostic](evidence/18-clock-recovery-counterexample.py)
explains the accepted lost-availability tradeoff; it no longer blocks the explicitly approved
unknown-clock window. It still proves that ordinary wall-time refill cannot safely substitute
for that drain. No new hardware/time service is assumed.

For bounded interval error E=U−L, conservative recovery may delay a key by up toE; counting
loss depends on offered traffic, B/r and the original window. A sufficient condition for one
rate-dominated60s window alone would budget at most6s timing loss before any queue/storage
loss, but that is NOT sufficient for cold/B1 or every transient window. Prove each original
oracle workload directly. At max IP1e6/min B1, a whole-credit period is60µs; general wall-offset
bounds cannot be assumed harmless. No arbitrary positive time-error allowance proves all
adversarially positioned single-event boundary decisions equal. The spec must retain its
actual count/tolerance definition, not replace it with this coarse sufficient bound.

## Approved exceptional unknown-clock recovery — 2026-11-03

Craig explicitly approved temporary admission denial when clock continuity is unknown,
preservation of existing quota debt, and resumption only after recovery is provably safe.
Reduced availability during this exceptional recovery window is accepted. This changes only
that window's lower-throughput/availability obligation. It does not approve the whole
security design or implementation. Normal ±10% accuracy, no overspend, all13 jobs, ordinary
fault recovery and maximum-rate/cardinality tests remain required.

### Concrete safe algorithm (recommended conservative drain)

1. On an unbridgeable clock epoch, mark the affected authority `CLOCK_RECOVERING` in durable
   infrastructure state and close refill-dependent admission503. Zero can still prove deny;
   a truly unlimited bundle needs no authority. Neither case erases a retained head's debt.
   An ordinary NATS interruption, Core/DB process restart with proved same-boot continuity,
   queue overload or slow SQL is NOT automatically unknown-clock recovery.
2. Exclusively fence the old authority and all invocation contexts, serializing against
   every ledger/receipt mutation. Complete commits before the fence are retained; operations
   after it reject. Do not treat client cancellation as proof a DB transaction ended. Wait
   for the actual transactional fence plus the maximum old dispatch horizon `D=5000ms/(1-rhoEdge)` using
   validated continuous timers and the independently justified Edge drift bound; paused Edge tasks must enforce their original deadline.
   No old success receipt may be converted into a new-epoch permission. Persist the old
   clock/domain and immutable recovery generation; no empty-ledger bootstrap.
3. Verify complete acknowledged durable history, effective durability settings and exclusive
   writer ownership. Missing/rolled-back storage is a distinct recovery failure: this
   clock-only algorithm cannot reconstruct absent debt. Keep closed pending a separately
   reviewed operator recovery; never label missing rows as virgin full buckets.
4. Establish a NEW healthy DB-host monotonic clock anchor `(epoch,t0)` after the write fence.
   It requires the reviewed same-boot clock provider/drift bound; a timestamp string or
   arbitrary process clock is insufficient. No trusted continuity with the old epoch is
   required: deliberately credit ZERO elapsed across the unknown interval.
5. Scan the frozen ledger of retained heads in bounded batches (≤512 heads, ≤250ms transaction
   each), recording durable progress and the maximum exact debt horizon H. For each head,
   use its committed exact remaining virtual debt at its last validated anchor:
   `h=max(0,TAT-lastValidatedTick)` in the old clock's exact duration units. It includes all
   committed debits, even replies never received. Preserve head parameters/revision and
   retained state; do not compare old absolute timestamps to the new clock. H is the maximum
   h across ALL affected heads but guest heads, plus any persisted stronger conservative debt bound.
   Guest heads (`guest-calls`, `guest-records`) are scanned alike into their own horizon Hg, because
   anonymous callers can fill them. Steps 6 and 7 run on H and leave guest heads out. See the guest
   stage below. Frozen
   rows cannot change or disappear during this scan. A negative/overflowed/unverifiable
   value fails closed, not clamps to0. The scan also verifies every expected ledger segment
   exists. A scan timeout pauses progress and keeps admission closed; it never skips heads.
6. Require complete scan proof, writer/context fencing, current14/config barriers, and proved
   conservative new elapsed `e=(tickNow-t0)/(1+rho)` ≥H AND ≥D before reopening.
   Only validated elapsed counts; suspend is included by the proposed CLOCK_BOOTTIME source.
   A new clock fault restarts a new recovery generation/t0, retains the frozen debt bound,
   and records another explicit event. No arbitrary sleep or UTC deadline exits recovery.
   For valid fixed heads, drain waiting is finite: H plus drift margin, after fencing/scan
   completes. It need not be short: low rates and preserved policy-transition debt can make
   H much greater than one day. Never cap/forgive H to satisfy a timeout or availability test.
7. At exit, durably install the new active clock epoch. Every affected old head is marked
   discharged by the completed recovery generation and may lazily adopt the NEW epoch's
   current full burst exactly once. No head can use that marker without matching its frozen
   ledger generation/revision. All older debt is now proved cleared by elapsed since t0;
   this is not debt deletion at entry. Settings writes during recovery may persist normally,
   but ledger transitions are deferred until this proof: current effective policies determine
   new rate/burst after old debt drains. Zero/null retain their documented behavior; no old
   context/receipt becomes usable. Newly observed keys cannot reopen finite admission before
   the authority exit. Safe lazy installation avoids an unbounded atomic all-head update.

**Guest stage.** Step 7's marker never covers a guest head, so "every affected old head" there means every
non-guest head. The recovery generation durably records Hg, its own `t0` and a separate guest marker in
the transaction that closes the scan. Guest keys answer `503` until step 6's proof holds for Hg, with the
same `≥D`, and only then is the guest marker installed and a guest head may adopt full burst, as in step 7.
A clock fault during the stage starts a new generation that keeps Hg as a frozen bound and restarts `t0`,
as step 6 does for H. No undischarged guest head may be collected, whatever its idle time, so Hg
cannot shrink. Non-guest paths stay open through the stage unless that fault closes them.

H must be a checked exact rational duration (or conservative upward encoding); using floats,
rounding down or a fixed assumed maximum loses the proof. For proposed rhoEdge≤0.001, D is at least5005.006ms when upward-rounded;
never mistake a nominal5000ms local timeout for5000ms of proved real time. An unknown old
Edge timer bound prevents automatic exit until its contexts/tasks are positively fenced.
The two ≤5000ms request deadlines are not a bound on prior stored debt. Full-cardinality scan progress must be measurable and
bounded per operation, not falsely promised to finish in one transaction or fixed wall time.
The provider and fencing implementation still need technical/security review. This approved
tradeoff removes the need for a persistent cross-reboot elapsed witness solely to preserve
availability: a new healthy same-boot authority plus a full conservative drain is sufficient.
Same-boot rate-error justification and all normal-operation throughput evidence are still due.

### Exact oracle amendment and observable exit

Report recovery generation, detected reason, entry/fence/anchor/scan-complete/exit events,
head count, H, Hg and new validated elapsed as non-secret evidence. No raw IP/user/tenant metric
labels. Report all offered requests and503s in the affected window; never remove them from
raw results or call them successful. The window starts at the first closure caused by the
proved unknown-clock event and ends at the first safe exit above (or stays visibly open). For guest
bundles it ends when the guest stage exits.
A test must assert both entry closure and automatic safe exit for a complete finite fixture.
An unresolved window is blocked acceptance, not an indefinite approved pass.

Only the lower-throughput/underload side of the original ±10% comparison is waived for
requests whose affected bundle falls within this evidenced unknown-clock window, including
its conservative debt drain. Overspend/debt conservation and all security assertions remain
mandatory throughout. For windows crossing a boundary, retain the original raw60s report
and separately identify affected requests/time; compare unaffected traffic with the unchanged
oracle, never discard the whole60s window or restart arbitrary warmup. The recovered oracle
must retain actual pre-fault history and model the approved conservative drain; additionally
report the ideal continuous-clock oracle's lost availability as the explicit tradeoff.
Immediately after safe exit, apply ordinary original ±10% windows/workload without a new
unspecified warmup, except for requests the no-context window below covers. Core/DB partitions with known clock history, ordinary process restarts,
normal HA with proved clock continuity, joins/leaves, NATS15s loss, cardinality and storage
saturation do not inherit this exemption. HA with genuinely unknown clock continuity uses
this exact clock window only after retaining acknowledged durable history and fencing writers.
A partition that outlives a context does take the no-context waiver, for those requests only.

Required new acceptance jobs: `unknown_clock_closes_without_refill`,
`frozen_scan_includes_all_retained_heads`, `late_old_epoch_reply_cannot_forward`,
`power_recovery_waits_proved_max_debt_then_reopens`, `second_clock_loss_restarts_drain`,
`missing_history_never_uses_clock_only_exit`, `policy_changes_wait_for_old_debt_drain`,
`known_clock_restarts_do_not_take_exception`, and `window_boundary_accounting_keeps_raw_oracle`.
Run real durable multi-process fault fixtures; the diagnostic model is not that evidence.

## No-context window — 2026-11-06 (spec §5, P5)

Craig accepted one more narrow waiver. Only the lower-throughput side of the ±10% comparison is
waived, and only for finite requests that answered `503` because their replica had no context after a
failed start, a lost context or a recovery exit. Overspend, debt conservation and security assertions
stay mandatory throughout.

- **Window.** It opens when the replica's context ends or its startup attempt fails, and closes at
  that replica's next successful create. Each request is reported with its replica and cause, like
  the unknown-clock window, and the raw 60 s report is kept. Traffic on replicas that hold a context
  stays under the ordinary oracle in the same window.
- **Precedence.** A request inside an unknown-clock window is accounted there. After safe exit, a
  replica whose context the recovery fenced stays in this window until its create succeeds; the other
  replicas return to the ordinary oracle at once, as above. A Core/DB partition takes no unknown-clock
  exemption, and takes this one only for requests on a replica whose context it ended. Until then a
  request refused by the partition is an ordinary failure against the oracle.
- **`install` is setup, not a fault.** The waiver does not name it, and none is needed: measured
  windows start after `install`, once every replica holds a context, and step 1 of The first limit on
  a deployment keeps operators out of that gap. A finite request inside it still answers `503`.
- **Bound.** Creates back off from 1 s to the renewal interval, so a window with a healthy Core ends
  within one renewal interval. A window that does not is a failure, as an unresolved unknown-clock
  window is.

Required jobs: `no_context_window_opens_and_closes_per_replica`,
`recovery_exit_precedence_keeps_raw_oracle`, `partition_waiver_starts_only_at_context_loss`.

## Required disposition before implementation approval

1. Independently review/publish private shapes, relational checks, sequence-window compaction,
   context fencing, RLS/pool seams and the concrete conservative-drain algorithm.
2. Implement/prove a healthy DB-host same-boot bounded clock provider and authority fencing;
   no persistent cross-reboot witness is required for the approved drain tradeoff. Demonstrate
   closure, bounded-batch scan, preserved history/debt and safe exit under real faults.
3. Measure all original normal-operation rates/cardinalities and13 security jobs, both
   topologies; use only the precisely evidenced unknown-clock and no-context exceptions above.
   Full spec/security/implementation approval remains outstanding.

## Clock source audit (2026-11-03)

**Amended 2026-11-06 (spec §5, P4).** Craig accepted that limits need the clock provider, for Phase 2:
a deployment without it runs unlimited and cannot use any limit. That closes the compatibility
question for finite admission only; PostgreSQL 15+ stays enough for everything else. The measured
evidence below is still required.

See [the clock source/recovery contract](18-clock-source-contract.md) and its exact executable diagnostic. The proposed active max-of-Core-observers clock is rejected even with perfect clocks; its restricted frozen-debt proof is recovery-only and unapproved. A fixed-origin DB-host provider remains a candidate, not approval of a mandatory custom PostgreSQL artifact or loss of supported15+ deployment jobs. Installation, active-provider feasibility and independent security review remain OPEN; no runtime/benchmark proof is recorded. Existing workload, debt-preservation and clock-closure oracles remain unchanged.


The [provider feasibility comparison](18-clock-feasibility-comparison.md) retains stock-PG
captured-wall calibration, native DB-host ABI and an explicit private fixed-origin clock
service as UNSELECTED alternatives. Conditional engineering review does not close full active
security/runtime proof. A distinct non-extractor implementer must measure the actual Rust/PG
hot-key durable path and any provider hop against unchanged oracles BEFORE a custom PostgreSQL
artifact is presented as an operations answer. The only deployment constraint is P4's, on finite admission.
