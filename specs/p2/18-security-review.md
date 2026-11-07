# P2/18 independent Next-only security review — 2026-11-03

Disposition: draft design review completed with the contract clarifications below; **not
security approval, implementation approval or a runtime pass**. Reviewed live draft source
4450ed1 and current Next SDK/Core/Edge seams only; no Java/reference source read. Approved
synchronous two-call direction and unknown-clock conservative drain remain settled.

**Amended 2026-11-06 by Craig's limits decision.** This review predates it. Its requirements stand
on finite paths; an unlimited path uses none of them. The spec's changes that this review did not
see, and that the 2026-11-06 adversarial passes on the draft examined (they do not replace an
independent review; spec §5 → What approval covers says what approval claims): background context creation with no
readiness gate and in-process incarnation re-mint (a new incarnation, never a resurrection, so the
tombstone rule below stands), `LocalAdmission` kept with no Core-backed provider, the `pat-ip` key,
strict limit readers, `kn rate-admission` and the sign-in residual. "Preserve original eight Playwright cases" is now ten: the eight, with their finite
fixtures updated, plus two new ones.

**Reviewed 2026-11-06: the guest budget and approval text.** A fresh reviewer, not the extractor, read
the revision that adds the spec's Guest budget and its status line, with p2/25 and the built Edge and
Core seams. It did not re-review the ledger and clock design. Nothing ran live; the draft contract
validator passed. No blockers.

| Severity | Finding | Fixed in |
|---|---|---|
| Major | Anonymous callers could set the unknown-clock drain, keeping members' finite paths closed for hours | Technical closure step 5 and Guest stage: guest heads get their own horizon Hg, durable stage and marker |
| Major | "Any budget size" overclaimed: the slot is per tenant, and many open tenants share the pool with members | Guest budget → step 4 narrowed; Residual states it; a flood joins the feasibility benchmark; spec §5, G4 puts it to Craig |
| Major | The approval text cited this review before it was recorded | This entry; spec §5 |
| Minor | "Even while NATS is down" needed Core to read budgets in the admission transaction | Guest budget → In the ledger |
| Minor | §5 and the decision record called the guest calls settled | Both scoped |
| Minor | A strict read could queue anonymous requests on the tenant load gate | Step 2: cached view only; a miss is `503` |
| Minor | Slow connections unlisted; no disconnect test; unknown cap, damaged burst and tenant-admin writes untested | Residual; test map |
| Minor | G3's reason was wrong | G3 restated |
| Minor | Wording: 42 visitors, unqualified "every budget unlimited", §1, item 8's `429` headers | Each fixed |

A confirmation pass by the same reviewer closed the rest and found Hg's first form incomplete: step 7's
marker could discharge guest heads, and the stage was not durable. The Guest stage, the observable exit
and the benchmark line answer that. Those last edits were not re-reviewed.

Attacks that failed: anonymous reach outside `core.api` or without a debit; a batch `POST`; opening a
closed tenant through `null`, a damaged value or no authority; spending a member's allowance; a tenant
admin writing a guest key; an exempt address; rollout order.

## Clarifications required by this review (normative draft contract)

### Trust, context ownership and reply correlation

The existing shared internal credential authenticates a trusted deployment service, not an
individual Edge process. All holders able to invoke admission are in its trusted computing
base. A context/incarnation UUID is correlation data, not an unforgeable capability or proof
that a different holder of that same credential cannot impersonate an Edge. Do not advertise
such isolation. Register context with the authenticated credential audience/role and immutable
incarnation; verify that binding on renew, close-through and admission. Never trust a caller
body field asserting a service role. Only the configured admission credential audience may create/renew/close/use
contexts; reject other credentials before storage mutation. Under the current shared-token
mechanism every holder of that credential has that audience: a claimed service-role header
cannot distinguish them. This is a configured trust boundary, not cryptographic per-Edge
identity. Per-service/per-Edge identity would need a separately reviewed protocol/auth change.

Public route and header filtering must prevent a public caller from invoking these operations,
selecting their IDs or forwarding admission headers. Every postauth admission still verifies
the original actor/tenant/user and current14 barriers. Close-through is infrastructure-only
context maintenance with an exactly typed realm, grants no tenant business access and may not
create a missing realm head. Repeated stale closes are idempotent; ahead-of-issued watermark
rejects without mutation. A never-created sequence gap can be permanently burned only through
the accompanying higher sequence's atomic watermark operation. Context create is idempotent
for the same authenticated owner/incarnation; a lost create reply cannot allocate unbounded
new contexts. Expired/fenced incarnation cannot resurrect its old context via create or renew.
Context identity tombstones or durable incarnation fencing must outlive any replay exposure.
Bound tombstone allocation explicitly and fail closed at capacity; reclaim only after a
credential-generation fence rejects every old create replay. This requires deployment credential
rotation/fencing evidence; random UUIDs and context TTL alone are not a reclamation proof.

The decision schema now echoes **phase and realm**, in addition to context/sequence/revision.
Edge must compare all five to its pending operation before accepting a reply; preauth and
postauth sequences can otherwise coincide. Core determines realm from validated request type
and tenant, never from an arbitrary caller string. A reply is usable only by its original
request's one-terminal-forward guard before its original deadline and current14 barrier.
Schema now rejects inconsistent allow/deny, zero-denial and retry shapes. Relational
remaining≤burst, fingerprint/actor, monotone sequence and clock proofs remain state checks.

### Transaction lock order and fencing

All admission, context maintenance, configuration transition, GC and recovery paths must use
one order: authority-generation shared guard; context validity shared guard; current policy
revision guard; realm head; all ledger heads sorted by typed canonical key; receipt. Read and
validate current epoch/context/policy after acquiring the relevant guards and sample the
clock after ledger locks. Allocate missing heads under unique constraints in this same order.
A shared guard is retained through durable commit/rollback, never released on HTTP cancellation.
An admission holds exactly one target TenantTx (or the separate preauth PlatformTx); do not
split a tenant/user bundle or its receipt/watermark across transactions/connections.

Recovery takes the authority-generation guard exclusively before changing authority/fencing
contexts or scanning. Context fencing takes its validity guard exclusively under the shared
authority guard. Policy transition takes the relevant policy guard exclusively under that
same hierarchy. GC uses the same hierarchy and cannot erase an unresolved context fence,
receipt or debt. No path upgrades a shared guard while holding lower-order locks: release,
re-enter with the required exclusive mode, revalidate, or fail closed within the deadline.
Cross-tenant policy changes may serialize the policy revision guard but cannot hold a tenant
transaction while opening another tenant transaction. A global guard allows concurrent shared
admissions; a global exclusive row update on every sample is not this design.

These are transaction-scoped DB guards on the same writable authority, not process mutexes,
NATS locks, expiring wall-time leases or session advisory locks accidentally released by pool
return. They fence DB process concurrency; cross-primary exclusion additionally requires
storage/promotion fencing. A disconnected old primary cannot be ruled out by locking only the
new primary. Writer ownership must be established before recovery exits. SDK needs a narrow
read/lock seam for infrastructure authority/context/policy guards inside TenantTx, without
exposing its pool, general platform writes or role switching. Deadline-aware lock/begin/commit
and cancellation reconciliation remain required; current default SDK timeouts cannot prove
250ms admission. These requirements close the design ambiguity; actual adapter proof remains
an implementation prerequisite, not a claim that the seam already exists.

### Same-boot provider boundary

Use the proposed DB-host extension, not an application-provided clock sample. Only the fixed,
schema-qualified clock function may supply domain, boot identity, monotone tick and certified
elapsed bounds. Application roles cannot replace it, change its search path, grant execute to
public, write the certification/authority rows or mark themselves healthy. If elevated
execution is needed, it must have a fixed safe search path and minimal owner privileges.
Migration/image attestation pins extension source/version and support matrix. The provider's
SQL volatility must force an actual post-lock evaluation; transaction-start/cached samples are
invalid. Same-host DB process restart keeps boot identity; host boot/HA-domain change cannot.
VM snapshot/restore, host migration, timer reset and rollback require explicit detection or
unsupported/degraded closure; a boot UUID alone does not prove they cannot rewind elapsed.

The provider must certify a finite drift bound for supported host/VM and suspend conditions.
Reject unhealthy, changed evidence revision, changed domain/boot, regressing tick, overflow
and unverifiable durable anchors before refill. Return no synthetic zero elapsed followed by
ordinary wall-time refill. Never accept health/evidence supplied by the admission caller.
Recovery is exactly the approved frozen-history drain; ordinary overload, SQL stalls, NATS
loss or same-boot restart do not gain its availability exemption. Stock postgres15 and the
current SDK provide no such extension/certification; the concrete provider, evidence and
cross-primary fencing remain unresolved technical/security prerequisites.

## Feasibility: what arithmetic establishes, and what it cannot

At maximum IP rate1,000,000/min, one key's period is60µs. The proposed global-IP realm lock
also serializes *different* IP keys in a context, so performance evidence must include that
hot realm and the hotter shared ledger key across all replicas. Multiple policy entries and
login/generic overlapping rules increase offered work; no assumed routing spread is allowed.
For a 4096 sequence window, a stalled oldest sequence blocks reuse after245.76ms at this one
policy's nominal rate. At the maximum5000ms deadline, offered operations can exceed that
window by roughly20× before the oldest becomes terminal. This is a concrete backpressure
risk, not proof of feasibility or permission to extend the approved clock exception. Measure
with the oldest callback/transaction paused, ordinary nominal/peak traffic and bounded close
batching. If original accuracy fails, change the bounded representation/compaction design and
review it; do not lower rates, omit requests, silently retry or declare503 a429.

The proposed global caps encode up to64GiB receipts (2^26×1024 bytes),32GiB ledger payload
(2^25×1024), and4GiB realm payload (2^24×256): **100GiB payload before indexes, row/MVCC/WAL,
replication and transient overhead**. They are storage ceilings, not RAM estimates, reservations
or a deployment capacity proof. One context can propose4097 realms×4096 slots, slightly over
16GiB receipt payload; four fully saturated contexts exceed the global receipt cap. Full
cardinality must include live plus retained/debt heads, churn across tenant realms,
all context/GC lifecycle states and cap-allocation contention. The4097 realm/context bound
cannot assume cumulative tenant churn equals simultaneous active keys; retain fences safely
and benchmark the specified lifecycle. Admission at a cap still returns bounded503 but cannot
be called a passing original throughput result.

## Required test map additions (future implementation; not discovered tests)

| ID | Concrete required assertion / injection |
| --- | --- |
| SR1 | Public routes/headers cannot create/renew/close/admit; wrong internal credential audience rejects before mutation; shared-credential holder remains documented trusted actor. |
| SR2 | Duplicate create returns original context; lost reply/restart/expired incarnation cannot allocate or resurrect unlimited contexts. |
| SR3 | Preauth/postauth equal sequence or wrong tenant/realm/revision reply cannot forward; mutated actor/fingerprint rejects; legitimate retry debits once. |
| SR4 | Ahead-of-issued/missing-realm close rejects; stale close idempotent; gap burn, ambiguous commit, closed replay and GC races conserve debt. |
| SR5 | Hold each lock; race admission, policy change, close, fence and GC in both directions; no deadlock escape, split debit or callback after deadline. |
| SR6 | Untrusted function/search-path/evidence writes fail; provider post-lock sample, drift support, reboot/VM restore/regression/epoch change close correctly. |
| SR7 | Old writable primary partition cannot commit/forward after new authority exit; missing acknowledged history never takes clock-only exit. |
| SR8 | Maximum rate/B1/hot-realm, stalled oldest up to5000ms, every allowed rate/cardinality and cap boundary: raw original oracle and bounded resource report, both topologies. |

These extend existing R/S and recovery obligations; they are not substitute tests. Preserve
original eight proposed Playwright cases and current frozen implemented-milestone selection.
Do not add these prose IDs to an implemented manifest or count them as discovered/passed.
The release gate must still fail for unimplemented18 if18 is selected.

## Product decisions to consolidate after the artifact is reviewed

As of 2026-11-03. Craig closed all of these on 2026-11-06: spec §5 holds the decisions, and tier
values and the `1–300` protected tier override went with D2.

D1 recommendation: nominal continuous rate with advisory UTC-day usage as approved06; a
strict midnight reset hard cap requires a separate reservation/idempotency contract.
D2 recommendation: nominalD/86400 and default10s burst, protected override1–300s; validate
admin startup/bulk integration fan-out before choosing tier values. Alternative explicit
seeded larger quotas must be product-visible; no hidden multiplier.
D3 recommendation: configured CIDR exemption covers tenant/user/generic-IP budgets but never
the separate login GET limiter; authentication, Cedar, tenant suspension and framing remain
mandatory. These three product choices and full spec approval remain unapproved. None is
needed to state the trust/fencing requirements above; none was silently chosen by this review.

## Preparation validation (not runtime acceptance)

On this follow-up: strict draft schema diagnostics11 positive/21 negative passed; the existing
exact recovery counterexample/drain model executed; full platform TypeScript check passed;
Playwright discovered119 platform tests including the unchanged eight18 cases. Gate-list
validation passed (platform119);29 focused gate list/count/slice tests and20 inventory generator
tests passed. Inventory generation reported0 errors/warnings; its pre-existing generated report
drift was not folded into this security-only follow-up. No Phase2 acceptance mapping exists on
this draft branch, so Phase2 parity cannot be certified here. No Rust/app build or live fixture ran.

The existing implemented milestone frozen discovery at Next main
4196c9287545a8fa3d607b981488fe960370df86 contains1005 cases: reg API214, Edge53, Identity121,
direct-login-off1, platform52; implemented API223, Edge32, Identity1, platform58,
metadata-contract47, authz51; cohort UI151; runtime authz1. It explicitly excludes unimplemented18.
Neither frozen discovery, its checksum, suite selection nor gate counts are changed by this
follow-up. These counts describe discovery, not passing runtime executions.

## Clock source audit (2026-11-03)

**Amended 2026-11-06 (spec §5, P4).** Craig accepted that limits need the clock provider, for Phase 2:
a deployment without it runs unlimited and cannot use any limit. That closes the compatibility
question for finite admission only; PostgreSQL 15+ stays enough for everything else. The measured
evidence below is still required.

See [the clock source/recovery contract](18-clock-source-contract.md) and its exact executable diagnostic. The proposed active max-of-Core-observers clock is rejected even with perfect clocks; its restricted frozen-debt proof is recovery-only and unapproved. A fixed-origin DB-host provider remains a candidate, not approval of a mandatory custom PostgreSQL artifact or loss of supported15+ deployment jobs. Installation, active-provider feasibility and independent security review remain OPEN; no runtime/benchmark proof is recorded. Existing workload, debt-preservation and clock-closure oracles remain unchanged.
