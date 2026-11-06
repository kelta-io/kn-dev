# P2/18 — Stock PostgreSQL and explicit clock-provider feasibility comparison

> Engineering comparison2026-11-04; NOT a selected architecture/provider or product approval.
> Shared synchronous Core SQL admission and unknown-continuity denial/preserved debt stay
> settled. No Rust18/provider/image/benchmark implemented. Read with
> [the clock source contract](18-clock-source-contract.md). Independent review OPEN.
> Craig decided on 2026-11-06 (spec §5, P4) that limits need the provider, for Phase 2. Measurement
> below still applies.

## 1. What the actual stock interface supplies

PostgreSQL15's [time-function documentation](https://www.postgresql.org/docs/15/functions-datetime.html)
distinguishes transaction/statement start from current wall time. Its actual
[`clock_timestamp`/`GetCurrentTimestamp` source](https://github.com/postgres/postgres/blob/3cb89e214b428bca09eb8de9afd1401d392e2977/src/backend/utils/adt/timestamp.c)
at audited15-branch commit `3cb89e214b428bca09eb8de9afd1401d392e2977` calls gettimeofday; subtracting pg_postmaster_start_time merely changes a wall-clock origin.
The internal [instr_time portability header](https://github.com/postgres/postgres/blob/3cb89e214b428bca09eb8de9afd1401d392e2977/src/include/portability/instr_time.h)
uses platform interval timers, but is not an SQL fixed-origin observation ABI and can fall
back to realtime on unsupported builds. Do not label stock SQL timestamps monotonic.

[EXPLAIN ANALYZE](https://www.postgresql.org/docs/15/sql-explain.html) reports measured execution
intervals with profiling overhead, not a common current instant. The supplied
[pg_stat_statements](https://www.postgresql.org/docs/15/pgstatstatements.html) additionally needs
shared_preload_libraries, returns aggregated floating execution timings and supports reset.
These are not a verified common-origin active refill clock. Summing overlapping execution
intervals can exceed elapsed; maxing delayed observer intervals has the existing pre-debit
catch-up counterexample. No exhaustive impossibility claim about all future stock-PG
algorithms is made: no inspected builtin currently establishes the required source contract.

p1/02 explicitly supports PostgreSQL15+, and current Compose pins a stock PostgreSQL15 digest.
A native provider is a NEW deployment prerequisite, not entailed by the shared-Core decision.
[Extension installation rules](https://www.postgresql.org/docs/15/extend-extensions.html)
require explicit operator/trusted-extension treatment; app/database ownership does not mean
normal migrate can install arbitrary C code. No managed/external PG job is silently removed.

## 2. Captured wall sample: which gap is closed, and which remains

A viable proposal must acquire ALL sorted bundle ledger locks, then in a SEPARATE query
capture DB wall W, validate THAT sample against trusted generation-bound monotonic evidence
while keeping the SAME transaction/locks, and debit using EXACT W without rereading time.
A step AFTER validation cannot change W; there is no after-validation check→debit gap in this
program. Old pre-lock/cached/transaction-start timestamps remain invalid.

It must still prove W's accepted interval relative to previous debit samples. Periodic health
witnesses alone permit a step between witness and sample. Every-admission brackets/calibration
must handle Core restarts/first observation/host suspend/authenticated anchor handoff and
unknown continuity, without treating absolute error bounds or rebased lower-bound progress
as elapsed since a debit. A fresh Core may not blindly inherit old generation validity.

The simple conservative interval repair already diagnosed is not job-preserving at arbitrary
uncertainty: charge at upper U, test prior debt at lower L, width w=U−L. Favorable recurrent B1
spacing is T+w, so sustained fraction ≤T/(T+w). To retain ≥90% at the original maximum IP
rate T=60µs requires w≤T/9=6⅔µs. This is a REQUIRED bound for this repair, not a measured network
or clock accuracy claim. At2ms the exact ratio is3/103≈2.91%. Full fresh-debit testing against
L can refuse every nonempty interval; silently adding burst, waiting, retries, warmup or
ignoring first-shot/cold-key samples is not a repair. A more sophisticated interval algorithm
needs its own debt and unchanged-workload proof; this result does not rule every one out.

Trusting a step-free/bounded-slew wall provider would be a distinct operational contract. It
requires source/configuration/health/continuity/fault evidence for each supported target, not
a claim that arbitrary kernel faults must be solvable. Required clock-step tests cannot be
removed or called healthy because a calibration failed to notice them. No wall fallback is
selected here.

## 3. Explicit private fixed-origin clock service alternative

A second concrete candidate keeps admission/debt/receipts in synchronous shared Core SQL and
stock external/managed PostgreSQL. It adds a NEW explicit trusted clock-authority role/service;
it does NOT make an Edge quota owner or allow local quota credit. This is a comparison, not
permission to hide a network hop inside the current DB-host-only proposal.

Closed operation sketch, requiring Protocol/SDK/security review:

1. Admission acquires its already required durable authority/context/policy fences, then all
   sorted ledger locks on its ONE SQL connection, under the original request deadline.
2. Only then Core makes ONE bounded authenticated observation to the pinned current clock
   authority. Private read-only POST request carries a fresh opaque nonce and expected
   generation; no tenant/user/IP/key/ledger values, arbitrary URL, requested tick or policy.
3. The service returns its OWN registered authority generation/domain/source/evidence identity,
   exact checked tick-nanoseconds decimal and the exact nonce. It does not turn a caller's
   expected generation into authority by echoing it. The tick is sampled during this specific
   operation from the fixed supported OS origin; no persisted/replayed cached clock response.
4. Core validates the closed response and current registered tuple while its SQL fences/locks
   remain held, evaluates all keys with EXACT captured sample and commits normal debt/receipt.
   Response delay uses the SAME deadline; no fresh retry/clock budget, sleep or second checkout.
   Provider absence/invalid evidence/old term/timeout closes503 with no debit/forward.

One common fixed origin—not changing observer offsets—makes successive samples suitable for
GCRA. The observation lies inside the admission invocation while ledger locks are held;
network delay affects latency and linearization, not permission to substitute an older cached
sample. Existing durable idempotency handles commit ambiguity; a clock nonce is not a spend
receipt. Actual end-to-end oracle must use the agreed invocation/forward semantics, retaining
all offered work and delay, not claim a mathematical translation check proves throughput.

### Fencing, restart and one-pool safety

The durable authority row/program is infrastructure state, never a sentinel tenant or caller
role promotion. Generation transition needs an exclusive authority fence acquired BEFORE
policy/ledger locks, waiting/refusing boundedly for old admitted SQL transactions to finish.
Normal admissions hold the compatible shared fence through commit; old provider responses
cannot commit after a new generation is activated. No late authority-lock acquisition or
second connection under held locks. A stale provider cannot register/promote its own term.

The provider does not acquire a DB connection or call back into admission to answer a sample;
otherwise pool1 and callback cycles can deadlock while Core holds its admission transaction.
Registration/health supervision occur outside admission; a sample response is tied to the
already registered fixed tuple, not caller-controlled health. Current generation/evidence
must be checked under the SQL authority fence, not only at client startup or DNS lookup.

Provider process restart may retain origin ONLY with verified same supported OS clock domain,
boot/time-namespace and source/rate semantics; persisted UUID alone is insufficient. Different
host/unknown VM restore/domain/authority continuity closes generation and performs frozen
recovery, preserving retained heads' debt, receipts and old-context fencing. No immediate
healthy promotion can subtract old-domain TAT or install a fresh burst. Multiple servers may
share one domain only with actual common-origin proof; independent ordinary Kubernetes pods
on different nodes are NOT clock replicas. Do not round-robin different origins under one
service hostname. Unknown active owner loss cannot become repeated normal-mode quota resets.

### Authentication, bounds and deployment costs

Private allowlisted transport/authority identity only: no URL from Edge request/settings body,
redirects, ambient proxy, discovery supplied by tenant or fallback public endpoint. Require
existing reviewed internal authentication or a separately reviewed stronger service identity;
strict nonce/generation binding, no-store, bounded request/response, cancellation, connection
and concurrent-observation queues. Externally supplied or unauthenticated traffic must never
reach OS-clock/authority work. Failure/overload returns closed503; do not relabel it429.
The provider returns no secret material and needs no tenant business privilege. Authorization
and DoS protections still need actual protocol and fault tests, not merely a private port.

New clock service binary/image/configuration/readiness/HA/upgrade/source qualification are
explicit work. Compose and Kubernetes must wire it; managed PostgreSQL remains stock but the
service adds an operational dependency and outage domain. There is no new Edge→quota RPC:
authenticated work still uses the chosen preauth/postauth Core calls, each with an explicit
Core→clock suboperation. This added hop changes current feasibility and needs engineering/
product review if selected, not silent reinterpretation of the prior decision.

## 4. Throughput math and required measurements, not a benchmark

At1,000,000/min, one preauth IP key offers16,666⅔ admissions/s, period60µs. If each permitted
request also needs postauth observation, provider demand can be33,333⅓ observations/s for
that stream, before other keys/traffic. Providers do NOT grant a throughput multiplier or
sum independent clocks. Parallel clock reads within one fixed domain need not serialize on
a durable clock-row UPDATE, but must bound queue/memory and retain the current term proof.

For one hot serialized key, the full lock-holding critical path—including sample transport,
parse/validation, all SQL writes, durable commit and handoff—must sustain the unchanged
oracle. At ≥90% of the maximum nominal stream the favorable average serialized service
budget is ≤60µs/0.9=66⅔µs per admitted key operation. This is a necessary optimistic bound,
not a performance claim: queueing variance, rejected attempts, paired keys, receipt locks,
fsync and scheduling make actual constraints harder. A clock hop alone beyond that budget
cannot be wished away by adding replicas while the same key stays SQL-serialized. DB-host
provider avoids this hop but still has the same durable SQL critical path to prove.

Record original offered0.8×/1.2×/2× workloads,60s and short transient windows, every503/queue
wait, cold one-shot keys and complementary hot pairs. Include provider outage/restart/term
transition/old response, malicious nonce/redirect/payload, same-domain concurrency, pool1 and
physical SQL rollback/ambiguous commit. No extra request retry, per-key warmup, larger burst,
key-bound reduction or clock-exception expansion may create an apparent pass.

## 5. Comparison and readiness to ask an operations question

| Candidate | Preserves stock PG15+? | Added dependency | Present conclusion |
|---|---|---|---|
| Captured wall + proven per-admission calibration | Potentially | Trusted witnesses/handoff/continuity proof | No sound job-preserving algorithm/quality bound proved; simple interval repair fails at2ms. |
| DB-host native fixed-origin ABI | Not generic stock-only managed PG | Reviewed native DB artifact/operator installation/support matrix | Most direct sample placement; source/SQL/throughput/install proof still absent; the constraint is accepted for finite admission only (spec §5, P4). |
| Explicit private fixed-origin clock service | Yes, in principle | Authenticated clock service/term supervisor/network hop | Concrete portability-preserving candidate; latency/fencing/DoS/readiness proof still absent, NOT selected. |

No provider benchmark/native implementation exists in this extraction. A user operations
question is ready only after independent review accepts at least one full active clock,
fencing/recovery and unchanged-job path, and the packet states exact supported deployment
impact plus actual limiting measurements. If neither sample transport nor durable shared SQL
can meet original hot-key bounds, report that technical result; do not ask permission for a
custom extension as though it alone solves the bottleneck. Product decisions are spec §5, separate
policy questions; the settled shared-Core architecture is not reopened by this comparison.


## 6. Conditional engineering review and next proof owner

Root independently reviewed this full comparison on2026-11-04 and found no source-level
blocker in the explicit-provider fencing sketch UNDER the stated trusted fixed-OS-origin
assumptions. The stock timestamp/interval distinctions and exact necessary-bound arithmetic
were accepted as engineering analysis. This is NOT full active implementation/security review
closure, provider selection, operations approval, benchmark evidence or spec approval.

A distinct future implementer—NOT this Java18-reading extractor—must prepare only the reviewed
benchmark/proof work next: actual Rust/Core/PostgreSQL lock/sample/debit/receipt/durable-commit
critical path, DB-host versus explicit private-provider hop, same hot key and full original
workloads/cardinality, bounded deadline/queue/overload, and real source/term/restore faults.
Benchmark harnesses must use actual intended production primitives and report omissions;
a no-fsync SQL loop, fake network clock, translated arithmetic model or many independent keys
cannot stand in for the serialized hot-key result. No unapproved native extension/service is
asserted implemented by specifying this work. The native provider retains the SAME durable
SQL bottleneck, so it cannot be presented to Craig as the answer before comparative evidence.
If measured bounds fail, report the technical limitation without modifying the oracle or
silently selecting a new deployment constraint. No operations/product clock question is
opened by publication of this comparison.
