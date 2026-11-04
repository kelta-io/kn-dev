# P2/18 admission architecture decision

**Status:** architecture direction accepted by Craig on 2026-11-03; the complete slice remains
an unapproved draft awaiting its remaining decisions and security review.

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
burst versus the reference multiplier), and D3 (exemption breadth/sign-in protection) remain
unapproved. Choosing synchronous admission does not decide those policies. Approved06 usage
reporting remains advisory until a separately reviewed contract says otherwise.

Next: complete the synchronous spec/contracts and acceptance/fault map, obtain independent
security review, then request the remaining concrete product decisions and full implementation
approval. Implementation must use a session distinct from the reference extractor. Per Craig’s subsequent 2026-11-03 decision, larger coherent milestones may be tagged and
released after their integration tests pass. This draft alone is not a release milestone.

## Clock-recovery availability decision — 2026-11-03

Craig explicitly approved temporary admission denial when clock continuity is unknown,
preservation of existing debt, and resumption only when recovery is provably safe. Reduced
availability during that exceptional recovery window is accepted. The technical closure
specifies a fenced frozen-ledger maximum-debt drain and exact exit/accounting conditions.
Only this window's lower-throughput obligation is amended; overspend/security and original
normal-operation/cardinality/fault oracles remain. This does not decide D1–D3 or approve the
entire security spec, technical implementation or unrun tests.

## Clock source audit (2026-11-03)

See [the clock source/recovery contract](18-clock-source-contract.md) and its exact executable diagnostic. The proposed active max-of-Core-observers clock is rejected even with perfect clocks; its restricted frozen-debt proof is recovery-only and unapproved. A fixed-origin DB-host provider remains a candidate, not approval of a mandatory custom PostgreSQL artifact or loss of supported15+ deployment jobs. Compatibility/installation, active-provider feasibility and independent security review remain OPEN; no runtime/benchmark proof or product D1–D3 approval is recorded. Existing workload, debt-preservation and clock-closure oracles remain unchanged.
