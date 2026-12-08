# P3.16 — The Phase 3 gate: the cumulative list, the automation suite and its stack, parity v3

> **Status:** ✅ Closed 2026-11-12 by Craig's decision, without a passing gate run: "just pass phase 3 gate as complete. we will catch anything in phase 4".
> Spec reviewed (Craig, 2026-11-09: "auto approve everything"); drafted 2026-11-09. Built: the list,
> the runner and workflow changes and parity (C1–C3, C6, the C7 tooling), the automation suite's
> secrets (C2, kelta-io/kn-dev#478), the stand-in overlays and `pin --phase` (C4, C5), the Phase 3
> pin. No Phase 3 run passed twice on both topologies, so no `reports/p3-*` file exists (→ §9, The
> gate runs and the close).
> Not a security slice: no path of CLAUDE.md rule 10 changes. Its exit ends the Phase 3 security
> auto-merge exception. The Phase 4 exception (Craig, 2026-11-11) continues it until the Phase 4 gate.
> **Repos:** kn-dev (`acceptance/gate/`, `scripts/gate.sh`, `scripts/distribution.py`,
> `.github/workflows/gate.yml` and `acceptance.yml`, the Phase 3 gate overlay, `distribution.yaml`,
> `inventory/gen/parity.py`, `reports/`) · **Extractor session:** the Phase 3 planner session,
> 2026-11-09 · **Implementer session:** —
> **Reference:** Kelta Next only: kn-dev `da97863` (spec p2/39's runner as built, specs p1/12 and
> p2/39, [`README.md`](README.md) → The gate). Today's Kelta has no gate; nothing there is read.

## 1. Scope

The Phase 3 gate (ROADMAP → Phase 3; [`README.md`](README.md) → The gate): every Phase 1 and
Phase 2 suite again plus the Phase 3 suite `acceptance/automation/`, green twice in a row on both
topologies from fresh volumes, on one pinned `distribution.yaml` and one kn-dev commit; then
`reports/p3-gate.json`, `reports/p3-parity.md` and the tag `phase-3`. Slice p2/39 generalized the
runner by phase; this slice supplies what Phase 3 adds and removes the places that still name only
phases 1 and 2. It changes no product behavior and asserts nothing new: its cases are the slices'.

It starts when slices 01–15 are ✅ Built (README → Order and waves, wave 6) **and** Phase 2's gate
has passed (`reports/p2-gate.json` committed, spec p2/39 → Exit): the Phase 3 list holds every
Phase 2 entry, so a Phase 3 pass before Phase 2's would claim what Phase 2 never proved on its own
list. Runs before then are diagnostics (spec p2/39 → The Phase 2 list and fixtures), never a gate.

### Terms

| Term | Meaning |
|---|---|
| gate list | `acceptance/gate/p<n>.yaml`, the checked list of suites, counts, probes, exclusions and timeouts (spec p1/12). |
| test overlay | A compose file that only test stacks layer (`compose/overlays/test.yaml`, `compose/overlays/p3.test.yaml`, …); a dev stack never does. |
| gate overlay | A compose file that only gate stacks layer: no published port, inputs by content (`compose/overlays/gate.yaml`, `compose/overlays/p<n>.gate.yaml`). |
| run budget | The minutes one run (stack up, fixtures, every suite, teardown) may take. |

### Current state (kn-dev `da97863`)

What already carries over to phase 3 (spec p2/39 as built):

- `scripts/gate.sh` takes any positive `KN_GATE_PHASE`, reads `acceptance/gate/p<n>.yaml`, checks
  the list's `phase` and `env.KN_PHASE` and the distribution's phase, writes `out/p<n>`, names the
  project `<prefix>-p<n>`, and gates Mailpit, the `kn` binary copy and the Node probe on `>= 2`.
- `verdict.mjs` and `lib/` are phase-generic (run, merge and list phases must agree; the
  later-phase rule drops `forSlice('p4/…')` and later). Both gate schemas take any `phase >= 1`.
- `distribution.py stack-files <topology> --phase n` adds `compose/overlays/p<m>.yaml`,
  `compose/overlays/split.p<m>.yaml` and `compose/overlays/p<m>.gate.yaml` for each `2 <= m <= n`, skipping a missing
  overlay above phase 2. Today phase 3 resolves to the Phase 2 files, plus `compose/overlays/split.p3.yaml`
  on split.
- `parity.py --phase 3` reads `reports/p3-gate.json`, `p3-acceptance-tests.json` and
  `p3-acceptance-meta.json`, covers rows with `target.phase <= 3` and specs p1–p3, and
  `parity.yml` checks every committed `reports/p*-gate.json` and `p*-parity.md`.

What still names only phases 1 and 2, or is missing:

1. `.github/workflows/gate.yml`: the `phase` input's options are `['1', '2']`, a `case … in 1|2)`
   refuses others, the Rust toolchain step runs only for phase `2` or a candidate, and the upload
   path is `out/p2` for phase 2 and `out` otherwise (phase 3 writes `out/p3`). The push trigger
   (a change to `distribution.yaml`) always runs phase 1. Run 1 and Run 2 have a literal 270 min
   each and the job 600 min.
2. `acceptance/gate/env.sh` has no `kn-automation` entry, and `kn-platform` checks
   `KN_PHASE == 2`, so at phase 3 it would drop the Phase 2 variables (`SEARCH_CHECK`, the PORTAL,
   realtime and rate-limit values).
3. The runner image (`acceptance/gate/Dockerfile`) installs a fixed suite list without
   `acceptance/automation`; `test/dockerfile.test.mjs` and `test/env.test.mjs` read only
   `p1.yaml` and `p2.yaml`; `acceptance.yml` validates and counts only those two lists.
4. `distribution.py pin` has no phase: it copies the current file's `phase` and service keys, so
   it cannot add `kn-notify` or the Phase 2 and 3 infrastructure. `distribution.yaml` is released
   mode at phase 1 (no `phase` key).
5. The GitHub stand-in (spec p3/15 C17, C18) lives in test overlays (`compose/overlays/p3.test.yaml`,
   `compose/overlays/split.p3.test.yaml`, `compose/github-stand-in.yaml`), which `stack-files` never
   layers, and a gate overlay for it does not exist. A shared `compose/github-stand-in.yaml`
   without `x-kn-phase: 3` would count as Phase 1 infrastructure in `compose_services`.
6. `acceptance/automation/` mints and reads secrets (vault credentials, webhook signing secrets,
   tokens) but registers none with the run's secret inventory, as `acceptance/api/support/run-secrets.ts`
   does.
7. `acceptance/gate/p3.yaml` does not exist.

The automation suite (`KN_PHASE=3 npx playwright test --list`, 2026-11-09, before slice 12's
cases): 244 cases in 14 files; spec p3/12 adds 20. `workers: 1`; several cases wait for a
once-a-minute schedule (up to 3 min) or for record-trigger and webhook runs. No other suite has a
`forSlice('p3/…')` case; every other suite lists the same number of cases at `KN_PHASE=2` and `3`.
One Phase 2 exclusion turns live: `streams.spec.ts › the other kept streams…` expects
`KELTA_EVENTS`, a Phase 3 stream (spec p3/09 C4).

## 2. Behavior to keep

Spec p2/39's R5–R18 hold for phase 3 unchanged; restated here only as they bind this slice.

| # | Rule | Source |
|---|---|---|
| R1 | Phase 3 selects `acceptance/gate/p3.yaml`, sets `KN_PHASE=3` everywhere, refuses a set `KN_SLICES`, and every command and report uses phase 3. | spec p2/39 R5 |
| R2 | The list holds every Phase 1 and Phase 2 suite again and every Phase 3 case; no missing suite or fixture is skipped silently. A later-phase case is out by rule; any other exclusion needs Craig. | spec p2/39 R6, R7 |
| R3 | Cases resolve before the run and the list's counts are checked; a missing, skipped, failed, timed-out, interrupted, flaky or retried selected case fails the run; `--retries=0`. | spec p2/39 R8, R9 |
| R4 | A topology passes after two consecutive passing runs in one job attempt, each from fresh project-scoped volumes and fixtures, both topologies on one distribution hash and one kn-dev tests commit. | spec p2/39 R10, R11 |
| R5 | Images are pulled by digest and every running container's digest is checked before fixtures; a local image run is a diagnostic. | spec p2/39 R12 |
| R6 | Both topologies keep their origins, assertion keys, test overrides and no-host-port gate layout; no test mail and no git push leaves the stack. | spec p2/39 R13; README → The gate |
| R7 | Each run is isolated by phase, topology and project, tears down on every path, and every job and step has a bounded timeout. | spec p2/39 R14 |
| R8 | Run secrets stay private and are scanned out of every retained log and artifact. | spec p2/39 R15 |
| R9 | Artifacts and reports are `p3-gate-*`, `reports/p3-gate.json`, `reports/p3-parity.md`; Phase 1 and 2 reports stay reproducible. | spec p2/39 R16 |
| R10 | Parity v3 covers rows with `target.phase <= 3` and the visible deliberate changes of specs p1–p3; Phase 3 closes only with both pairs passing, the reports committed and no required row red or untested. | spec p2/39 R17, R18 |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **The gate list `acceptance/gate/p3.yaml`**: `schema: 1`, `phase: 3`, `topologies: [all-in-one, split]`, `env: { KN_PHASE: "3" }`; every entry of `p2.yaml` in its order, with counts measured at `KN_PHASE=3` (`node acceptance/gate/verdict.mjs counts`), then `kn-automation` (`dir: acceptance/automation`, every case, `timeout` from C6). `exclude` is `p2.yaml`'s without the "other kept streams" entry, which runs at phase 3. `timeouts` is `p2.yaml`'s plus `run` (C6). | no | R2; README → The gate |
| C2 | **The automation suite joins the runner.** `env.sh` maps `kn-automation` to: `admin_a`, `member`, `tenant_b` and `platform` (as other suites); `MAILPIT_URL=http://mailpit:8025`; the git tenant's `GIT_TENANT_BASE_URL`, `GIT_TENANT_TOKEN` and `GIT_TENANT_PAT` (minted as `fixtures.sh` bootstraps that tenant, spec p3/15 §6 → Environment) and `GITHUB_STAND_IN_URL=http://github-stand-in:8080`; the shell sign-in `UI_BASE_URL`, `UI_TENANT_SLUG`, `UI_USERNAME`, `UI_PASSWORD` and `UI_SECURE_ORIGINS=1` (as `kn-ui-runtime`); and `probe_common`. Every token it mints is registered with the run's secret inventory, as for the other suites. The runner image installs `acceptance/automation` (`npm ci`), and the Dockerfile's suite list, `test/dockerfile.test.mjs` and `test/env.test.mjs` read the suites of every `acceptance/gate/p*.yaml` instead of a fixed list. `acceptance/automation/support/run-secrets.ts` registers each secret a case mints or reads back (a credential's value, a webhook signing secret, a token) as `acceptance/api` does, so a leak in the report is found by the scan. | no | R2, R8 |
| C3 | **No phase is named in the runner's code.** `env.sh`, `fixtures.sh` and `scripts/stack-origin.sh` test `KN_PHASE >= n` where a phase adds something, never `== n` (`kn-platform`'s `== 2` becomes `>= 2`). `gate.yml`'s `phase` input is any phase whose list is committed (the preflight refuses one without `acceptance/gate/p<n>.yaml`), the Rust toolchain step runs for every phase `>= 2`, and the upload path is `out/p<n>` for every phase `>= 2`. `acceptance.yml` validates and counts every committed `acceptance/gate/p*.yaml` at its own `KN_PHASE`. `parity.py`'s "Phase 2" wording names the selected phase. | no | p2/39 C3 meant every later phase to reuse the runner; four places still hard-code 1 and 2 |
| C4 | **The stand-in joins the gate stacks.** `stack-files` layers, for each phase `m >= 3`, `compose/overlays/p<m>.yaml`, then `compose/overlays/p<m>.test.yaml` (all-in-one) or `compose/overlays/split.p<m>.yaml` and `compose/overlays/split.p<m>.test.yaml` (split), then `compose/overlays/p<m>.gate.yaml`, each optional when absent and each required to declare `x-kn-phase: m`. Phase 3 all-in-one: `compose.yaml`, `compose/overlays/test.yaml`, `compose/overlays/gate.yaml`, `compose/overlays/p2.yaml`, `compose/overlays/p2.gate.yaml`, `compose/overlays/p3.test.yaml`, `compose/overlays/p3.gate.yaml`; split: `compose.split.yaml`, `compose/overlays/split.test.yaml`, `compose/overlays/split.gate.yaml`, `compose/overlays/p2.yaml`, `compose/overlays/split.p2.yaml`, `compose/overlays/p2.gate.yaml`, `compose/overlays/split.p3.yaml`, `compose/overlays/split.p3.test.yaml`, `compose/overlays/p3.gate.yaml`. `compose/overlays/p3.gate.yaml` (`x-kn-phase: 3`) resets the stand-in's ports and replaces the stand-in CA config that `kn` (all-in-one) or `kn-core` (split) trusts with `!override {environment: KN_GATE_GITHUB_STAND_IN_CA}`, as `compose/overlays/gate.yaml` hands over the role script and the edge key: the daemon on `kn-runner` cannot see the checkout. `gate.sh` reads `github-stand-in/certs/ca.test-only.pem` into that variable and forwards it to the runner container. The stand-in image carries its own leaf certificate (`github-stand-in/Dockerfile`). `compose/github-stand-in.yaml` declares `x-kn-phase: 3`, so `compose_services` counts the stand-in as Phase 3 infrastructure. `kn/tests/compose.rs` checks the overlay: no published port, the CA by content, and the stand-in in no stack that is not a test or gate stack. | no | spec p3/15 C18 left these to this slice; R6 |
| C5 | **The platform at phase 3 is a released `distribution.yaml`.** `distribution.py pin --phase <n>` writes `phase: n` and `name: phase-<n>` and takes the services and the infrastructure from phase `n`'s compose files (as candidate construction does for phase 2), so a Phase 3 pin lists `kn-notify`, the clock provider as `postgres`, Mailpit and the stand-in, each by digest; without `--phase` it keeps the file's phase. The stand-in's image is `ghcr.io/kelta-io/kn-github-stand-in:<commit>` from kn-dev `main` (its workflow, spec p3/15 C17), pinned in `compose/github-stand-in.yaml` by digest like the clock provider. `check` validates a phase-3 file as any released file. The push-triggered gate (a change to `distribution.yaml` on `main`) runs the phase that `distribution.py get phase` reports, not phase 1. The Phase 3 pin is one kn-dev PR, after the last Phase 3 release and the `kn/Cargo.toml` pin. | no | D1 |
| C6 | **Budgets come from the list.** The list's `timeouts` gains `run` (minutes one run may take, every step included). `gate.yml` gains a `plan` job that reads the selected list and outputs the run budget and the job budget (`2 × run + 45`); the matrix job's `timeout-minutes` and the Run 1 and Run 2 steps' `timeout-minutes` use them instead of the literals 600 and 270. `p2.yaml` gets `run: 270`, today's value. For `p3.yaml`, the implementer measures two local runs of the full list per topology and sets `run` to the longer plus 50 %, and `kn-automation`'s `timeout` to its longest suite time plus 50 %, recording both measurements in the PR. `kn-runner` runs self-hosted, so a job over six hours is allowed. | no | rule 1: a longer list must not need a workflow edit; R7 |
| C7 | **Exit.** After both topology pairs pass in one workflow run: `verdict.mjs merge` writes `reports/p3-gate.json`, the mapping is frozen as `reports/p3-acceptance-tests.json` and `p3-acceptance-meta.json`, and `parity.py --phase 3 --exit` writes `reports/p3-parity.md` (no row red or untested). One kn-dev PR commits them, sets ROADMAP's Phase 3 status and [`README.md`](README.md)'s status and row 16 to ✅, and tags its merge commit `phase-3`. The Phase 3 security exception then ends (CLAUDE.md rule 10), and the Phase 4 exception (Craig, 2026-11-11) continues it: `allow_auto_merge` stays on for kn-identity and kn-edge until the Phase 4 gate. | no | R10; CLAUDE.md rule 10 |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| A Phase 3 source candidate (`candidates/phase-3.yaml`) | Phase 3's repos tag and release after each merge, so a released pin exists (D1); candidate construction stays Phase 2's and is not generalized | `scripts/candidate_distribution.py`, `candidate_request.py` (phase 2 only) |
| Milestone runs for phase 3 | the slices ran their cases on local stacks before ✅ Built; a milestone was Phase 2's interim evidence | `scripts/gate.sh` (milestone mode is phase 2 only) |
| A gate run against github.com or a real mail relay | the stand-in and Mailpit stand for them; `github-conformance.yml` checks the stand-in against GitHub outside the gate | spec p3/15 C17; README → The gate |

## 5. Open questions

None for Craig. Design calls open to review:

- **D1. Released, not a source candidate.** Phase 2 gated a source candidate because Craig chose
  no intermediate tags for it (spec p2/39 → Release decision, 2026-11-07). Phase 3's slices tag
  after each merge (CLAUDE.md → Phase 2 delivery and releases; kn-core v0.36.0 shipped slice 01), so
  a released `distribution.yaml` at phase 3 pins what users install, with no source-CI or artifact
  evidence chain to extend to a new phase. Should Craig want one coordinated Phase 3 release
  instead, the candidate path is generalized by phase (its two `2` literals) and the gate runs on
  `candidates/phase-3.yaml`; nothing else in this spec changes.
- **D2. The stand-in stays in test overlays.** Folding it into a `compose/overlays/p3.yaml` would put a test
  CA in the dev stack, which spec p3/15 C18 forbids (a dev stack used with a real token must never
  trust it). The gate order layers each phase's test overlay before its gate overlay instead.
- **D3. Phase 2 first.** A Phase 3 pass would prove the Phase 2 suites too, but only on the Phase 3
  list and parity; `reports/p2-gate.json` and its parity are Phase 2's own exit (spec p2/39 R18).
  Running the gates in order keeps each phase's evidence its own.
- **D4. Budgets as list data.** A run budget in the list moves with the suites it bounds; the
  workflow keeps only the arithmetic. The `+45` covers preflight (5 min) and prepare (40 min).

## 6. Test map

The black-box result of this slice is the gate itself: `gate.yml` with phase 3, both topology
pairs passing, merged into `reports/p3-gate.json`. Its tooling has these tests.

| Rule | Test | Where |
|---|---|---|
| C1 | `acceptance.yml`: `verdict.mjs validate` and `counts` on `p3.yaml` at `KN_PHASE=3`; `list.test.mjs › every committed list validates at its own phase` | kn-dev |
| C2 | `env.test.mjs › kn-automation receives its variables and no other suite's`, `dockerfile.test.mjs › the image installs every suite a list names`, `scan-secrets.test.mjs › an automation run secret is found` | kn-dev |
| C3 | `scripts/test_gate_workflow.py › any committed phase is accepted and an uncommitted one refused`, `…› the upload path is out/p<n> from phase 2`, `…› the toolchain step runs from phase 2`; `scripts/gate_test.sh` (phase 3 selects its list, project and output; `KN_SLICES` refused) | kn-dev |
| C4 | `scripts/test_distribution_phase.py › phase 3 stack files layer the test overlay before the gate overlay`, `…› a phase overlay without its marker is refused`, `…› the stand-in is phase 3 infrastructure`; `scripts/gate_test.sh › the stand-in CA reaches the runner by content`; `kn/tests/compose.rs › the phase 3 gate overlay publishes nothing and passes the CA by content` | kn-dev |
| C5 | `scripts/test_distribution.py › pin --phase 3 takes phase 3's services and infrastructure`, `…› pin without --phase keeps the file's phase`; `scripts/test_gate_workflow.py › a push runs the distribution's phase` | kn-dev |
| C6 | `scripts/test_gate_workflow.py › the plan job's budgets come from the list`; `list.test.mjs › timeouts.run is required and positive` | kn-dev |
| C7 | `inventory/gen/test_parity.py › phase 3 reads and writes its own files`, `…› the passing-pair error names the selected phase` | kn-dev |

## 7. Contracts touched

- `acceptance/gate/schema/gate-list.schema.json`: `timeouts.run` (required, minutes); the
  `fixture` enum gains `kn-automation` only if an entry names it.
- `schemas/distribution.schema.json`: unchanged (`phase` exists).
- No kn-protocol change.

## 8. Docs to update

- kn-dev `CLAUDE.md`: Gate runner (phase 3, budgets from the list, the stand-in overlays and
  `KN_GATE_GITHUB_STAND_IN_CA`), `distribution.yaml` (`pin --phase`, the push-triggered phase), and
  at exit rule 10 (the Phase 3 exception ended).
- `acceptance/gate/README.md`: the Phase 3 list, the automation suite's variables, `timeouts.run`.
- `acceptance/automation/README.md`: the gate's values for its variables; `support/run-secrets.ts`.
- [`README.md`](README.md) row 16 and status; ROADMAP's Phase 3 status at exit.
- `inventory/README.md`: parity v3.

## 9. Build record

- **Budgets measured in CI (C6).** Gate runs happen only in CI: worker-01 allows at most two local
  test stacks machine-wide, and one full gate run per topology is beyond it. So `p3.yaml`'s
  `timeouts.run` and `kn-automation`'s `timeout` are first set to `270` (Phase 2's run budget) and
  `3600`; the diagnostic Phase 3 runs before `reports/p2-gate.json` (§1) measure them, and the
  values become the longer run plus 50 % and the suite's longest time plus 50 %, recorded here.
- **`run` is required by `verdict.mjs validate`, not the schema.** The milestone list's `selection`
  reuses `gate-list.schema.json` and never runs in `gate.yml`; a schema-required `run` would change
  its frozen list. `loadList` refuses a gate list without it (`list.test.mjs › timeouts.run is
  required and positive`). `p1.yaml` and `p2.yaml` get `run: 270`, the old literal.
- **The plan job validates the selection.** `gate.yml`'s former "Validate gate selection" step of
  the topology job moved into `plan`, which runs before any credential (`test_gate_workflow.py ›
  the plan job holds no credential`) and also reads `timeouts.run`.
- **A dependency by commit is its tag (C5).** kn-shell v0.9.1 names kn-sdk-web by the commit
  `6ceff13…`, which is kn-sdk-web v0.8.1 (kn-shell has named it by commit since v0.7.0), and the
  released `discover` refused any dependency not named by tag. It now reads a full commit as the
  one tag of the repo that peels to it and records that tag; a commit no tag names, or two tags
  name, still fails (`test_distribution.py › test_a_commit_one_tag_names_is_that_tag` and its two
  negatives). A short commit still reads as a tag name and fails as "not a tag of it".
- **The installed Node SDK in a released file (C5).** The first Phase 3 run (42792937911, the
  push of the pin) stopped on both topologies before `up`: "Node SDK preparation failed". The
  `kn-sdk-node` probe runs kn-sdk-web's private Node archive, which only a phase 2 source candidate
  named (`candidate.nodeSdk`). A released file from phase 2 now names it in `gate.nodeSdk`: the
  `node-candidate.yml` artifact of the pinned kn-sdk-web commit, written by `pin --node-artifact`
  and verified by the gate host exactly as a candidate's (main ancestry, exact-source CI, the
  publisher's attempt and checkout, the archive's checksum and provenance). `check` refuses a
  phase 2 or later released file without it (`test_distribution.py ›
  test_a_released_file_from_phase_2_names_its_node_sdk_artifact`, `test_node_sdk_probe.py ›
  test_a_released_distribution_selects_its_gate_node_sdk`). The artifact expires after 30 days,
  so a later gate of the same pin first runs `node-candidate.yml` again and re-pins.
- **The Phase 3 pin.** `distribution.yaml` `phase-3`: kn `fd83d84` (kelta-io/kn-dev#481), kn-core
  v0.48.0, kn-identity v0.6.18, kn-edge v0.6.10, kn-notify v0.4.7, kn-shell v0.9.1, kn-sdk-rust
  v0.27.1, kn-sdk-web v0.8.1, pingora 0.9.0-kn.4; the clock provider as `postgres`, Mailpit and
  the stand-in by digest; `gate.nodeSdk` kn-sdk-web v0.8.1's Node candidate (run 42809118571,
  artifact 13760147987).
- **The diagnostic run's fixes, and the re-pin.** Diagnostic 42942791189 (before
  `reports/p2-gate.json`) failed on both topologies for the same causes. The suites caught up
  with Phase 3's contracts and seeds (kelta-io/kn-dev#496), and the tasks sample was re-sealed for
  kn-core v0.48.0's collections schema (#497). The product fixes: a full admin-ui reset fits its
  session and answers `503` when it runs out of time, seeded trigger types pass their schema, and a
  committed collection definition is never written again (kelta-io/kn-core#212, #213). The
  credential editor renders its page's `h1` (kelta-io/kn-shell#99). kn-sdk-web takes kn-core
  v0.48.0's Phase 3 core schemas and saves an early list mode switch (kelta-io/kn-sdk-web#73). Re-pinned
  `phase-3`: kn `cf681cf` (kelta-io/kn-dev#498), kn-core v0.49.0, kn-identity v0.6.19, kn-edge
  v0.6.11, kn-notify v0.4.8, kn-shell v0.9.2, kn-sdk-web v0.8.2, with kn-sdk-rust v0.27.1, pingora
  0.9.0-kn.4 and the infrastructure unchanged; `gate.nodeSdk` is kn-sdk-web v0.8.2's Node
  candidate (run 42965130228, artifact 13831320686).
- **Setup screens keep their tree while authorization converges, and the kn-shell re-pin.** Two
  gate runs on that pin each failed on one topology, on a setup screen that unmounted mid-case.
  Run 43023081834's split run 2 lost `/setup/packages`' apply result: a replica's reload ended
  every view watch with `resync`, and the shell's setup gate unmounted on it. Its all-in-one run 1
  read the UI manifest while the previous case's reset converged and got kn-core's busy `503`
  (`acceptance/ui-runtime/support/admin.ts` reads it again for up to 15 s, kelta-io/kn-dev#502).
  Run 43074360992's split run 1 lost `/views/:name/edit`'s builder: kn-core-2's authorization
  converged for about 1.4 s, the new watch answered `view.unavailable` and the render read `503`,
  and the gate unmounted the builder until the socket came back 13 s later. Its all-in-one run 2
  stopped before `up` during a GitHub Actions incident ("Node SDK preparation failed"; its
  artifact upload timed out too), not on the platform. A setup view now keeps its tree for at most
  10 s on `resync`, `view.unavailable` or a transient `503`, timeout or network failure, re-reading
  in place with a jittered backoff, one read at a time; `access`, a denial or a `404` still unmount
  at once (spec p2/41 D10, accepted by Craig with its widened D8 bound in kelta-io/kn-dev#504 and
  #509; kelta-io/kn-shell#101–#104, released as kn-shell v0.9.3). Earlier suite fixes on the same
  pin: Phase 3's catalog walks fit their budgets and the Node probe waits out a stall (#500); the
  sign-in flood waits for every replica, and route walks take the first `h1` (#501). Re-pinned
  `phase-3` with kn-shell v0.9.3; every other pin and `gate.nodeSdk` (run 42965130228, artifact
  13831320686, valid until 2026-12-11) are unchanged.
- **The gate runs and the close.** Every Phase 3 run on the `phase-3` pins, by `gate.yml` run:

  | Run | all-in-one | split |
  |---|---|---|
  | 42792937911 (pin push) | stopped before `up`: Node SDK preparation | the same |
  | 42942791189 (diagnostic) | run 1 1887 of 1926 | run 1 1897 of 1927 |
  | 42976224571 (#499 push) | run 1 1925 of 1927 | run 1 1925 of 1927 |
  | 42999834205 (`a950483`) | run 1 1926 of 1927 | run 1 1927 of 1928 |
  | 43023081834 (`8153141`) | run 1 1925 of 1927 | run 1 passed, run 2 1927 of 1928 |
  | 43074360992 (`2375fd1`) | run 1 passed, run 2 stopped: GitHub Actions incident | run 1 1927 of 1928 |
  | 43122099218 (#511 push, kn-shell v0.9.3) | run 1 passed 1927 of 1927, run 2 1924 of 1927 | run 1 1925 of 1928 |

  After the diagnostic run, each failing run failed on one to three cases. Most causes found were
  fixed in the suites (#496, #500, #501, #502, kelta-io/kn-dev#516) or in released services
  (kn-core v0.49.0, kn-shell v0.9.2 and v0.9.3). Run 43122099218 attempt 2 was
  cancelled when Craig closed the phase. The last run's failures:
  - Split: the edge answered `503` to every tenant API call for 87 s. Its config backstop reloaded
    the tenant policies, then one settings read to a slow kn-core replica failed. kn-sdk-rust
    v0.27.1's backstop then calls the edge's invalidation, which closes every tenant's follower
    until the next backstop period or config event (`crates/kn-nats/src/config.rs`; kn-edge
    `TenantPolicies::load_all`).
  - All-in-one: a sign-in met `503` for about 8 s while `rate_authority FOR UPDATE` waited 7.6 s.
    That wait recurs every ~22 min 42 s. The run monitor's filter was also lost while the shell
    re-read the manifest five times in 6 s.

  By then `main`'s `kn/Cargo.toml` pinned Phase 4 releases (kelta-io/kn-dev#514), so no Phase 3
  product fix could reach the gate's pins. Craig closed the phase on 2026-11-12: "just pass phase 3 gate as complete. we will catch anything in phase 4". The
  Phase 4 gate list is cumulative and runs every Phase 3 case again. The three defects above are
  Phase 4 follow-ups: retry a failed config backstop instead of closing authorization for a whole
  period; find what holds `rate_authority` for 7 s; keep a list's filter across a manifest re-read.
  The parity tool's Phase 3 reader (C7) stays, and no `reports/p3-gate.json`, frozen mapping or
  `p3-parity.md` is committed: `parity.py --exit` and the `parity` workflow refuse a gate that did
  not pass, and the Phase 3 rows turn green with the Phase 4 report.
- **Budgets (C6) as measured.** Run 42976224571's run 1 took 160.5 min (all-in-one) and 165.1 min
  (split); `kn-automation` took 1481 s and 1422 s. The rule's values would be 248 min and 2222 s.
  Every measured run fits the list's current 270 min and 3600 s, so `p3.yaml` keeps them: no gate
  run validated a change.
