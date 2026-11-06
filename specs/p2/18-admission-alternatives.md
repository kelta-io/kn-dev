# P2/18 concrete admission alternatives and deterministic counterexamples

> **Decision recorded 2026-11-03:** Craig selected alternative A, synchronous shared
> admission. Alternative B remains comparison/history and is not selected for implementation.
> See [decision record](18-admission-decision.md). Full spec/security review and the remaining
> product policies are still required; architecture selection is not measured acceptance.
> **2026-11-06:** every budget now defaults to unlimited, and an unlimited path makes no admission
> call (spec → What applies only once a limit is set). Alternative A's costs below apply to finite paths only.


Technical proposal only. No Java/reference18, Rust/runtime/shared-spec edits or product approval. The current draft's oracle (±10% every specified window), B1, first-attempt cold traffic, fixed skew/partition workloads, supported policy bounds, four-key operation accounting and full-cardinality measurements remain unchanged in this analysis.

## Executed model

Run `python3 specs/p2/evidence/18-admission-counterexamples.py`; actual output is `specs/p2/evidence/18-admission-counterexamples.json`. Python standard library only, exact Fraction arithmetic, deterministic assertions, no retries.

-40 distinct cold IP keys, one first request each, safely within default1024 active keys: central B1/r1 admits40, local background-allocation protocol admits0 and returns40×503. Background grants complete promptly after each first response; there is no second attempt. No long partition is needed.
- Warm nonowner: central fully refilled B1 can admit a first request at replicaB, but the sole reservation is atA. The model repeats this placement to display the elementary loss; it explicitly does **not** claim the repeated placement is a simulation of the draft's FIFO implementation.
- Complementary pair: tenant's one credit atA and user's one credit atB obey each head's conservation invariant. Both local bundle gates refuse; a central tenant+user pair admits. Neither refusal consumes another key. This is a counterexample to “head conservation implies bundle availability,” not proof a coupled scheduler can never repair it.
- Allowed requestsPerMinute1,000,000/burst1 gives A≤1200ns and J≤60ns. The algebra is exact; no real HTTP/database timing measurement is claimed.

Cold first attempts may occur after fleet warmup; this is not an excuse to omit initial membership readiness. The model does not execute the prescribed full fleet workload or establish that every FIFO/controller schedule fails. It identifies specific missing placement/feasibility arguments.

The model is deliberately small. It does not implement SQL consensus, FIFO failover or claim all workloads fail. One legitimate first-attempt counterexample suffices to show the present generic guarantee needs an additional placement/admission mechanism. Do not describe these outputs as a passing fleet acceptance suite.

## Precise constraint conflict

After identical prior history, one fleet B1 credit exists. If any randomly selected ingress must immediately make a remote-free local decision, independent ingressA andB cannot both own permission to admit their next request: simultaneous requests would consume2. If onlyA has permission, an otherwise admissible only-B request is refused100%. With unknown cold keys, waiting until a later attempt for background placement rejects their only work. No amount of per-head fairness, EWMA tuning or clock correction removes this indistinguishability.

Therefore these combined requirements cannot hold for arbitrary random-ingress first attempts: (1) one global B1 envelope; (2) immediate local decision with no communication/owner routing/waiting; (3) ≤10% needless refusal including cold one-shot keys; (4) no predictable prior placement. Changing the oracle, relabelling503 as outside offered traffic, warming every future key or adding client retries is not a fix. A constructive solution must change communication/placement/latency requirements, not secretly (1)/(3).

## Alternative A: synchronous durable shared admission

A request uses a bounded authenticated Core admission API. IP attempt budgets run before expensive credentials; tenant+user quota admission runs after current principal/Cedar. Core atomically checks/debits each relevant bundle in PostgreSQL on its current policy revision, commits, then returns a nonreusable response for that request. Tenant/user rows share the target TenantTx and sorted row/key lock order. Global generic/login IP tables use the separately labelled infrastructure executor; do not promote tenant writes or invent a sentinel tenant. IP attempted work remains independent from tenant/user admission.

Keep total at most four logical key decisions (genericIP, loginIP, tenant, user); count actual database/network operations as well. This may require two ordered API calls, not one public-request transaction: one preauthentication IP attempt bundle and one tenant/user bundle. An IP refusal/credential failure never requires a tenant quota operation. Current identity/common-internal-token and trusted-IP concerns still need a closed protocol; a public caller cannot supply an arbitrary key or grant an exemption.

Pros: exact atomic pair placement, first-attempt cold keys do not need prefetched reservations, straightforward authoritative policy and debt persistence. No lease-distributed burst fragments, per-credit acknowledgment anchoring, paired allocation or local FIFO ownership starvation. Dynamic settings preserve debt in the same authoritative algorithm.

Costs: explicitly changes **no hot quota RPC/SQL**. Core/database become a per-request availability/latency dependency; cold row initialization must complete within the request budget. Every accepted operation must be durably committed before allowance is reported. A lost success response consumes capacity conservatively; retrying the HTTP admission with the same opaque request operation ID can recover the result but must never independently forward twice. Admission is not application-write idempotency. Caller cancellation after grant may burn capacity; document it and measure against the unchanged oracle.

Durable batching/group commit may amortize costs, but a request awaiting its batch still performs synchronous admission. Never rename it “background” to preserve the old claim. The high permitted policy rate no longer implies60ns individual background commits, but it still demands actual full-cardinality throughput/queue/latency evidence on the hardware; this option is not automatically proven to sustain every maximum-rate configuration. No oracle relaxation is justified by database saturation.

## Alternative B: deterministic ingress ownership and local GCRA

Route the **actual request** to one current temporal owner of its key domain, rather than assigning scattered credits. One owner for a tenant holds all of that tenant's user and tenant state, so local atomic two-key GCRA has no complementary reservation placement. Any public ingress may receive traffic, but only the owner makes the corresponding tenant quota decision and forwards upstream. Nonowners route/proxy the request; they do not synchronously ask a quota authority for a yes/no allowance and then forward independently.

Generic and login IP policy keys must be co-located by normalized trusted client IP (all prefixes/surfaces for that IP), or they have the same split-placement problem. IP owner normalizes path and applies the at-most-two relevant IP attempts. Authentication/current tenant resolution and tenant-owner routing follow, then local user+tenant decisions. A tenant-based owner cannot also own every possible source-IP budget: users of one tenant have many IPs, and one IP serves many tenants. A general solution therefore has distinct IP and tenant stages, or a coarser single global owner; the latter trades all quota work into one throughput/failure domain.

### What changes and what does not

No per-credit Core/SQL/NATS request is necessary during a healthy, ready owner tenure. Background lease/checkpoint transactions can amortize many local decisions. This can satisfy the *narrow* “no hot quota RPC” property.

It does **not** preserve a literal “no network call/extra communication on a request's rate decision” or unchanged random-ingress local decision: random ingress sends a request to its owner, potentially through both IP-owner and tenant-owner stages. This is real extra request-path networking, latency, body buffering/streaming and failure handling. Calling it ordinary routing is accurate only if the actual request is proxied once through the quota owner; a remote `allow?` call is still a quota RPC. The operational topology/routing contract must explicitly change and be reviewed, not hide the cost in terminology. An external ingress which already routes every relevant key to its owner can avoid one mesh hop, but cannot simultaneously partition arbitrary tenant and IP dimensions in one general hash.

### Required durable temporal authority

A safe owner lease is not just a NATS membership record. Core durably fences a shard/tenant owner epoch and bounded spend horizon before local admission; the owner checks its pre-request continuous-clock lease and current policy/follower epoch at the final local admission boundary. A new owner cannot activate until all previous spend authority has certainly expired or been cooperatively fenced. Merely holding a database row lock while issuing a process lease is insufficient if the process can continue after lock loss.

Persist a conservative **future debt bound/checkpoint** that covers every locally allowed admission until the lease deadline. Local GCRA must remain within that precommitted temporal envelope, even if the owner crashes before its next checkpoint. Acknowledged background checkpoint advancement must never forget the earlier future-bound authority. On takeover, consume the worst-case unconfirmed spend, not the last observed average/count. This is temporal preauthorization, not per-credit SQL; it can still create conservative underadmission on failover and must meet the unchanged measured recovery windows. Slow daily B1 policies can make a full-burst ambiguity last a day, so “wait a few seconds then reset” is unsafe.

A newly provisioned shard can initialize truly unseen keys with B locally if durable shard history proves no old owner ever used them. A restarting/changing owner cannot equate “not present in my memory” with never used: require complete recovered key/debt state plus conservative uncheckpointed bounds before readiness, or hold the domain drained. An all-new IP may also be indistinguishable from a previously used key after lost owner memory. If a shard-wide future bound is used to cover previously unknown keys, explain exactly how all possible per-key burst grants are fenced on recovery without requiring impossible enumeration; conservative universal bounds are safe but may deny genuinely new cold keys during the recovery interval. Do not promise transparent zero-loss recovery without this proof.

A permanent ownership assignment can simplify debt recovery but cannot provide failover by merely remapping the consistent-hash ring. Membership churn, new replicas and rebalancing must drain/fence old domain authority and transfer/recover full state. Multiple processes in all-in-one versus split still need the same durable ownership protocol; a single-process shortcut is not fleet evidence.

### Policy and authentication/forwarding trust

Policy revision is assigned and checked by the authoritative settings path. Owner receives changes through the existing loss-aware ConfigChanged follower, closes the relevant gate before switch, preserves virtual debt and refuses stale-era checkpoint/lease responses. Direct body-provided policy/rate/tenant cannot override the source. Null/zero/finite and UTC day changes cannot reset debt.

Current client_ip resolver is for external trusted-proxy chains, not a new proof that an arbitrary mesh header came from a particular ingress. Define authenticated private Edge-to-Edge forwarding with source/destination stage, canonical method/path/authority, trusted resolved client IP, request identity, tenant/user binding if already verified, policy/owner epoch and single-stage traversal receipt. Strip public copies of every mesh header. Revalidate audience, route/follower/current principal where the existing authorization contract requires it; never turn forwarded membership into Actor::Platform or an auth bypass. Prevent loops, SSRF/destination injection, duplicate stage charges and replayed receipts from authorizing another request. Bound hops and request body/stream lifetime; a post-forward timeout cannot blindly replay a write to another owner.

Keep metrics explicit: at most four logical keys, each charged in the right stage once, plus number of mesh hops, remote quota RPCs (zero only for steady owner-local B), background SQL transactions and failed/ambiguous routing. No raw identities/high-cardinality hashes in metric labels. Shared NAT load still protects all tenants together; tenant ownership never changes the effective public IP key.

## Comparison

| Requirement | A synchronous durable admission | B routed temporal owner |
| --- | --- | --- |
| Arbitrary ingress, local immediate decision | Changes to synchronous shared decision | Changes to actual request owner routing |
| No hot quota RPC/SQL | Explicitly violated | Achievable in healthy ready tenure; not yet proven recovery |
| No additional request communication | Violated | Violated unless topology already guarantees placement |
| Tenant/user pairing | One SQL atomic bundle | Co-located local tenant domain |
| Cold one-shot first attempt | Synchronous initialize/admit | Works for truly new keys on ready owner; requires complete historical/recovery proof |
| Durable crash/power/failover | PostgreSQL commit per admitted bundle | Precommitted future-debt envelope + fencing + conservative recovery |
| High rate/B1 | No60ns background-cycle premise; benchmark required | Owner-local pacing; shard/checkpoint throughput benchmark required |
| Four-key accounting | Up to two ordered admission bundles | IP stage + tenant stage, maxfour decisions; mesh hops separately counted |
| Implementation scope | Core API/table/SDK plus request dependency | New request routing/trust/ownership/state transfer plus limiter |

## Technical recommendation and actual decision boundary

Prefer A as the simplest correctness-first architecture **if** the user accepts synchronous quota dependency and measured latency/availability. It is materially smaller than secure two-stage owner routing, and directly handles cold/paired first attempts. That architecture requirement change is now accepted; the complete synchronous contract still needs review before implementation approval.

If preserving no hot quota RPC is mandatory, B is a plausible independent design investigation, not an already-proven fix. It needs approved routing topology/latency semantics and a concrete durable future-bound/recovery protocol, then the original oracle at maximum cardinality. It cannot be selected just by replacing the word “RPC” with “proxy.” The currently stated strict combination of immediate local random-ingress decisions, no communication, B1 and cold first-attempt oracle has the counterexample above; no compliant third option is established here.

Do not ask Craig to choose rate/burst/exemption semantics on the premise that either mechanism is already technically proven. The user has now chosen synchronous quota communication (A). Complete its contracts and technical proofs before presenting the remaining rate/burst/exemption policies for approval. Preserve the oracle/B1/policy bounds throughout. No claim of complete feasibility, security approval, runtime implementation or acceptance is made.
