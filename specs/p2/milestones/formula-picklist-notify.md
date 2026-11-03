# Implemented platform cohort integration plan

Status: actual selection/discovery prepared on 2026-11-03. Runtime integration and release remain pending.

The named `implemented-platform-cohort` milestone covers the implemented public behavior since
the repositories' immutable release baselines. Its closed scope is slices 01–10, 09a, 13–16
and 40. It is not a complete Phase 2 gate. The [release-scope audit](release-scope-audit.md)
records actual tag objects, peeled commits, post-tag changes and the public-job mapping.

## Source graph and authority

Use a checked phase 2 source-candidate distribution, with the final qualified source commits,
publisher run/artifact IDs and digest-only images. Historical proposal pins are not final inputs.
All Core-linked crates must share one exact Core source; all eleven Rust SDK crates must share
one exact Cargo SourceID/ref. All four web packages and the installed Node archive must name
the same SDK source. The six formula WASM blobs must bind to the selected Core source and
its successful native/WASM producer evidence. Reject mixed graphs before pulling or starting.

Require actual trusted-main CI checkout proof, current publisher attempt/artifact membership,
archive/lockfile/OCI provenance, registry access using the workflow's real read credential,
and running digest/label verification. A published digest or a local credentials failure is
not registry/deployed success. Do not build applications during integration runs. Runner tools
are built from the checked acceptance sources and hashed verification requirements.

The installed Node probe uses authenticated host preparation and direct private custody. The
runner rechecks the complete candidate/SDK/artifact/proof/archive bindings, then installs the
verified archive offline without GitHub/deploy/npm credentials. Custody is not a fabricated
signature or an alternative to authoritative host verification.

## Actual selection

[The checked wrapper](../../../acceptance/milestones/implemented-platform-cohort.yaml) and
[exact discovery snapshot](../../../acceptance/milestones/implemented-platform-cohort.cases.json)
use `KN_PHASE=2`, `CI=1` and no `KN_SLICES`. They contain 1,005 unique Playwright case IDs;
there are no duplicated cases across suite passes. The planner requires the complete reviewed
slice set and derives one conformance-operation owner projection for both individual cases
and aggregate loops. It retains selected/omitted operation IDs, owners and reasons with the
operation-table hash. Official gate entry points reject the milestone override/results.

| Playwright pass | Actual discovered cases |
| --- | ---: |
| P1 API regression | 214 |
| P1 Edge regression | 53 |
| P1 Identity regression | 121 |
| Identity direct-login-off pass | 1 |
| P1 platform regression | 52 |
| Implemented API jobs | 223 |
| Implemented Edge jobs | 32 |
| Implemented Identity jobs | 1 |
| Implemented platform jobs | 58 |
| Generic config/schema/graph and collection-schema jobs | 47 |
| Ordinary authorization jobs | 51 |
| Combined UI: 110 P1 (including two authentication setup cases) + 41 P2 | 151 |
| Explicit paired-replica authorization fault configuration | 1 |

UI runs once so its authentication dependency cases cannot be repeated by separate selectors.
All twelve actual slice 09a MFE jobs remain selected. The destructive authorization fault case
runs last with its explicit ordinary fixture mapping; the default authorization configuration
alone deliberately excludes that file.

Existing approved exclusions leave **1,002 eligible Playwright cases on all-in-one and 1,003
on split**, plus **64 declared native probe cases per topology**. The latter includes the
actual 11-case slice 12 user-tables probe and one installed Node→Core probe. Slice 12 native
producer evidence and slice 39 provenance/tooling evidence remain explicit supporting proof;
neither receives an invented Playwright tag.

No selected retry, skip, missing/duplicate/unexpected case, later-slice case or `.only` can pass.
A proposed exclusion cannot pass. Frozen identities/tags/counts must match both `--list` and
results. Every declared public slice has eligible cases on both topologies.

## Existing conditional prerequisite and coverage caveat

One exact existing P1 conditional deferral remains: `Setup Home › filter tab narrows the visible
groups`. [P1 spec 11](../../p1/11-catalog-shell.md) explicitly waits for a later slice to seed a
second group. The current implemented composition still seeds only `core`; category records
remain read-only. Slice 09a does not add a second-group seed or a module install API.

The reviewed wrapper preserves that exact existing prerequisite exclusion with an accurate
reason. It does not exclude its file or any actual 09a job. Two-group filtering is **not
runtime-certified** by this milestone. Qualified Shell source
`8f7e37c44b2637e4883a88373c3fbd7bd082a337` contains the native test `group tabs appear when
there are two groups and narrow the groups shown` at `mfe/setup/src/SetupHub.test.tsx:106`.
That is supporting native evidence, not a substituted deployed pass. A genuine later package
contribution remains the future runtime prerequisite. No fixture-only binary, SQL seed,
read-only relaxation or phantom production category is introduced.

Other retained exclusions are the existing unsupported own-issuer-origin walk on all-in-one,
legacy kept streams not due until phases 3/6, and topology-specific probe limitations already
reviewed for P1. Notify workstream delivery is covered separately by slice 07 native/delivery
jobs; it is not claimed from the future legacy-stream case.
Unimplemented slice 11 and 17–37 runtime jobs are outside this named selection; 38 moved to
Phase 8. Contract presence does not certify an unimplemented API. No complete Phase 2 claim.

## Execution and remaining work

Run the manual, main-only milestone workflow using the actual checked candidate path. Require
two consecutive fresh runs on each topology; do not retry a failing workflow/test until green
and call it first-attempt acceptance. Each project uses the released base plus all declared
phase 2 overlays, including Notify and Mailpit. Fixtures use ordinary provisioning, PKCE,
PAT/settings/metadata APIs and explicit owned positive grants; negative authorization cases
receive no blanket grants. Short-lived realtime credentials are minted at the case boundary
and all dynamic secrets enter the private fail-closed scan inventory.

Selected HTTP-only credential clients begin private pending capture before known mint requests,
then inventory only closed OAuth/PAT/claim result fields and refresh/issuer-session cookies.
Generated valid passwords/verifiers are registered before use; credential traces are disabled.
Native PKCE helpers register every intermediate code/verifier/cookie even without fd3, and a
bounded supervisor covers initial provisioning and selected native credential probes. Transport,
parse, capture-limit or native-command failure leaves incomplete evidence. These bounds do not
preempt the selected invalid/oversized-request HTTP assertions or inspect ordinary record JSON.

Retain per-topology lists, results, fixture errors, source/image/proof bindings and sanitized
application logs. A run remains `passed: false` until the host seals actual secret scan and
bounded cleanup success. Missing private inventories or incomplete capture cannot seal success.
The [separate official gate ordering gap](official-gate-execution-seal-followup.md) remains
required work; milestone tooling tests do not certify that full-phase path.

Remaining: finish the actual Notify lifecycle correction and coherent candidate producer chain,
verify the final candidate graph/registry access, execute this exact selection on both topologies
twice, fix genuine failures without weakening assertions/scope, and retain the sealed reports.
Discovery/typechecking/native tooling success is not a runtime integration pass. No tag/release
is authorized by this document alone.
