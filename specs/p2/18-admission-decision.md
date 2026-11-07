# P2/18 admission architecture decision

**Status:** architecture direction accepted by Craig on 2026-11-03; limits decided by Craig on
2026-11-06, and the product decisions listed below closed that day; the guest budget's four (spec §5,
G1–G4) take effect with the merge. The status line of
[the spec](18-rate-limits.md) says which merge approves the complete slice, and its §5 what that merge
does not claim.

Craig selected **Synchronous shared admission (Recommended)** in response to the choice
between two bounded shared-admission calls and routed temporal ownership. The accepted
tradeoff is synchronous Core/database dependency on finite-budget request paths, including
its measured latency and fail-closed availability implications. Routed ownership and the
previous background-credit design are not the implementation direction.

The planned request stages are one pre-authentication IP-attempt bundle and one
post-authentication atomic tenant/user bundle where finite policies apply. No source code
or benchmark exists merely because this direction is selected. The spec rewrite must fix
private attempt identity/reconciliation, bounded deadlines/cancellation and conservative burn,
policy/authority revision binding, durable atomic admission, authoritative clock/failover
assumptions and the exact upstream-forward boundary. Normal authentication, tenant isolation
and Cedar authorization remain independent requirements.

The existing accuracy oracle, B1, arbitrary ingress/cold one-shot keys, paired tenant/user
atomicity, policy bounds and full-cardinality workload remain in scope. Database saturation,
503 relabelling, hidden client retries, warm-up exclusions or a weaker test cannot substitute
for the required measured evidence. The counterexample diagnostic is historical evidence
against the old design, not acceptance of the new one.

D1 (nominal rate/advisory daily usage versus strict UTC-day cap), D2 (nominal throughput/default
burst versus the reference multiplier), and D3 (exemption breadth/sign-in protection) were
unapproved on 2026-11-03; all three have since closed (below). Choosing synchronous admission does not decide those policies. Approved06 usage
reporting remains advisory until a separately reviewed contract says otherwise.

Implementation must use a session distinct from the reference extractor. Per Craig’s subsequent 2026-11-03 decision, larger coherent milestones may be tagged and
released after their integration tests pass. This draft alone is not a release milestone.

## Clock-recovery availability decision — 2026-11-03

Craig explicitly approved temporary admission denial when clock continuity is unknown,
preservation of existing debt, and resumption only when recovery is provably safe. Reduced
availability during that exceptional recovery window is accepted. The technical closure
specifies a fenced frozen-ledger maximum-debt drain and exact exit/accounting conditions.
Only this window's lower-throughput obligation is amended; overspend/security and original
normal-operation/cardinality/fault oracles remain. This does not approve the
entire security spec, technical implementation or unrun tests.

## Limits decision — 2026-11-06

Craig, on 2026-11-06: "18. there is no need for specific named tiers. we just need to have default
limits and the ability to override them. by default leave everything unlimited".

What follows from it, recorded in [the spec](18-rate-limits.md#limits-defaults-and-overrides):

- A limit is a setting with a seeded default and an override. This slice has no named tiers.
- Every budget's seeded default is unlimited: JSON `null`, or `[]` for a rule list.
- An unlimited path makes no Core admission call. The 2026-11-03 acceptance of Core calls, and of
  Core and database availability, stands for finite paths and now reaches nothing else.
- D2 closes: no seeded numbers remain to review.
- The ledger, clock and recovery design stay, since a limit must still work when set. They now apply
  only once a limit is set. The 2026-11-03 clock-recovery decision is unchanged, on those paths.

## Product decisions — 2026-11-06

Craig accepted every recommendation of [spec §5](18-rate-limits.md#5-decisions) as written:

- **P1:** change the seed of `quota.api-calls-per-day` only, in a kn-core PR, a named part of the slice.
- **P2:** sign-in stays unlimited by default, and the residual is accepted.
- **P3:** a stale `null` during a NATS outage is accepted.
- **P4:** limits need the clock provider; accepted for Phase 2.
- **P5:** the accuracy oracle's lower-throughput side is waived for requests refused because their
  replica has no context; overspend checks are unchanged, and the two-call bound stands. This amends
  the "no warm-up exclusions" sentence above for that case only.
- **D1:** an approximate rate envelope with advisory UTC-day usage; no strict daily cap.
- **D3:** an exempt CIDR never bypasses the login-page limit, the PAT lookup budget or an issuer-surface rule.

These are product decisions, not implementation approval. Craig's merge of the revised spec is the
approval, and the runtime proofs remain after it.

p2/25's guest budget is the one departure from "by default leave everything unlimited": its two daily
budgets seed a `null` that means closed, and an in-flight cap seeds 4 (spec → Guest budget). The spec's
§5 puts this and its consequences to Craig as G1–G4, which that merge accepts.

## Clock source audit (2026-11-03)

**Amended 2026-11-06 (spec §5, P4).** Craig accepted that limits need the clock provider, for Phase 2:
a deployment without it runs unlimited and cannot use any limit. That closes the compatibility
question for finite admission only; PostgreSQL 15+ stays enough for everything else. The measured
evidence below is still required.

See [the clock source/recovery contract](18-clock-source-contract.md) and its exact executable diagnostic. The proposed active max-of-Core-observers clock is rejected even with perfect clocks; its restricted frozen-debt proof is recovery-only and unapproved. A fixed-origin DB-host provider remains a candidate, not approval of a mandatory custom PostgreSQL artifact or loss of supported15+ deployment jobs. Installation, active-provider feasibility and independent security review remain OPEN; no runtime/benchmark proof is recorded. Existing workload, debt-preservation and clock-closure oracles remain unchanged.
