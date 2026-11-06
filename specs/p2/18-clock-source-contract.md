# P2/18 — Clock source, rejected catch-up design and recovery proof proposal

> Engineering proposal, 2026-11-03. Independent review OPEN; no Rust18/provider/image/runtime
> or benchmark implemented. Craig's synchronous shared Core admission and temporary unknown-
> continuity denial with preserved debt are settled. D1–D3 and P1–P5 were closed by Craig on
> 2026-11-06 (spec §5). Every budget now defaults to unlimited, so a
> deployment needs this clock only once a limit is set (spec → What applies only once a limit is set).

## 1. The max-of-observers active refill hypothesis is rejected

Consider perfect steady local clocks and no restart, partition, sums or wall-clock step:

| Real time | Event | Shared L / debt |
|---:|---|---|
|0|A reads L0 and anchors its local Instant AFTER that read|L0|
|100|Fresh B reads L0, anchors after read, proposes0 and admits a cold B1 key with period10|TAT10, L0|
|100.001|A proposes its still-valid L0+100.001; DB atomically takes max|L100.001|
|100.001|Another request for that B1 key evaluates against new L|allows although only0.001s passed since the debit|

The second allow is unsafe. Every L is an absolute lower bound on elapsed since generation
start; nevertheless L(new)−L(at debit) is NOT a lower bound on elapsed since that debit. Old
observer catch-up repays new debt with time from BEFORE its creation. Requiring after-read
anchors, one atomic max, generation match, no sums, or no elapsed credit on fresh B does not
fix this. Same-generation refresh/checkpoint/config revisions cannot manufacture the missing
relative-time proof. Do not implement this as the active GCRA clock.

[Exact executable diagnostic](evidence/18-logical-clock-diagnostic.py) and
[recorded output](evidence/18-logical-clock-diagnostic.json) preserve the counterexample using
rational arithmetic. They are mathematical design evidence, not a rate limiter/SQL/runtime
implementation or proof of throughput.

Per-key debit-generation anchors can reject pre-debit contributions, but a first observation
then grants no elapsed for an existing debt. Without another sound time source, routing or
waiting, repeated cold/random ingress may underadmit. Do not silently replace the selected
architecture, impose a new wait-for-clock handshake, ignore first attempts or call503 a429.
A repair must retain the actual B1/underload/cardinality oracles, not merely no overspend.

## 2. Explicit operational clock trust, not universal physics

Supported deployments trust an audited monotonic provider with a declared finite frequency/
resolution bound and continuity domain, just as service deadlines rely on supported platform
timers. We do not demand proof against arbitrary undetectable kernel/hypervisor corruption.
Uncontrolled host/VM snapshot restore, time-namespace change or unsupported clock continuity
is outside the healthy provider contract and must enter the fenced recovery procedure, not
claim continuity from one unchanged boot UUID. Ordinary Core or DB process restart on the
same supported healthy OS boot is NOT automatically an exceptional recovery outage.

[Rust Instant](https://doc.rust-lang.org/std/time/struct.Instant.html) does not itself certify
steady rate or suspend behavior; a health boolean/name alone is not the provider proof.
The platform/provider support contract must identify clock source, domain/epoch, frequency
bound, resolution, suspend behavior and which operator changes invalidate continuity.
Backward/regression/overflow/unsupported source observations close admission. No saturation,
wall-clock clamp, unexplained drift adjustment, or first-observer fresh full bucket.

The original real60s/short-window offered workload and central-GCRA accuracy definition remain
unchanged. Bounds are not a substitute for that measurement. Quantization/drift around single
B1 boundaries must be tested explicitly; do not promise universal exact physical-time event
agreement from a finite uncertainty bound or alter the oracle to agree with a broken provider.

## 3. Active admission: one shared DB-host fixed-origin sample, after locks

Evaluate the existing draft's DB-host provider candidate, not the rejected observer clock.
Craig decided the compatibility choice in §6 on 2026-11-06 (spec §5, P4): the provider is a
prerequisite of finite admission only, never of a deployment with no limit set.
Proposed fixed ABI is `kn_infra.rate_clock_sample_v1()` with NO caller arguments, returning a
closed tuple: ABI/version/source fingerprint, clock-domain identity, boot/continuity epoch,
authority term, checked nonnegative tick nanoseconds, resolution and declared bounded-rate
parameters, plus supported/healthy disposition. Integer ticks/bounds are exact checked values
(SQL numeric/text representation as needed), never floating-point Unix timestamps or JSON
integers above the published wire bound. Function/schema/owner/grants come from the operator's privileged packaging step (§6) and are verified by `kn rate-admission install`, never `kn migrate`, which must succeed on stock PostgreSQL;
no tenant API, alternate search_path function, arbitrary clock name or caller health override.

This function is observation-only: no business rows, global time-ledger UPDATE, tenant role
escape or hidden network call. A safe application-role EXECUTE grant to this one fixed function
is distinct from permission to replace it/install arbitrary C code; revoke PUBLIC and verify
owner/ACL. Tenant admissions still use TenantTx/RLS; global context/authority reads need the
separately reviewed purpose-scoped SDK/Core seam already required by18, not a broad platform
converter or a second pool checkout. SQL volatility forces an actual evaluation.

Normal transaction order: shared authority/context/policy validity guards → sorted bundle
ledger/receipt locks → ONE fresh provider sample → exact GCRA all-key evaluation/debit and
receipt → durable commit. Provider sample occurs in the SQL backend AFTER the last key lock,
inside the same bounded transaction. No cached/pre-lock/start-of-transaction timestamp or
Core/Edge-provided elapsed proposal is accepted as current time. All keys in the bundle use
the same sample. Delay/cancellation remains in the original RPC budget; no sleep-until-refill,
third Edge RPC, owner-routing change, hidden request retry or global exclusive clock row.

Within one healthy generation the provider's origin/rate transform is fixed across backends;
it cannot catch up from a newly rebased Core anchor between debits. Its interval semantics,
not merely an absolute lower bound, justify repayment of debt created at any earlier sample.
GCRA is invariant to a common constant origin shift: adding c to both TAT and t preserves
`max(TAT,t)+T <= t+B*T`. The diagnostic checks8192 exact translated events plus40 first-shot
cold B1 allows. This proves the algebraic distinction, not that an implementation satisfies
clock quality, policy races, fsync latency, paired accounting or the original throughput tests.

Proposed implementation candidate is a small PostgreSQL-host provider using the supported
OS monotonic source (Linux CLOCK_BOOTTIME is already the draft candidate). A single kernel
clock domain is shared by PostgreSQL backends; Core-host clocks/offsets are irrelevant. It
can read boot/domain metadata and maintain bounded health observation state without serializing
every tenant on a durable global clock row. Same-host postmaster restart may recreate volatile
provider diagnostics while the OS clock retains origin; loss of diagnostics is not permission
to reset durable debt. If continuity cannot be established, close and recover. Boot/domain/
term changes require new fenced authority, never a cross-origin subtraction of old TAT.

No searched stock PG15 SQL function supplies this ABI. PostgreSQL's own instrumentation uses
monotonic timing internally, but that header is not a published SQL clock/provider API. Wall
clock `clock_timestamp`, pg_stat timestamps, clamped wall clocks and a globally increasing
wall timestamp extension do not establish this contract. No new extension is asserted built.

## 4. Restricted max-of-observers use: CLOSED recovery progress only

This is a possible provider alternative for measuring the approved FROZEN drain, NOT selected
active admission and NOT a reason to delete the DB-host active clock prerequisite.

After the actual writer/context fence, durably create a never-reused recovery generation g
with progress L0. All retained ledger heads and their debit/policy transitions are frozen;
no new finite keys, refill, mutation or active admission may occur under this generation.
The full acknowledged history/segment proof and scan H remain mandatory. Existing settings
writes can persist but ledger transition/adoption waits for exit, as already specified.

A trusted Core observer reads `(mode=CLOCK_RECOVERING,g,L)` as one tuple, then records a LOCAL
provider epoch and Instant AFTER the response/read completes. Nothing serializes an Instant
across hosts/restarts. Later it proposes `L_seen + lowerElapsed(anchor,now)`, where that
contribution is proven by the supported healthy monotonic contract to be no greater than
real elapsed after the anchor. Atomically update `L=max(L,proposal)` ONLY WHERE mode/g/ledger
incarnation still match. Max never sums overlapping observers; stale-generation/unsupported/
negative/overflow proposals reject without progress. L0 is valid and monotone; use exact checked
arithmetic, not saturating add. The public/Edge admission body cannot supply this proposal.

If the observer rebases after an update/read, replace BOTH L_seen and after-read local Instant
as one anchor; retaining the old Instant double-counts elapsed. Even a frozen recovery is
unsafe with an Instant taken before the L read: a read beginning at0 may return L10 at real10,
then a pre-read anchor proposes20 immediately. The diagnostic includes that counterexample.
Local restart discards its anchor and first observation gives zero new credit; persisted L
is retained only in the same verified frozen generation/history. Unknown local interval is
not credited. A detected fault that can invalidate already credited progress requires a NEW
recovery generation/L0 while preserving H; a later detection cannot retroactively justify an
unsafe completed exit, so supported provider trust must hold at acceptance, not after the fact.

### Safety induction and liveness conditions

Let closure cut be physical C. Initially L0≤t−C. At an observer's actual read r, its L_seen≤r−C;
its after-read anchor a≥r. A later proposal p is at most L_seen+(p−a)≤p−C. Taking max of previous
safe L and safe proposals preserves L≤p−C. Thus L≥max(H,D) proves that much real time elapsed
since the frozen cut. The proof relies on NO new debt after C; it explicitly does not apply
to §1's active debit at100. Scan can finish later than C; waiting since C remains conservative
because all old acknowledged debt was already frozen before the scan.

No observer can exit recovery by itself. Exit transaction serializes with fences/progress,
requires complete scan of every expected head/segment, unchanged frozen ledger generation,
current policy/authz barriers, old-dispatch proof, and L≥H AND L≥D. Install the new active
DB-host clock epoch and fresh contexts; lazily mark exactly matching frozen heads discharged
once. A changed head/revision never borrows another generation's drain proof.

Bound/coalesce progress writes as infrastructure control work, not per request/key; this row
is only used while CLOSED, never a hidden hot active-admission lock. At least one supported
observer must remain healthy long enough with eventual bounded DB service for finite H/D to
reach exit. Restart churn/DB outage may delay it, never mint progress. Suspend exclusion is
safe undercredit but its liveness effect must be measured/declared. Acceptance requires real
finite-fixture automatic exit; an indefinitely closed authority is blocked evidence, not a pass.
The diagnostic's32768 invariants include6614 local restarts and1988 stale-generation attacks;
these counts are model-only, not native fault/clock evidence.

## 5. Debt, GC, config changes, incarnation and restore

- H includes every retained head and committed debit at its last trusted old anchor,
  including lost replies; exact old remaining duration is preserved. Rates/burst/share/null/
  zero/delete/recreate never provide fresh capacity or erase H. Policy changes while frozen
  do not reinterpret old debt into a smaller duration; apply current policy only after exit.
- No GC removes unfinished debt, frozen scan segments, live receipt/context fences or proof
  needed by a delayed operation. Fully drained lazy adoption still requires matching exact
  head/ledger/recovery generations. Missing expected segments fail closed, never look virgin.
- Supported restart retains fsync/full_page_writes/synchronous_commit debt+receipts. Counter
  restore/PITR/snapshot rollback is NOT proved safe by a restored g/L/H row or a boot UUID.
  Quiesce/fence every old Core/Edge/primary, verify complete acknowledged history, create a NEW
  nonreused authority/recovery term, clear old anchors/contexts and run the full scan/drain.
  Missing acknowledged history needs separate operator recovery; time cannot reconstruct it.
- Old primary/storage fencing is real infrastructure ownership, not just a new SQL row on a
  different primary. A resumed old writable copy must be unable to commit/dispatch after new
  authority exit. No automatic HA support is invented for today's single-primary stack.
- Overflow, exhausted generation/counter range, malformed fraction, unknown timer bound or
  unexplained provenance is503/closed, never rounded to zero or silently evicted. Existing D
  drift adjustment and paused Edge terminal-forward guard remain; a Core clock cannot prove
  an unknown old Edge dispatch timer safe.

## 6. Database packaging/support contract is NEW work

p1/02 permits extensions when their owning slice first needs them, and promises PG15+. ROADMAP
Phase8's optional pgrx concerns formula execution, not an existing clock capability. Neither
source inspected explicitly promises stock-only RDS/CloudSQL compatibility. Nevertheless a
mandatory finite-admission clock ABI is a NEW deployment constraint, not permission to silently
lose external/managed PostgreSQL jobs or call unsupported databases secure18 deployments.

| Target | Required owner/integration before finite18 support |
|---|---|
| Phase 2 test overlay / native CI PG15 | New audited provider library in exact-source/digest-pinned PostgreSQL artifact; preserve existing data/roles and default infrastructure image/source checks. Stock current postgres15 image does not contain it, and the default dev stack stays stock and unlimited (spec §6). |
| CNPG/Kubernetes | Compatible operator image/provider installation and verification by `kn rate-admission install`; same schema/role/security/backup/restore contracts. Current staging source uses PG15.19 standard image, not proof of a provider; p1's older18 note is not deployment evidence. |
| Supported PostgreSQL majors | ABI/build/upgrade tests for supported15+ major cohort (current15 and18 named by p1), not an unexplained15-only/17-only cut. No silent database-major upgrade to obtain a clock. |
| External/self-hosted PostgreSQL | Operator installs the SAME reviewed ABI/artifact, permissions and continuity/backup/fencing support; probe/verify rather than require a local Compose hostname. |
| Managed service restricting native extensions | Vendor-supplied equivalent audited ABI or approved supported installation is required. If unavailable, finite18 is unsupported/closed with an explicit compatibility finding; no SQL wall-clock fallback or silent disabling. Escalate actual required deployment/job conflict to product review if established. |

C/untrusted extension installation commonly requires a cluster operator; current app role is
NOT superuser and kn_platform remains NOLOGIN/BYPASSRLS, not superuser. Packaging must choose
and independently audit either trusted-extension installation permissions or an operator-owned
bootstrap install followed by `kn rate-admission install`'s ABI/ACL checks. Do NOT give normal
migrate/serve a cluster superuser credential, silently mark arbitrary native code trusted, or
pretend owner privileges alone install an untrusted C extension. No install step is executed
by this proposal. Pin extension owner/schema/execute rights; `kn rate-admission check` and each
finite admission verify ABI, source identity, clock support/term and role shape without
creating/repairing functions. None of this can fail readiness.

A missing/unsupported provider, at startup or later, closes finite paths503 and never touches
readiness, liveness or an unlimited path: with an unlimited default, a limit on one tenant must not
take another out of service. `kn rate-admission check` tells the operator before the first limit is
set. All finite policies, including
login/IP/PAT/tenant/user, must be accounted; absence does not silently mean unlimited. Truly
unlimited paths retain their explicit bypass, never used to hide a broken provider.

The artifact participates in exact-source qualification/integration like other cohort images:
source revision, immutable digest, ABI/support manifest, install/check evidence, fresh
split/all-in-one topology runs and durable upgrade/restore fixtures. No mutable tag substitution,
new release/tag, unapproved deployment or provider benchmark claim. The Phase2 release hold and
separately authorized coherent-milestone rules remain unchanged.

### 6.1 Alternatives and the compatibility decision

| Candidate | Soundness / job preservation | Review disposition |
|---|---|---|
| Shared active `max(L, observer proposal)` | Perfect-clock pre-debit catch-up counterexample in §1; fails B1 safety. | Rejected, not an implementation option. |
| Stock SQL wall timestamp plus periodic Core health witnesses | A forward step AFTER the last witness and BEFORE debit can repay existing debt before the witness closes the generation. A later close cannot retract forwarded requests. Clock regression clamp alone does not constrain forward steps. | Not a sound substitute as currently specified. |
| Captured post-lock wall sample + every-admission Core monotonic witness/calibration | Acquire ALL ledger locks, capture wall time in a separate query, validate THAT captured sample while same transaction/locks remain held, then debit using EXACT captured time without a wall reread. This closes the after-validation wall-step gap. Must bind every debit to a current trusted generation witness; new Core cannot blindly adopt old generation. Peer handoff must be authenticated, term-bound and deadline-bound. Different calibration errors cannot become free catch-up credit; merely bounding absolute error does not prove elapsed since each debit. Conservative uncertainty debit can reduce throughput/cold B1 availability and therefore requires the unchanged workload proofs. | Engineering alternative remains unresolved; no added Edge quota RPC, request waiting, hidden retry or silent throughput relaxation authorized. |
| Trusted DB-host monotonic ABI | Fixed origin across backends provides the missing relative-time property without cross-Core calibration. Requires NEW artifact/operator installation and supported-provider matrix, not stock PG15 functionality. | Most concrete active candidate so far; deployment compatibility accepted for finite admission (spec §5, P4), measurement still required. |
| Close generation, freeze debt and drain using fresh monotonic witnesses | §4 can bound elapsed since one closure cut; old/new debt cannot mix. Restarts/owner loss without valid continuity require closure or authenticated same-generation handoff. | Recovery-only candidate; cannot replace an active provider by repeatedly closing ordinary admission. |

For the captured-sample alternative, a forward step WITHIN an accepted calibration interval
still cannot mint refill credit. One illustrative safe interval policy charges new debt at U
and tests refill at L for an observed time interval [L,U]. With fixed width w=U−L, recurrent
B1 spacing becomes at least T+w, not T (and cold-empty first allowance needs an explicit rule).
Even the favorable variant that tests prior debt against L BEFORE charging the new debit at U
has this penalty; testing the whole fresh B1 debit against L can deny every nonempty interval.
Its sustained ideal throughput ratio is at most T/(T+w): for T=60 microseconds and w=2ms,
3/103≈2.91%, far outside the unchanged ±10% oracle. This is a counterexample to that simple
interval repair, not a proof that every calibrated design is impossible. The executable
model retains exact arithmetic for this penalty; it supplies no real calibration measurement.
A supported step-free, bounded-slew wall source would be a separate operational provider
assumption requiring actual installation/health/fault proof; current generic stock PostgreSQL
or a periodic witness does not establish it. Do not silently remove required step tests.

A claimed stock-PG alternative must provide the missing per-debit relative-time argument and
unchanged cold/random-ingress/high-rate oracles, not merely show eventual wall-step detection.
Craig has decided that impact for finite admission (spec §5, P4). PostgreSQL15+ remains the existing database
promise; a custom-extension requirement is a distinct constraint and cannot be inferred from
approval of synchronous shared Core admission or temporary unknown-continuity denial: it holds
for a limit only because P4 says so, and a deployment with no limit set needs none.

No required external/managed deployment has been proved dispensable. If provider support is
unavailable, record that incompatibility explicitly in the decision packet; do not silently
remove the job, claim the supported15+ matrix is satisfied by one custom image, or call a
wall-clock fallback equivalent. This engineering audit does not reopen the
settled shared-Core architecture.

## 7. Required production proof map, all pending

| ID | Required injection / result |
|---|---|
| K01 | Execute §1 against any proposed active observer clock: rejected design, no production adoption; perfect-clock B1 catch-up witness retained. |
| K02 | Actual DB-host ABI sampled after every bundle key lock, one sample/tuple, across PG backends/Core replicas; no cached/pre-lock sample or client-clock argument. |
| K03 | Same healthy OS boot Core/DB process restart, suspend, clock-regression/unsupported-source/overflow; preserve debt and distinguish genuine unknown continuity. |
| K04 | Exact normal GCRA with rational rates/max IP B1/cold one-shot/random ingress/hot paired keys, original counts/latencies/cardinality; clock syscall+receipt/fsync/queue included. |
| K05 | Frozen progress generation/after-read anchors/rebase/max races, local restart and stale proposals; no new debt, no sum or pre-read-credit exit. |
| K06 | Frozen scan/retained/null/zero/settings/delete/recreate/GC/late transaction and receipt races; H and original debt immutable until safe exit. |
| K07 | Supported full restore/HA term/fence/history proof; old primary/VM/Edge resumes, missing acknowledged history, same restored UUID/L never creates continuity. |
| K08 | Complete H/D drain and actual finite-fixture automatic exit; every raw request/503/window retained, no normal-operation exception or unspecified warmup. |
| K09 | Provider artifact/ABI/ACL/major-version/install/check/upgrade fault and real external/managed compatibility matrix; no role escalation, search-path or wall fallback. |

These extend S1–S13/SR1–SR8, not replace them. Current sequence-window/storage ceilings and
maximum-rate throughput risks remain concrete unproved feasibility work; a clock proof does
not solve those separate dimensions. Independent source/math review precedes adoption of
any restricted recovery alternative and implementation approval.


The [provider feasibility comparison](18-clock-feasibility-comparison.md) retains stock-PG
captured-wall calibration, native DB-host ABI and an explicit private fixed-origin clock
service as UNSELECTED alternatives. Conditional engineering review does not close full active
security/runtime proof. A distinct non-extractor implementer must measure the actual Rust/PG
hot-key durable path and any provider hop against unchanged oracles BEFORE a custom PostgreSQL
artifact is presented as an operations answer. The only deployment constraint is P4's, on finite admission.
