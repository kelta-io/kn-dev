# History of the review rules

The agent guide's rule 10 (root [`CLAUDE.md`](../CLAUDE.md)) says every security PR gets Craig's
review. Before the monorepo (spec [ops/monorepo](../specs/ops/monorepo.md)) the platform was ten
repositories, and the rule had exceptions. They have all ended. This file keeps their record, moved
out of the guide by spec ops/monorepo D12.

## Pin-only bumps (Craig, 2026-11-01)

A PR whose only change was the `tag` of `kelta-io/kn-*` git dependencies in `Cargo.toml` (plus the
package `version` and comments) and the matching `Cargo.lock`, with every check green, was merged
without Craig's review: `scripts/pin-only.sh <owner/repo> <pr> && gh pr merge <pr> --repo
<owner/repo> --squash`. Security repos kept auto-merge disabled; whoever merged ran the script
first. A code change needed to build on the new pin was not pin-only: it went in its own reviewed
PR.

It ended with the monorepo: platform parts depend on each other by path, so there are no pins
between them, and `pin-only.sh` is gone (spec ops/monorepo D8).

## Phase 1

The Phase 1 exception let security PRs merge by squash auto-merge without human review until slice
p1/12's gate passed. The gate passed on 2026-11-02 (kn-dev `gate.yml` run 41391314036;
`reports/p1-parity.md`), so the exception lapsed.

## Phase 2

The Phase 2 exception (Craig, 2026-11-02) let security PRs merge by squash auto-merge once every
required check was green, without human review, until Phase 2's gate passed. The gate passed on
2026-11-11 (kn-dev `gate.yml` run 42879191033; `reports/p2-parity.md`). The Phase 3 exception took
over without a gap, so `allow_auto_merge` stayed on for kn-identity and kn-edge.

## Phase 3

The Phase 3 exception (Craig, 2026-11-09: "keep going until phase 3 is complete. auto approve
everything") approved Phase 3 specs without Craig's review and let security PRs merge as under the
Phase 2 exception until Phase 3 was complete. Craig closed Phase 3 on 2026-11-12 without a passing
gate run ("just pass phase 3 gate as complete. we will catch anything in phase 4"; spec p3/16 §9).
The Phase 4 exception took over without a gap.

## Phase 4

The Phase 4 exception (Craig, 2026-11-11: "Auto-approve everything") approved Phase 4 specs without
Craig's review and let security PRs merge by squash auto-merge once every required check was green.
Craig closed Phase 4 on 2026-11-15: gate run 43779487588 was "the last gate run I am allowing. lets
start on phase 5 work". `allow_auto_merge` went off for kn-identity and kn-edge, and from Phase 5
every security PR gets Craig's review and never auto-merges.

## Before the ruleset

Until the monorepo, the rule was a convention: every repo's `protect-main` ruleset had
`required_approving_review_count: 0` and `require_code_owner_review: false`, and agents opened PRs
as Craig, who cannot approve his own PR. Auto-merge appeared on security PRs unasked more than once,
so the guide said to check each one about ten minutes after creating it. Spec ops/monorepo D11
replaced the convention with the ruleset's code owner review and the `kelta-agents` App.
