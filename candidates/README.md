# Verified source candidates

A source candidate is an exact, unreleased composition, not an integration verdict or release.
The existing `scripts/distribution.py candidate` command verifies the complete source graph,
successful main-source CI and actual checkouts, current publisher artifacts, actual OCI
manifest/config labels and digests, exported dependency metadata, and installed Node evidence.
Its registry verification never substitutes a push log for immutable registry metadata.

Every service and `kn-*` Rust library requires its own committed Cargo lock. An external
library can omit its development lock only when its exact source is pinned by consuming
workspace locks. Its declared `kelta-io` Git dependencies must appear in each such lock independently;
another workspace cannot supply missing pins. Present external locks are still inspected,
and each consumer's exported locked build metadata must match its committed lock as usual.

When a local credential cannot read private GHCR metadata, manually dispatch the main-branch
`distribution` workflow with the `candidate_request` JSON input. This uses the workflow's
read-only package credential, existing read-only deploy keys and `KN_GATE_GH_TOKEN` for
private Actions metadata. It does not change permissions or publish anything.

The request has exactly `name`, `services`, `nodeSdk` and `formulaWasm`. `name` is a lowercase slug;
`services` must name **every** image service discovered from the Phase 2 compose files. Each
service supplies exactly a full main-history `commit` plus positive integer `runId` and
`artifactId` for its qualified source-image publisher. `nodeSdk` supplies exactly the positive
integer `runId` and `artifactId` of the matching Web SDK Node publisher. `formulaWasm` supplies exactly the positive integer `runId` and `artifactId` of the selected
Core source’s exact main WASM producer. No paths, shell
arguments, branch refs, optional service omissions or duplicate JSON keys are accepted.

Only a first-attempt main dispatch may prepare a candidate. The wrapper passes literal
arguments to the unchanged authoritative constructor and checks its resulting identities.
It then reuses `candidate_formula.py` to verify the selected Core producer/native CI, current
WASM artifact and all fixed vectors, and the selected Web SDK’s exact six clean Git-blob assets.
After all checks succeed, the workflow uploads `verified-candidate-<run>-<attempt>` containing
`candidate.yaml`, canonical `request.json`, `formula-proof.json`, and a receipt binding their SHA-256 values to the
workflow source/run. A failed construction produces no successful preparation artifact.

Before committing the YAML, verify the actual workflow/run/checkout and artifact origin,
compare the retained request to the intended exact source graph, and check the receipt hashes.
Commit it under `candidates/` through normal reviewed, clean-CI changes. The separate milestone
workflow then verifies the candidate again before starting either topology. Preparation is
not deployed acceptance: integration, secret scanning, cleanup seals and the approved release
order remain required before tags/releases. The Formula proof must be retained with milestone
evidence and match the same selected Core/Web SDK commits; qualification does not substitute
for real native/WASM behavior in the integration run.
