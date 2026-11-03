# Completed-source milestone integration

This namespace produces partial integration evidence, never an official phase gate.
The `Completed source milestone integration` workflow is manual, main-only and rejects
workflow retries. It requires a tracked phase2 **source-candidate** distribution with verified
publisher/source/dependency evidence and digest-only images. It builds no applications.
The pinned existing runner machinery provides fixtures, Mailpit, isolation, digest checks,
secret scanning and cleanup. Official `p1.yaml` and future complete `p2.yaml` remain separate.

The release-scope audit expands the original five-slice proposal before any real manifest is frozen.
Its closed public scope is 01–10, 09a, 13–16 and 40; slice12 native/probe evidence and
slice39 provenance remain explicit supporting evidence, not invented Playwright tags.

The only approved selection name is `implemented-platform-cohort`. Its closed wrapper is
`{milestone, selection}`; `selection` uses the existing gate-list shape. Shared optional
`files`, `config` and `fixture` selectors stay inside the suite directory and the existing
fixture mappings. `milestone` declares its exact allowed slices, untested work, one or two
fresh runs per topology, and the SHA256 of a checked frozen discovery file. Every declared slice must have at least
one eligible frozen and recorded case on each topology; exclusions cannot erase its coverage. Both topology
reports must have one source/test/distribution/selection cohort. A pair requires the existing
strict two-consecutive-run merge. Retrying a selected test or hiding a selected skip fails.

Preparation intentionally requires reviewed, real discovery. A complete checked manifest
and snapshot are not generated from guessed counts. Once every selected fixture/test lands:

1. Record the actual selected counts in the wrapper with KN_PHASE=2 and KN_SLICES unset.
2. Run `node acceptance/gate/milestone.mjs freeze --list acceptance/milestones/implemented-platform-cohort.yaml --out acceptance/milestones/implemented-platform-cohort.cases.json`.
3. Review every case ID/tag, record the file SHA256 in the wrapper, commit both, and run
   `milestone.mjs counts --list acceptance/milestones/implemented-platform-cohort.yaml`.
4. Dispatch the milestone workflow with the real committed candidate path. Missing selected
   fixtures, tests, manifests, provenance or discovery are failures, never skipped evidence.

The host opt-in is `KN_GATE_PHASE=2 KN_GATE_MILESTONE=implemented-platform-cohort` with
`KN_GATE_DISTRIBUTION=candidates/<actual-file>.yaml`. Unset mode still requires the complete
phase list. Milestone mode refuses local images and uncommitted acceptance inputs. Outputs
live under `out/milestones/implemented-platform-cohort/`; each result is `kind: milestone-run`,
and the aggregate is `kind: milestone`. Evaluation first writes passed:false; only a strict
host receipt after actual secret scan and bounded cleanup can seal it. That receipt binds
manifest/discovery, run/topology, cohort and the exact evaluation hash. A missing private fixture inventory is an incomplete scan, never a successful seal.
The official verdict CLI rejects both result kinds,
the wrapper, and milestone resolved cases. No intermediate `kind: run` result is retained.

The checked `implemented-platform-cohort.yaml` and its exact case snapshot are discovered from
merged fixture/transport sources. They contain 1,005 unique Playwright case IDs with no
cross-pass duplication; combined UI runs its110 P1 (including two setup) and 41 P2 cases once.
The reviewed eligible Playwright counts are 1,002 all-in-one / 1,003 split, plus 64 declared native
probe cases per topology (including the 11-case user-tables probe and installed Node probe).
Final qualified source-candidate selection and actual fresh both-topology execution remain
pending. No integration pass or release is claimed by discovery or tooling checks.

One exact existing P1 conditional deferral remains: the setup group-filter case needs a later
slice to seed a second group (P1 spec 11); the current production composition still seeds only
`core`. This behavior is not runtime-certified here. Shell source `8f7e37c`'s
`mfe/setup/src/SetupHub.test.tsx:106` has the native two-group filter test; its source CI is
supporting native evidence, not a substituted deployed pass. All twelve actual 09a MFE jobs stay
selected. The future prerequisite is a genuine later package/category contribution; no fixture
variant, SQL seed, read-only relaxation or phantom production category is introduced.

The [official execution-ordering follow-up](../../specs/p2/milestones/official-gate-execution-seal-followup.md)
remains required for Phase39/full-phase acceptance; milestone sealing does not fix it silently.

The JSON:API conformance suite uses a planner-derived `KN_GATE_OPERATION_SCOPE` envelope only
inside its milestone child process. It binds the tracked raw manifest SHA256 and the vendored
Protocol operation-table SHA256 to the complete reviewed cohort scope. One pure ownership
projection feeds both individual operation cases and every aggregate loop. The retained plan
records selected operation IDs/owners and omitted contract-only owners with reasons. It cannot
express individual operation exclusions. Official CLI/host mode rejects ambient scope, and
neither official nor milestone manifests may author it. Global slice detection is unchanged.
The operation table is refreshed from Protocol `b479aebdc9a4fcfc8f4c3ed438ff7f51a89f9cbc`;
its eight additional operations increase raw API discovery to 454 while the Phase1 eligible
214-case selection remains unchanged.

Realtime fixtures use the ordinary public PKCE flow with the exact per-run token/expiring
clients already provisioned through `identity.clients`. Platform cases mint a separate revocable
JWT and mint the short-lived JWT immediately at its expiry-case boundary; the original 30–240s
assertion is unchanged. The handshake case creates/deletes an actual self-PAT. Minted verifier,
code, access/ID/refresh tokens and refresh cookies travel over a private child pipe into the
existing owned 0600 inventory; malformed, missing, oversized or failed capture leaves incomplete
scan evidence and emits only a fixed safe error. A bounded owned process group prevents a hung
credential command from surviving its supervisor. Credential cases keep traces off. No JWT
fabrication, database fixture, timeout/assertion relaxation or new application endpoint is used.
