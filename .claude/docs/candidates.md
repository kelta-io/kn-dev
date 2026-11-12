# Unreleased source candidates

Part of the kn-dev agent guide ([`CLAUDE.md`](../../CLAUDE.md)). If this file and the code disagree,
trust the code and fix this file in the same PR.

## Unreleased source candidates (p2/39)

Use `distribution.py --file candidates/phase-2.yaml candidate`, with explicit `--set
NAME=<full-source-sha>` and `--artifact NAME=<run-id>:<artifact-id>` for **every** platform
image variable in the current stacks, plus `--node-artifact <run-id>:<artifact-id>`. No HEAD,
release-image or newest-image fallback supplies a missing source. Candidate construction
checks the full graph/evidence before atomically replacing the separate file. `pin` remains
released-only; do not replace `distribution.yaml` with a candidate. `check` dispatches by the
explicit `mode: source-candidate`; `env` emits only digest image refs for either mode.

Candidate checks require a Git/Cargo environment compatible with the selected sources
(current platform: Rust 1.99.1), because each workspace/library's actual locked all-features
metadata is inspected from a fresh clean exact-source checkout. Main ancestry, runtime CI,
publisher artifact attempt/checkout, OCI source/revision/digests, recursive Rust/npm source
identities, component catalogs, stack/browser pins and the private installed Node archive all
must agree. `KN_GATE_GH_TOKEN` supplies private repository Actions/Contents reads; registry
reads separately use `GHCR_TOKEN` or `GITHUB_TOKEN` with package-read access. An ordinary local
gh token without package scope cannot prove registry provenance; no log fallback is allowed.

The schema/checker unit fixtures do not prove the complete platform graph works. Hosted Node
candidate run 41590352134 passed; Edge image publication 41594122455 passed its authenticated
OCI/Cargo verification. Remaining image producers (including shell), unified source pins,
candidate workflow integration and both fresh topology pairs are still required. No Phase 2
completion, release or deployment is established by these producer checks.

## Candidate build metadata (p2/39)

The authenticated Docker build captures actual locked all-features Cargo metadata before
compiling. The `candidate-metadata` scratch target exports only `cargo-metadata.json` via
`--output type=local,dest=<private-evidence-dir>`; it is excluded from the final runtime image.
Candidate tooling must compare all Git SourceIDs to the exact source Cargo.lock, alongside
main ancestry, exact-source CI and OCI provenance. This export alone is not a gate verdict.
Phase 2's full gate passed on 2026-11-11; the coordinated Phase 2 release follows (spec p2/39 R19).

Phase-selected compose discovery uses each file's top-level `x-kn-phase` minimum (positive
integer; absent means1). Invalid markers fail closed. Historical released distributions
default to phase1; source candidates default to phase2 and newly constructed candidates
record `phase: 2`. Optional explicit distribution `phase` selects its cumulative service
and infrastructure set. A Phase2 overlay's image variable/literal infrastructure must be
pinned in that candidate; filtering overlays never permits an unpinned Phase2 service.
This discovery foundation does not supply the complete Phase2 gate list or acceptance.

`distribution.py --file <file> get phase` reports this effective phase; `stack-files <topology>
--phase n` refuses a different distribution phase and prints the ordered gate stack. Phase2
requires `compose.p2.yaml`, split additionally `compose.split.p2.yaml`, and finally
`compose.p2.gate.yaml`, each explicitly marked phase2. Missing overlays never fall back to
Phase1. Gate preflight/prepare/run/report bind the distribution and list phase. Every pinned
platform image variable is forwarded to the runner dynamically; overlay files are copied
with the existing project-scoped stack files. This does not add a complete Phase2 list.

The source-candidate reusable workflow also accepts an optional dedicated read-only
`KN_NOTIFY_DEPLOY_KEY`. When supplied it appends a `kn-notify` entry to the existing opaque
deploy-key pack for the all-in-one dependency; absent secrets add no empty key entry. This
does not replace or rotate `KN_DEPLOY_KEYS`, distribute the key to other repositories, or
create credentials. Key/secret provisioning is a separate explicit access decision.

Gate image export/pull/container discovery must propagate producer failures before using
any output. The runner parses only closed immutable image assignments without eval and
forwards every pinned variable. Partial or failed container enumeration/inspection cannot
write a provenance receipt. `test_gate_producers.py` executes the actual functions with
failing/partial producers and inherited-pin canaries. Phase2 runners also receive KN_PHASE
and the disposable MAILPIT_URL; selected mail cases must never rely on missing-fixture skips.

## Formula WASM source proof (p2/16, p2/39)

`scripts/candidate_formula.py` verifies a successful exact-source Core main-push Formula
WASM job, its current attempt and actual checkout, plus the source's native main CI. It
requires artifact creation inside that job attempt, strict bounded ZIP membership, the
pinned toolchain/engine/tzdb, code hashes and all365 frozen conformance vectors. It then
reads the six generated assets/proofs from regular Git blobs at a clean exact kn-sdk-web
commit and compares every byte. Disk overrides, PR producer runs, old-attempt artifacts,
partial corpora or hash-only SDK claims cannot substitute for the producer evidence.

Run with `--core-commit FULL_SHA --run RUN_ID --artifact ARTIFACT_ID --sdk-checkout PATH
--sdk-commit FULL_SHA`. The checker reads private Core Actions with KN_GATE_GH_TOKEN (Dev
only), GITHUB_TOKEN when appropriately scoped, or the existing local gh credential; it
never copies credentials to SDK-Web. SDK CI separately runs the shipped-WASM vectors and
installed Node/browser checks. Require both before merging the facade, then include that
exact SDK source in candidate integration. No npm publication or Git version tag is needed.
