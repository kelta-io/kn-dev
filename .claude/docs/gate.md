# Gate runner

Part of the kn-dev agent guide ([`CLAUDE.md`](../../CLAUDE.md)). If this file and the code disagree,
trust the code and fix this file in the same PR.

## Gate runner (`scripts/gate.sh`, `gate.yml`)

`KN_GATE_PHASE` selects the runner's checked `acceptance/gate/p<n>.yaml` (default 1).
Missing/unsafe phase inputs or mismatched list/suite `KN_PHASE` values fail before stack work.
The gate phase may be at or below `distribution.yaml`'s phase (an earlier phase's list runs on a
later pin, as phase 4's on the first phase 5 pin, spec ops/monorepo T12), never above it.
Every host/container verdict command receives the selected list and fixtures receive the
phase. Later phases use separate compose project/output defaults; Phase 1 keeps its paths.
Phase 2's cumulative list is `acceptance/gate/p2.yaml` (acceptance/gate README → Source-candidate
workflow selection); Phase 3's is `acceptance/gate/p3.yaml` (every `p2.yaml` entry at `KN_PHASE=3`,
then `kn-automation`; spec p3/16); Phase 4's is `acceptance/gate/p4.yaml` (every `p3.yaml` entry at
`KN_PHASE=4`, then `kn-modules` and the `kn-conformance` probe; from phase 4 the runner container is
`module-fixture` on the stack's network and receives `KN_GATE_TEST_CA_BUNDLE`; spec p4/15). At phase 4
the gate stacks run the module services by digest (`.claude/docs/stacks.md` → The module services in
the gate); `fixtures.sh` waits for their `/livez` (`KN_GATE_MODULE_READY`; `/readyz` stays 503 until a module's first call) and reads
`edge.isolated-ui.origin` back before the suites run (C8). `acceptance/modules/conformance.sh` runs
the kit once per target with `compose run --rm --use-aliases kn-conformance` against the module
twins of the compose profile `conformance`, and prints one PASS per expected pass of
`acceptance/modules/conformance/<target>.json` (a declared skip is an INFO line, never a case; the
list's count is the sum of the targets' passes, 54 + 4 + 48). On split, `kn-conformance-notify`
(`conformance-notify.sh`, 35) runs the kit natively against kn-notify's conformance replica (C6). No runner code names a phase: scripts test `KN_PHASE >= n`.
`gate.yml`'s `plan` job takes the manual `phase` (any phase whose list is committed) or, on a push
that changes `distribution.yaml`, the phase `distribution.py get phase` reports, with a tracked
`distribution.yaml` or `candidates/*.yaml`; it outputs the run budget (the list's `timeouts.run`,
minutes; required in a gate list) and the job budget `2 × run + 45`, the output path (`out/`,
`out/p<n>/` from phase 2) and whether the Rust toolchain step runs (phase 2 on, or a candidate).
`acceptance.yml` validates and counts every committed `acceptance/gate/p*.yaml` at its own phase.
Workflow artifacts/output paths follow the phase, including reuse of topology pairs across
attempts. Candidate preflight installs Rust 1.99.1 for actual locked Cargo metadata and uses
`KN_GATE_GH_TOKEN` for private source Actions reads, separately from its own registry token.
A missing complete phase list fails before credentials, image pulls or stack work.

Parity reporting accepts `inventory/gen/parity.py --phase n`: frozen inputs/output use that
phase's filenames, rows and visible spec changes accumulate through n, and later-phase mappings
must identify the exact kn-dev tests commit. The default Phase 1 report remains byte-stable.
The parity workflow checks every committed phase report/gate and rejects an orphan report.
Phase 2's gate passed on 2026-11-11 (run 42879191033): `reports/p2-gate.json`, `p2-parity.md`.
Phase 3 was closed by Craig's decision on 2026-11-12 without a passing gate run: there is no
`reports/p3-*` file, and the Phase 4 gate re-runs every Phase 3 case (spec p3/16 §9).

The Phase 1 gate (spec p1/12): the gate list `acceptance/gate/p1.yaml` against
`distribution.yaml`'s platform, both topologies, twice in a row each. The suites are this
checkout's `acceptance/` ([`acceptance.md`](acceptance.md)): a gate runs the tests of the kn-dev commit it runs from.

```bash
scripts/gate.sh preflight            # distribution.py check; the gate tooling's tests; verdict.mjs validate
scripts/gate.sh prepare              # pull every pinned image; build the runner image (acceptance/gate/Dockerfile)
scripts/gate.sh run <topology> <n>   # one run, from fresh volumes
scripts/gate.sh pair <topology>      # prepare, run 1, run 2; a failed run ends it
scripts/gate.sh merge <gate.json> <verdict.json|gate.json>…
```

- **A run** (`out/<topology>/run-<n>/`, `acceptance/gate/README.md` → The run directory):
  remove the project's leftover stack (`kn-gate-<topology>`), `meta.json`, `up --no-build
  --wait` of the gate stack, the running digests against the pins (`images.json`; a mismatch
  fails before the fixtures), then one runner container on the stack's network: the stack files
  copied in (`docker cp`), `loopback.mjs` to the edge, `fixtures.sh`, every step of `verdict.mjs
  plan` through `env.sh` (each Playwright suite listed first, then `resolve`, then run with its
  arguments, `--retries=0` among them; each probe's `.out`/`.err`/`.rc`), `verdict`, the
  containers' logs, `scan-secrets.sh` (a hit fails the run and drops the file; when the fixtures
  failed before writing their file it searches for what they registered, `$SECRETS.minted`, so
  the failure's log leaves), the copy out,
  and `down -v` whatever happened. Every command runs under `timeout -k 30` with the list's
  `timeouts:` or the suite's own. A set `KN_SLICES` refuses to run.
- **Reports**: each suite's Playwright JSON report and its `line` output, not the HTML report:
  the HTML report and traces are compressed, so the secret scan could not see a token in them.
- **Evidence binding** (p2/39): merged topology pairs share a phase, distribution hash, exact
  tests commit and gate-list hash. Each topology's consecutive runs also resolve identical case
  selections. Conflicting copies of a run verdict are rejected rather than allowing artifact
  order to overwrite a failure. The merge CLI also requires the requested list's phase/hash;
  historical evidence can be inspected with its matching historical list. Identical duplicate
  verdicts remain readable. This does not itself complete phase selection or candidate publication.
- **Locally**: `KN_GATE_LOCAL_IMAGES=1` keeps the `KN_*_IMAGE` you set (images built locally,
  since no local token reads GHCR), skips the pull and the digest comparison and records each
  image's local id; `KN_GATE_PROJECT_PREFIX`, `KN_GATE_OUT` and `KN_GATE_DISTRIBUTION` move the
  rest. Such a run is evidence, never a
  gate pass. Its run id is `local-<time>`; `pair` gives both runs one (`KN_GATE_LOCAL_RUN_ID`), so
  `merge` reads them as one job. Python is the one `distribution.py` needs (`KN_GATE_PYTHON`).
- **`gate.yml`**: `workflow_dispatch` and pushes to `main` that change `distribution.yaml` (D10);
  `concurrency: kn-gate`. `plan` (above), then a matrix job per topology (`2 × run + 45` minutes:
  preflight, prepare, run 1, run 2, each run `timeouts.run`), each uploading
  `p<n>-gate-<run id>-<attempt>-<topology>`; then `report` merges every verdict of
  the workflow run, earlier attempts included (D7: `download-artifact` with `run-id` and the job
  token, `actions: read`, lists every attempt's artifacts; without a token only the current
  attempt's), and uploads `p<n>-gate-<run id>-<attempt>` (90 days); it fails unless the gate passed.
  Secrets: `KN_DEPLOY_KEYS` and `KN_GATE_DEPLOY_KEYS` (for `distribution.py check`), and the
  optional `KN_NOTIFY_DEPLOY_KEY` and `KN_BILLING_DEPLOY_KEY`, each appended to the key pack only
  when set (`.claude/docs/distribution.md`); `report` needs none.
- `scripts/gate_test.sh` runs gate.sh against stubs of `docker`, `timeout` and `curl` (the
  `distribution` workflow runs it, also on a `gate.yml` change): `--retries=0`, `KN_SLICES`
  refused, every command timed, no `playwright install`, leftover removal and teardown, the digest
  check, the secret scan, the preflight's tooling tests (no other repository read), and
  `gate.yml`'s report reading every attempt's artifacts.
- **The parity report** (`inventory/gen/parity.py`, `inventory/README.md` → Parity report): the
  Exit commits the merged `gate.json` as `reports/p1-gate.json` (with the row mapping it was
  judged by, frozen as `reports/p1-acceptance-tests.json` and `p1-acceptance-meta.json`) and the generated
  `reports/p1-parity.md` (one state per topology for each Phase 1 row; `deferred:` notes; the
  client-visible §3 changes). The `parity` workflow regenerates it and fails on a hand edit, on
  a gate that did not pass, or on a red or untested row.

Candidate dependency references (p2/39): `scripts/candidate_sources.py` accepts a full Git
revision or an already-existing exact upstream tag, peeled with `Sources.peel` to the selected
full commit. Cargo tag/rev/URL identities must stay uniform through every consumer and actual
metadata result. For pnpm, only the declared importer specifier may retain the exact tag;
resolved versions, package keys/resolutions and all nested peer/snapshot refs require the peeled
full SHA and declared package subdirectory. Released-mode validation is unchanged. See
[`candidate upstream-tag validation`](../../specs/p2/milestones/candidate-upstream-tag-validation.md).
