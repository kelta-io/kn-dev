# Gate runner

Part of the kn-dev agent guide ([`CLAUDE.md`](../../CLAUDE.md)). If this file and the code disagree,
trust the code and fix this file in the same PR.

## Gate runner (`scripts/gate.sh`, `gate.yml`)

`KN_GATE_PHASE` selects the runner's checked `acceptance/gate/p<n>.yaml` (default 1).
Missing/unsafe phase inputs or mismatched list/suite `KN_PHASE` values fail before stack work.
The gate phase may be at or below `distribution.yaml`'s phase (an earlier phase's list runs on a
later pin, as phase 4's on the first phase 5 pin, spec ops/monorepo T12), never above it. From phase
5 the images are those of one kn-dev commit, `platform.commit`, which must be this checkout's
`HEAD` or an ancestor of it (spec ops/monorepo D7.7).
The stack is `distribution.py stack-files <topology> --phase <n>`: the base file at the root, then
its overlays from `compose/overlays/` (`.claude/docs/stacks.md` → Layout); the runner receives
`compose.yaml`, `compose.split.yaml` and the whole `compose/` directory.
Every host/container verdict command receives the selected list and fixtures receive the
phase. Later phases use separate compose project/output defaults; Phase 1 keeps its paths.
Phase 2's cumulative list is `acceptance/gate/p2.yaml`; Phase 3's is `acceptance/gate/p3.yaml` (every `p2.yaml` entry at `KN_PHASE=3`,
then `kn-automation`; spec p3/16); Phase 4's is `acceptance/gate/p4.yaml` (every `p3.yaml` entry at
`KN_PHASE=4`, then `kn-modules` and the `kn-conformance` probe; from phase 4 the runner container is
`module-fixture` on the stack's network and receives `KN_GATE_TEST_CA_BUNDLE`; spec p4/15). At phase 4
the gate stacks run the module services by digest (`.claude/docs/stacks.md` → The module services in
the gate); `fixtures.sh` waits for their `/livez` (`KN_GATE_MODULE_READY`; `/readyz` stays 503 until a module's first call) before the suites
run. `acceptance/modules/conformance.sh` runs
the kit once per target with `compose run --rm --use-aliases kn-conformance` against the module
twins of the compose profile `conformance`, and prints one PASS per expected pass of
`acceptance/modules/conformance/<target>.json` (a declared skip is an INFO line, never a case; the
list's count is the sum of the targets' passes, 54 + 4 + 48). On split, `kn-conformance-notify`
(`conformance-notify.sh`, 34 in p5.yaml) runs the kit natively against kn-notify's conformance replica (C6).
Phase 5's is `acceptance/gate/p5.yaml` (every `p4.yaml` entry at `KN_PHASE=5`, then `kn-auth` and
`kn-platform-modules`, then the probes `kn-conformance-p5` (the kit against kn-mcp's and
kn-observability's twins, split only), `kn-oidf` (the OpenID Foundation plans against tenant A's
issuer at the probe's https twin behind `compose/oidf.yaml`'s TLS front, all in the runner's network
namespace; spec p5/23 D2), `kn-cli-smoke` and `kn-mcp-smoke`;
spec p5/23 C1–C3, C8–C11). From phase 5 the runner container is also `sns-fixture` on
the stack's network and receives `KEYCLOAK_URL=https://keycloak:8443`,
`RELAY_MAILPIT_URL=http://mailpit-relay:8025`, the Phase 5 stand-ins' test-only files by content
(`KN_GATE_KEYCLOAK_CERT`, `KN_GATE_KEYCLOAK_KEY`, `KN_GATE_LGTM_TEMPO`, `KN_GATE_RELAY_CERT`,
`KN_GATE_RELAY_KEY`, `KN_GATE_RELAY_AUTH`, and the OIDF front's `KN_GATE_OIDF_CERT`, `KN_GATE_OIDF_KEY`, `KN_GATE_OIDF_CA`, which compose and `oidf.sh` read too; `op.conformance.test` maps to `127.0.0.3`) and the pinned CLI files
(`KN_GATE_CLI_PINNED_FILES`, `distribution.py get images.kn-cli.files`; C4, C6). `fixtures.sh`
waits for Keycloak, LGTM and, on split, kn-mcp and kn-observability before any fixture
(`KN_GATE_STAND_IN_READY`) and makes the Phase 5 users (C7). No runner code names a phase: scripts test `KN_PHASE >= n`.
Phase 6's is `acceptance/gate/p6.yaml` (spec p6/11), the first list with **gate groups** and the
first that is not cumulative: the Phase 6 slices' cases only, each entry selecting its slices by
their `@p6-NN` tags. `groups:` maps a name to its slices, the groups it `needs` and why; every entry
names its `group`, and `notGated:` lists the slices with no group yet (p6/12), whose cases are
recorded and never gated. Its groups: `alerting`, `sandboxes`, `files`, `support` (needs `files`),
`api-calls`, and, joined by spec p6/11 C9 once built, `campaigns` (p6/08, with the kit against
kn-campaigns' twin) and `bulk-jobs` (p6/09, `acceptance/automation`). `verdict.mjs validate` refuses a slice in two groups, a `needs` cycle or an
entry with no group; `counts` refuses a selected case of another group's slice or of a slice in no
group. Each group has a hash (its entries without their `timeout`, the exclusions that pertain to
them, the list's phase and env), a verdict per run (`groups:` in `verdict.json`: it passes when its
entries and those of its needs pass) and its own report: `scripts/gate.sh merge` writes one
`p6-<group>-gate.json` per group the runs ran, each paired by that group's hash, so a change to one
group, a new group or new `timeouts` leaves every other group's evidence valid. `KN_GATE_GROUPS`
(`gate.yml`'s `groups` input, comma-separated) runs only those groups and their needs; it is refused
below phase 6 and on a list without groups. A group exits once it passed twice in a row on both
topologies on a platform whose Phase 5 gate passed: `reports/p5-gate.json` with the same
`platform.commit` and every Phase 5 image's digest (`distribution.py platform-hash`, `parity.py
--exit-groups`; Craig, 2026-11-23, spec p6/11 Q1). Runs are counted per dispatch: up to three
diagnostics, then the pair; a group that fails in the pair gets one re-pair of itself alone (Q2).
At phase 6 the gate stacks add `compose/overlays/p6.gate.yaml` / `compose/overlays/split.p6.gate.yaml` (kn-alerting,
kn-alerting-previous, kn-support and kn-campaigns by digest, `stacks.md`), `fixtures.sh` also waits for their
`/livez`, and the runner gets `kn-tenant-modules`' variables (`env.sh`, `acceptance/gate/README.md`).
Phase 6’s formal gate passed on 2027-01-02: all eleven groups have two passing sealed runs on each topology.
[Parity](../../reports/p6-parity.md) binds all 47 rows to the matching Phase 5 platform evidence
(`reports/p5-gate-9c8f796f2d9b.json`). The original formal run certified ten groups; the corrected
Public Media and Files run certified the remaining group and its dependency.

Phase 8's is `acceptance/gate/p8.yaml`, grouped as p6.yaml is, by kn-mcp's jobs: `mcp-views` (p8/08,
p8/10, p8/11, p8/17, p8/37), `mcp-transport` (p8/12), `mcp-operations` (p8/05 and p8/09's kn-mcp
cases), `mcp-admin` (p8/06) and `mcp-oauth` (p8/07), all `acceptance/platform-modules` cases except
`mcp-oauth`'s second entry, `acceptance/auth`'s `mcp-oauth.spec.ts`. `distribution.yaml` is past
Phase 8, so the list can be dispatched (`phase: 8`); it has not passed a run yet (no
`reports/p8-*-gate.json`), and a run tests the pinned `platform.commit`, not this checkout's
services: pin a commit that holds the fixes the cases need first (`acceptance/gate/README.md` →
The Phase 8 list). From phase 8 `gate.sh` reads the client document host's files (`KN_GATE_CLIENT_DOCS_*`:
its nginx.conf, its test-only leaf and key, the URL clients' documents) for
`compose/overlays/p8.gate.yaml`, by content.
Phase 11's is `acceptance/gate/p11.yaml` (spec p11/01): one ungrouped list with `wholePhase: true`,
the reports' `@p11-` cases of `acceptance/api`, `automation`, `org-tree`, `platform-modules` and `ui-runtime`. Until the platform
reaches Phase 11 `acceptance.yml` only validates and counts it.
Phase 9's is `acceptance/gate/p9.yaml` (spec p9/14): one ungrouped list with `wholePhase: true`, so
`verdict.mjs counts` lists every suite folder of `acceptance/` for `@p9-` and refuses a case no
entry selects or two entries select; every exclusion states its `status` (`proposed` until Craig
approves it, then `accepted` with its `approved` date). Its nine entries are `acceptance/org-tree`
by slice family, fixture `kn-org-tree` (`env.sh`: tenant A's admin, member, tenant B, the platform
admin, the gate token client for every sign-in, Keycloak, the DNS stand-in, the edge's TLS listener,
Pebble's issuing root, the module fixture's origin and `KN_BILLING_URL`), run budget 360 minutes.
From phase 9 the gate stacks add `compose/overlays/p9.test.yaml` / `split.p9.test.yaml` (Pebble,
the DNS stand-in, the edge's TLS listener behind `edge-tls-front`) and `p9.gate.yaml` /
`split.p9.gate.yaml` (no port; Pebble's CA by content, `KN_GATE_PEBBLE_CA`, which `gate.sh`
reads from `compose/pebble/pebble-minica-root.test-only.pem`), after phase 8's `p8.gate.yaml`,
which runs `client-docs` with its files by content (`stacks.md`). `fixtures.sh` waits for Pebble and the stand-in, then
(step 13) points the `domains.*` settings at them and lifts tenant A's domain quotas and its
`quota.max-org-nodes` / `quota.max-tree-depth` through the platform API. The exit needs a Phase 5
pass on the same phase-5 platform hash (`parity.py`; a pass kept as
`reports/p5-gate-<hash12>.json`, C18), and `reports/org-tree-isolation.md` is generated from the
pair's evidence by `inventory/gen/isolation.py` (`inventory/README.md`). The list cannot run as a
gate until `distribution.yaml` pins phase 9 (`distribution.md` → `pin --phase 9`); until then
`acceptance.yml` validates and counts it.
`gate.yml`'s `plan` job takes the manual `phase` (any phase whose list is committed) or, on a push
that changes `distribution.yaml`, the phase `distribution.py get phase` reports, with a tracked
`distribution.yaml` inside the checkout; it outputs the run budget (the list's `timeouts.run`,
minutes; required in a gate list), the runs per topology (`runs`: a dispatch's input, default 2;
a push runs 1, a diagnostic, spec p5/23 Q1), the job budget `runs × run + 45` and the output path (`out/`,
`out/p<n>/` from phase 2). `acceptance.yml` validates and counts every committed
`acceptance/gate/p*.yaml` at its own phase. Workflow artifacts/output paths follow the phase,
including reuse of topology pairs across attempts. A missing complete phase list fails before
credentials, image pulls or stack work.

Parity reporting accepts `inventory/gen/parity.py --phase n`: frozen inputs/output use that
phase's filenames, rows and visible spec changes accumulate through n, and later-phase mappings
must identify the exact kn-dev tests commit. The default Phase 1 report remains byte-stable.
The parity workflow checks every committed phase report/gate and rejects an orphan report.
Phase 2's gate passed on 2026-11-11 (run 42879191033): `reports/p2-gate.json`, `p2-parity.md`.
Phases 3 and 4 were closed by Craig’s decisions on 2026-11-12 and 2026-11-15. Phase 5’s
[formal gate](https://github.com/kelta-io/kn-dev/actions/runs/52630593919) passed on 2026-12-30,
with 3,207/3,207 all-in-one and 3,309/3,309 split cases in each of two fresh runs.
It is the first passing paired proof of Phases 3 and 4. `reports/p5-gate.json`, the frozen
acceptance mapping and `reports/p5-parity.md` record the exit; 169 rows are green per topology.
The Phase 5 platform hash is `1fbf89f94b4c1f2dc880047a96a59e222db8ff26d1e574b1b61c307f0eee192d`.
Subsequent formal gates must match their release to passing Phase 5 evidence.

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
  remove the project's leftover stack (`kn-gate-<topology>`, with the profiles a gate run starts,
  `oidf`, `conformance` and `kit`, so a conformance twin goes too, as at teardown; not `'*'`: a
  profile's service of a later phase can refuse the whole project), `meta.json`, `up --no-build
  --wait` of the gate stack, the running digests against the pins (`images.json`; a mismatch
  fails before the fixtures), then one runner container on the stack's network: the stack files
  copied in (`docker cp`), `loopback.mjs` to the edge, `fixtures.sh`, every step of `verdict.mjs
  plan` through `env.sh` (each Playwright suite listed first, then `resolve`, then run with its
  arguments, `--retries=0` among them; each probe's `.out`/`.err`/`.rc`; before each step the
  host pulls back any pinned image that left the node's shared daemon, since the runner
  container has no registry login), `verdict`, the
  containers' logs, `scan-secrets.sh` (a hit fails the run and drops the file; when the fixtures
  failed before writing their file it searches for what they registered, `$SECRETS.minted`, so
  the failure's log leaves), the copy out,
  and `down -v` whatever happened. Every command runs under `timeout -k 30` with the list's
  `timeouts:` or the suite's own. The secret scan takes the optional `scan` (`p5.yaml`: 900 s),
  else `verdict`. A set `KN_SLICES` refuses to run.
- **Reports**: each suite's Playwright JSON report and its `line` output, not the HTML report:
  the HTML report and traces are compressed, so the secret scan could not see a token in them.
- **Evidence binding** (p2/39): merged topology pairs share a phase, distribution hash, exact
  tests commit and gate-list hash. Each topology's consecutive runs also resolve identical case
  selections. Conflicting copies of a run verdict are rejected rather than allowing artifact
  order to overwrite a failure. The merge CLI also requires the requested list's phase/hash;
  historical evidence can be inspected with its matching historical list. Identical duplicate
  verdicts remain readable.
- **Locally**: `KN_GATE_LOCAL_IMAGES=1` keeps the `KN_*_IMAGE` you set (images built locally,
  since no local token reads GHCR), skips the pull and the digest comparison and records each
  image's local id; `KN_GATE_PROJECT_PREFIX`, `KN_GATE_OUT` and `KN_GATE_DISTRIBUTION` move the
  rest. Such a run is evidence, never a
  gate pass. Its run id is `local-<time>`; `pair` gives both runs one (`KN_GATE_LOCAL_RUN_ID`), so
  `merge` reads them as one job. Python is the one `distribution.py` needs (`KN_GATE_PYTHON`).
  Two knobs, off CI only, make a list workable one suite at a time: `KN_GATE_SUITES=<id>,<id>`
  keeps only those suites in the plan (the verdict then fails on the rest, so the run is never a
  pass), and `KN_GATE_KEEP=1` leaves the stack and the runner container up after the run, so a
  case can be rerun or probed by hand (`docker exec <project>-runner …`); the next run of the same
  project removes them. On Docker Desktop, run `gate.sh` from a Linux container with the Docker
  socket mounted and the checkout at its own path.
- **`gate.yml`**: `workflow_dispatch` and pushes to `main` that change `distribution.yaml` (D10);
  `concurrency: kn-gate`. `plan` (above), then one matrix job per topology in sequence
  (`max-parallel: 1`, `runs × run + 45` minutes:
  preflight, prepare, run 1 and, when `runs` is 2, run 2, each run `timeouts.run`), each uploading
  `p<n>-gate-<run id>-<attempt>-<topology>`; then `report` merges every verdict of
  the workflow run, earlier attempts included (D7: `download-artifact` with `run-id` and the job
  token, `actions: read`, lists every attempt's artifacts; without a token only the current
  attempt's), and uploads `p<n>-gate-<run id>-<attempt>` (90 days); it fails unless the gate passed.
  On a grouped list `report` merges once per group and uploads every `p<n>-<group>-gate.json`.
  Secrets: `KN_BILLING_DEPLOY_KEY`, `KN_ALERTING_DEPLOY_KEY`, `KN_SUPPORT_DEPLOY_KEY`,
  `KN_CAMPAIGNS_DEPLOY_KEY` and `KN_SDK_RUST_DEPLOY_KEY`, the read-only deploy keys of kn-billing,
  kn-alerting, kn-support, kn-campaigns and the kn-sdk-rust mirror that `distribution.py check` reads
  ([`distribution.md`](distribution.md)); the job's token pulls the GHCR images (`packages: read`);
  `report` needs none. The topology jobs run on `kelta-large` by default (the dispatch input
  `runner`).
- **The installed-package probe's Node SDK** (spec ops/monorepo D9): from phase 2, when the list
  has the `kn-sdk-node` probe, each run builds and packs `@kn/sdk`'s Node package from this
  checkout (`scripts/node_sdk_bundle.py`), after proving the SDK's inputs did not change since
  `platform.commit`. The runner revalidates the bundle and installs it with no GitHub access
  (`scripts/node_sdk_probe.py`).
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

### Phase 5 split-only native fixture reuse

When a completed official Phase 5 dispatch has a green all-in-one pair and a failed
split job, the reviewed R4a binding can retain the all-in-one pair for a canonical
MCP or Observability split-only fixture correction. Keep the target test commit
limited to the two eligible fixture input files and keep it reachable. Merge the
reviewed verifier changes separately. Dispatch the current reviewed workflow on
`main`, passing the target tests commit explicitly:

```sh
gh workflow run gate.yml --ref main -f phase=5 -f runs=2 \
  -f reuse_all_in_one='RUN_ID/ATTEMPT' -f tests_commit='TARGET_SHA' \
  -f runner='RUNNER_LABEL'
```

The plan rejects any other changed source, differing distribution or gate list, or
unqualified prior job. It schedules one split topology with both fresh formal runs.
The report downloads the two official artifacts, retains their original verdicts,
and adds the Git-checked `splitFixtureReuse` proof. Inventory parity rechecks this
proof from the retained commits. See [p5/23 R4a and C14a](../../specs/p5/23-gate-run.md).
