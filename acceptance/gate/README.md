# acceptance/gate/ — the phase gate's list, fixtures, verdict and runner image

The Phase 1 gate (spec [`p1/12-gate-run.md`](../../specs/p1/12-gate-run.md)) runs every Phase 1
suite of [`acceptance/`](../) on both topologies, twice in a row each, and passes only when every
gate case passes on its first and only attempt. The workflow and the stacks are kn-dev's
(`.github/workflows/gate.yml`, `scripts/gate.sh`, the compose files); this folder holds what
changes with the tests, and the gate runs the suites of the same kn-dev commit (spec
[`ops/acceptance-in-kn-dev.md`](../../specs/ops/acceptance-in-kn-dev.md)):

| File | What |
|---|---|
| [`p1.yaml`](p1.yaml), [`p2.yaml`](p2.yaml), [`p3.yaml`](p3.yaml), [`p4.yaml`](p4.yaml), [`p5.yaml`](p5.yaml) | each phase's gate list: the suites in run order, the probe scripts with their `PASS` counts, the exclusions with their reasons, the step timeouts and the run budget (`timeouts.run`, minutes). Later-phase cases need no entry (→ Later-phase cases) |
| [`schema/gate-list.schema.json`](schema/gate-list.schema.json) | the list's JSON Schema |
| [`schema/gate-result.schema.json`](schema/gate-result.schema.json) | `gate.json`'s JSON Schema; `#/$defs/run` is one run's `verdict.json`, `#/$defs/meta` the `meta.json` gate.sh writes, `#/$defs/image` an `images.json` entry |
| [`verdict.mjs`](verdict.mjs) | validates the list, prints a topology's plan, resolves a run's gate cases, judges a run, merges the verdicts into `gate.json` |
| [`loopback.mjs`](loopback.mjs) | the runner container's TCP pipe from `127.0.0.1:8080` to the stack's edge (spec D9) |
| [`fixtures.sh`](fixtures.sh) | makes one run's accounts, clients and settings on the fresh stack and writes them to a `0600` env file on a tmpfs (R24) |
| [`env.sh`](env.sh) | runs a suite step with its variables: the fixtures mapped to what the suite's README names, and fresh access tokens |
| [`scan-secrets.sh`](scan-secrets.sh) | searches a run's output for the run's passwords and tokens before anything is uploaded (R24) |
| [`Dockerfile`](Dockerfile) | the runner image: the pinned Playwright image (by digest), every gate suite's `node_modules`, psql, jq, the Docker CLI and its Compose plugin |
| `lib/`, `test/` | the verdict's modules and the `node --test` tests, with fixture result files in `test/fixtures/` and stand-ins for the stack's scripts (`stub-platform/`, `stub-bin/`) |

Nothing here needs a stack. `npm ci && npm test` runs the tests; `node verdict.mjs validate`
checks `p1.yaml`; `node verdict.mjs counts` checks its case counts against the suites (→ The gate
list). kn-dev's `acceptance` workflow runs all three on every pull request that changes
`acceptance/`, under the required check `acceptance / Quality Gate`, and `scripts/gate.sh
preflight` runs the first two before a gate.

## The gate list

[`p1.yaml`](p1.yaml) is data next to the tests it names, so a PR that adds, removes or renames a
test of a gate suite fixes the list in the same commit:

- **Suites**, in run order. A Playwright suite names its folder, its `--grep` or `--grep-invert`
  (a pass of its own, below), its env, its timeout, and `cases`: how many
  tests `playwright test --list` names for it, setup tests and excluded cases included. A probe
  suite names its scripts and the number of `PASS` lines each prints when every case passes. A
  suite with `topologies` runs only there, and an exclusion says why for the others.
- **Exclusions** (`exclude:`): a case id pattern (`<dir>/<file> › <title path>`, where `*`
  matches any text), its reason, and optionally its topologies. An excluded case may still run;
  its outcome is recorded and does not count. A case of a later phase's slice needs none (→
  Later-phase cases). Every other exclusion needs Craig's OK (spec Q1): one with
  `status: proposed` waits for it, and the gate cannot pass while a run's list holds one.
- **Passes of their own.** A case that needs the stack in another state runs in its own entry
  of the same folder: `grep` selects it there and `grepInvert` drops it from the main entry, so
  each case is listed once. `kn-identity-direct-login-off` runs acceptance/identity's `@direct-login-off`
  case (`off answers 404`) with direct login off: the gate stacks have it on, and `env.sh` turns
  the platform setting off around that pass and back on.
- **`env`**: `KN_PHASE=1` for every suite; the schema refuses `KN_SLICES` anywhere (R8).
- **Timeouts** in seconds, per step; a Playwright suite's own is on its entry.

### The case counts

`cases` is kept in the list, not taken from the run: it is what freezes a suite's case set
against the commit. A run's `--list` alone cannot tell a suite that lost cases (a describe
wrapped in a condition, a file that stopped matching, a grep that drifted) from one that never
had them; the committed count can, at both of a pair's runs.

So the count is checked twice. On every pull request, `node verdict.mjs counts` runs
`npx playwright test --list --reporter=json` in each Playwright entry's folder with the gate's
environment (the list's `env` and the entry's, `KN_SLICES` and `PLAYWRIGHT_JSON_OUTPUT_NAME`
unset) and the entry's `--grep` or `--grep-invert`, and exits `1` unless every listed count
equals `cases`. It prints a table (listed, the list's count, later-phase cases, gate cases per
topology) and, for each entry that differs, `` counts: set `cases: <n>` on <id> in <list> ``. It needs
each suite installed (`npm ci` in its folder); a suite whose files do not load is an input error
(`2`). At run time, `resolve` compares the run's own `list.json` with `cases` again.

```bash
(cd acceptance/gate && npm ci) && for s in api edge identity platform ui; do (cd acceptance/$s && npm ci); done
node acceptance/gate/verdict.mjs counts
```

Two PRs that add cases to one suite both change its `cases` line, so the second conflicts and
recounts after its rebase. Probe counts (`PASS` lines) need a stack and are not checked here.

## Later-phase cases

A case tagged for a later phase's slice is out of an earlier phase's gate **by rule** (Craig,
2026-11-02): it needs no entry in the list and no one's OK.

### Declaring a case's slice: the one way

A test written for a slice of Phase 2 or later declares its slice with `forSlice`, from its suite's
`support/slices.ts`, as the details of its `test.describe` (every top-level describe of the file)
or of a single `test`:

```ts
import { forSlice } from '../support/slices';

test.describe('P2.05 field types', forSlice('p2/05'), () => { … });
test('map settings are client settings', forSlice('p2/05'), async ({ request }) => { … });
```

- **Slice ids.** `forSlice` and `KN_SLICES` take `p<phase>/<nn>` (`p2/05`, `p2/09a`, the form
  specs use) or `p<phase>-<nn>`; both normalize to one id. The **tag** is always
  `@p<phase>-<nn>` (`@p2-05`, `@p2-09a`): Playwright tags are words, and the verdict reads only
  this form (`SLICE_TAG` in `lib/list.mjs`). Never write the tag by hand.
- **What it does.** It tags the cases and, while the stack under test has not built the slice,
  skips them at list time with "runs when p2/05 lands (KN_PHASE=…, KN_SLICES=…)". Built means a
  slice of an earlier phase than `KN_PHASE`, one of `KN_PHASE` when `KN_SLICES` is unset (a gate
  run) or lists it, or any slice `KN_SLICES` lists. The tag and the skip come from one call and one
  slice id, so a case cannot be gated one way and tagged another.
- **Always defined.** Define the cases at every phase and let `forSlice` skip them; never wrap a
  describe in `if (KN_PHASE >= 2)`, which hides the cases from an earlier gate's count and tag.
  Add the new cases to the suite's `cases:` count in the gate list (`verdict.mjs counts` prints
  it); they need no exclusion.
- **No other check.** Nothing else reads `KN_SLICES` for a slice of Phase 2 or later or compares
  such an id; a helper that needs the answer calls `sliceBuilt('p2/05')` from the same file. A case that also needs an optional
  fixture keeps that skip apart (a runtime `test.skip` with the variable's name).
- **The files.** The one source is `acceptance/support/slices.ts`; every suite's
  `support/slices.ts` is the same two-line re-export of it, and a new suite copies that.
  `test/slices.test.mjs` checks the re-exports and that no other file names a slice of Phase 2 or
  later.
- **Phase 1's ids** (`requireSlices('07')`, `slicesBuilt('08')`) predate this: they gate Phase 1
  cases on a stack that has not built all of Phase 1 and are all built at its gate. They are not
  tags; a new test does not use them for a later slice.

### At the gate

At a gate of phase N (the list's `phase`):

- **`resolve`** reads each listed case's tags. A case whose latest slice tag is of a phase after N
  is a later-phase case: `gate: false` and `later: { phase, slices }` in `cases.json`, whether or
  not an exclusion also matches it (the rule comes first). A tag that starts like one (`p` and a
  digit) but is not a slice tag is a problem. A gate case that skips at list time with a reason
  naming a slice is told to take `forSlice`.
- **`verdict`** records a later-phase case's outcome and counts it apart: `counts.later` and each
  suite's `later`, beside `excluded` (the list's exclusions only). A later-phase case must skip; one
  that ran (passed or failed) fails the run, because its tag and its skip disagree.
- **`merge`** is unchanged: later-phase cases are not exclusions, so none waits for approval.

A case tagged for the gate's own phase or an earlier one stays a gate case: a phase's gate runs its
slices' cases. Probe scripts carry no tags yet: a probe's later-phase case still needs an
exclusion until the probe format has a tag.

## The run directory

`gate.sh` and `verdict.mjs` share one directory per run, `out/<topology>/run-<n>/`:

| Path | Written by | When |
|---|---|---|
| `meta.json` | gate.sh | first: topology, run number, the distribution's name and sha256, the kn-dev commit, the workflow run and attempt, the start time (`#/$defs/meta`) |
| `up.log`; `stack.log` | gate.sh | `up --no-build --wait`'s output; the stack's logs when `up` fails |
| `images.json` | gate.sh | after `up`: each running container's service, image and digest (`docker inspect`), once they match `distribution.yaml` (R12) |
| `runner.log` | gate.sh | the runner container's log, when its loopback does not start |
| `fixtures.out`, `fixtures.log` | gate.sh | `fixtures.sh`'s stdout (empty) and its steps on stderr |
| `<suite>/list.json`, `<suite>/list.err` | gate.sh | `playwright test --list --reporter=json` with the plan's arguments, before the suites run |
| `cases.json` | `verdict.mjs resolve` | before the suites run (R4): every listed case, gate, later-phase or excluded, and the problems found already |
| `<suite>/results.json`, `<suite>/run.log` | gate.sh | the suite's Playwright JSON report (`PLAYWRIGHT_JSON_OUTPUT_NAME`) and its `line` reporter output (`--reporter=<redact-reporter.mjs>,json,line`), with the plan's arguments, `--retries=0` among them. `redact-reporter.mjs` runs first and replaces credential header values and bearer values in every error: a failed request's call log lists its headers, `authorization` among them, and the secret scan would drop both files. HTML reports and traces are not copied into the retained run directory. |
| `<suite>/<script>.out`, `.err`, `.rc` | gate.sh | a probe's stdout, its stderr and its exit code |
| `verdict.json`, `summary.md` | `verdict.mjs verdict` | after the last suite: the run's verdict and its Markdown summary (failed cases first) |
| `logs/<container>.log` | gate.sh | after the verdict: every container of the stack's project, with timestamps |
| `secret-scan.txt` | gate.sh | `scan-secrets.sh`'s output; a file with a hit is dropped before the copy out, and the run fails |
| `failed-case-locations.json` | `failure-locations.mjs` | only when the scan could not run, so nothing else leaves the runner: each failed gate case's suite, file, declared line and outcome, closed facts with no title, error or log text; gate.sh also prints them to the job log |

gate.sh copies the directory out of the runner container after the secret scan. `gate.yml` uploads each
topology's run directories as the artifact `p1-gate-<run id>-<attempt>-<topology>`; its `report` job
merges every attempt's verdicts into `gate.json` and uploads `p1-gate-<run id>-<attempt>` (90 days).

## verdict.mjs

```bash
node acceptance/gate/verdict.mjs validate [--list <file>]
node acceptance/gate/verdict.mjs counts [--list <file>]
node acceptance/gate/verdict.mjs plan --topology <all-in-one|split> [--list <file>]
node acceptance/gate/verdict.mjs resolve --run-dir <dir> [--list <file>]
node acceptance/gate/verdict.mjs verdict --run-dir <dir> [--list <file>]
node acceptance/gate/verdict.mjs merge --out <gate.json> [--list <file>] <verdict.json|gate.json>…
```

`--list` defaults to `p1.yaml`; `--root` names the kn-dev checkout (default: this folder's
`../..`); case ids are relative to it (`acceptance/<suite>/…`). Exit codes: `0` valid or passed; `1` the run or the gate did not pass, or a count differs; `2` an unusable
input (a bad list, a missing or malformed file) or bad usage; `3` an internal error. Every output
file is written before the exit.

- **`plan`** prints the topology's steps as JSON, in run order: `id`, `kind` (`playwright` or
  `probes`), `dir`, the merged `env`; for Playwright the `args` (`--retries=0`, and `--grep=…`),
  the expected `cases` and the `timeout`; for probes each `script` with its `pass` count and
  `timeout`. gate.sh reads it with jq, so it never parses YAML.
- **`resolve`** reads `meta.json` and each Playwright suite's `list.json`, takes out the
  later-phase cases by their tags (→ Later-phase cases), applies the exclusions of the run's
  topology and writes `cases.json`. A listed count other than the list's `cases`, a gate case that
  skips or expects to fail at list time, or a malformed slice tag is recorded as a problem; the
  verdict fails the run on it after every suite ran.
- **`verdict`** judges the run. A gate case passes only with one attempt that passed as expected.
  These fail the run: `skipped` (at list or run time), `failed`, `timedOut`, `interrupted`,
  `expected-failure`, `flaky`, `retried`, `not-run`, `missing` (resolved, absent from the
  results) and `unresolved` (in the results, not resolved). So do a project that ran with
  retries, a report-level error, a missing `results.json` or `images.json`, a probe `FAIL` or
  `SKIP` line on a gate case, a `PASS` count other than the list's, a probe's non-zero exit, and a
  later-phase case that ran. Later-phase and excluded cases are counted apart (`counts.later`,
  `counts.excluded`).
  Lines a probe prints besides `PASS`, `FAIL` and `SKIP` lines are ignored.
- **`merge`** groups the verdicts by topology, workflow run and attempt (a job). A job passes
  with runs 1 and 2 both passed on one `distribution.yaml` sha256 and one tests commit: the kn-dev commit (`knAcceptance` in
  the Phase 1 record, whose suites were in kn-acceptance).
  The gate passes when every topology of the list has a passing job on the same sha256 and
  commit, possibly from different attempts (D7), and none of those runs' exclusions is
  `proposed`. It takes earlier `gate.json` files too, so a topology passed in an earlier attempt
  counts; runs are deduplicated. `gate.json` keeps every run verdict (R20).
  Off CI, `meta.json`'s run id is `local-<time>`; `gate.sh pair` gives both runs of a
  pair one `KN_GATE_LOCAL_RUN_ID`, so they merge as one job. A local run is evidence, never a gate
  pass: its images are local builds, not the pinned digests. `KN_GATE_SUITES` (a subset of the
  list) and `KN_GATE_KEEP=1` (the stack stays up) are for such runs only
  ([`.claude/docs/gate.md`](../../.claude/docs/gate.md) → Locally).

## Fixtures (`fixtures.sh`, `env.sh`)

gate.sh runs `fixtures.sh` once per run in the runner container, after the image digests match
and before the first suite; then it runs every suite step through `env.sh`, the `--list` step
included, so the list sees what the run sees.

```bash
KN_GATE_TOPOLOGY=split KN_GATE_COMPOSE="docker compose -p kn-gate-split -f …" \
KN_GATE_SECRETS=/run/gate/fixtures.env KN_GATE_STACK_ORIGIN=scripts/stack-origin.sh \
KN_GATE_PG_PASSWORD=<the stack's dev value> acceptance/gate/fixtures.sh

KN_GATE_SECRETS=/run/gate/fixtures.env acceptance/gate/env.sh kn-api -- npx playwright test --retries=0 …
KN_GATE_SECRETS=/run/gate/fixtures.env acceptance/gate/env.sh kn-probes reconcile.sh -- ./reconcile.sh
```

`fixtures.sh` makes, in order (each step needs the ones before it):

| Fixture | How | For |
|---|---|---|
| the platform admin, with a password | `../platform/identity-first-access.sh` | `PLATFORM_*`, the platform writes below |
| the stack origin in the SPA client and `identity.cors.allowed-origins` | `scripts/stack-origin.sh` (`KN_GATE_STACK_ORIGIN`) | `acceptance/ui`, the browser cases of `acceptance/identity` |
| tenants `gate-a` and `gate-b`, whose admins are tenant admins only | `identity-first-access.sh` with `TENANT_SLUG` | tenant A is every suite's tenant; B the cross-tenant cases |
| direct login on, one edge CORS origin (`https://cors.example.test`) | platform values of `identity.direct-login.enabled` and `edge.cors.allowed-origin-patterns` | `acceptance/api`, `acceptance/identity`, `acceptance/edge` |
| clients `kn-gate-tokens` (the CLI client with 2 h access tokens), `kn-gate-expiring` (60 s), `kn-gate-cli` (the CLI client as seeded) and `kn-gate-confidential`; each copy of the CLI client sets `refreshTokens: false` (spec p5/19 C12) | one platform write of `identity.clients`; the platform admin's sign-in with `kelta-cli` then revokes its grant | the suites' tokens; `EXPIRED_TOKEN`; the identity suite's `OIDC_CLIENT_ID`; `identity-bootstrap.sh`'s client-secret cases |
| an expired access token of tenant A's admin | a sign-in with `kn-gate-expiring` | `acceptance/edge` |
| the body-refresh client `kn-gate-refresh` | `../platform/identity-refresh-client.sh` | `acceptance/identity` |
| tenant A's admin's username `gate-a-admin`; a member (Standard User), a user without `API_ACCESS` (Minimum Access) and a second admin, each with a password set through a claim link | core's users API and claim links | `acceptance/api`, `edge`, `identity`, `platform`, `ui` |
| the forced-change accounts | `../platform/identity-sessions.sh` with `FORCED_PASSWORD` | `acceptance/identity` password change |
| from `KN_PHASE=9`: custom domains pointed at the stand-ins, and tenant A's room (step 13) | after waiting for `https://pebble:14000/dir` and `http://dns-stand-in:8055/` (`KN_GATE_DOMAINS_READY`): platform values `domains.dns.resolvers` (`["10.254.53.53:8053"]`), `domains.acme.directory-url`, `domains.acme.terms-of-service-agreed`, `domains.takeover.confirm-seconds` (5), `pebble:14000` in `net.egress.allowed-hosts`; tenant A's own values of the four domain quotas (`null`), `quota.max-org-nodes` (1000) and `quota.max-tree-depth` (8), through `/api/admin/tenants/{id}/setting-values` | `acceptance/org-tree` (spec p9/14 C4) |

Every password is random (16 bytes of `/dev/urandom`). The file is written once, at the end, mode `0600`, as
`GATE_<NAME>=<value>` lines; `fixtures.sh` refuses a directory that is not a tmpfs and a file
that already exists. It prints its steps on stderr and nothing on stdout; passwords and tokens
reach curl on stdin or in header files in a private directory next to the file, removed on exit.
Inputs: `KN_GATE_TOPOLOGY`, `KN_GATE_COMPOSE` (the compose command as the runner container runs
it), `KN_GATE_SECRETS`, `KN_GATE_STACK_ORIGIN`, `KN_GATE_PG_PASSWORD`; optional
`KN_GATE_PG_HOST`, `_PORT`, `_DATABASE`, `_USER` (default `postgres`, `5432`, `kelta_next`,
`postgres`), `KN_GATE_NATS_URL` (`nats://nats:4222`), and `KN_GATE_ORIGIN` and
`KN_GATE_ISSUER_BASE` (default by topology, spec R14).

`env.sh <suite id> [<probe script>] -- <command>` reads the file (it must be `0600` and the
caller's), sets the variables the suite's README lists, unsets `KN_SLICES` (R8) and runs the
command. For `kn-identity-direct-login-off` it writes `identity.direct-login.enabled` false
as the platform admin, waits until tenant A's direct-login endpoint answers 404 ten times in a
row, runs the command, then writes it true and waits the same way; the exit code is the
command's. The list's own `env` (`KN_PHASE`, `E2E_STACK`, `CASES`) is gate.sh's to export. Every
access token is minted when the step starts, with `kn-gate-tokens`, so none expires during a
suite; `kn-edge` first waits until the expired token is two minutes past
expiry, printing one line on stderr. `kn-edge`'s `REVOCABLE_TOKEN` comes from a sign-in of its
own, since its case revokes that grant. Topology picks the services: the writer whose replica 1 the
fault cases kill (`kn` or `kn-core`), the migrate service (`kn-migrate` or `kn-core-migrate`),
kn-identity's service and its `/actuator/info`, and the services whose logs
`identity-bootstrap.sh` reads. `settings-propagation` gets each `kn` replica's own listener
(spec X1). `env.sh --known <suite id> [<script>]` exits 0 when the suite has a mapping;
`test/env.test.mjs` checks every suite and probe script of `p1.yaml`. Exit codes: the command's;
`2` for a usage error or an unknown suite; `1` when the file is missing or unsafe, or an account
cannot sign in.

`scan-secrets.sh <path>…` (R24) is the last step of a run, in the same container, before
anything leaves it: it searches every file under the paths for the fixtures file's passwords and
tokens and for every token `env.sh` minted (it appends them to `KN_GATE_SECRETS.minted`, `0600`).
`GATE_PG_PASSWORD` is not searched for: it is the stack's public dev value (`postgres`, also the
name of the database service, its image and its containers), not a secret of the run.
It prints `secret-scan: a secret is in <file>` for each hit, never the secret, and exits `1` on
a hit, `0` on none, `2` on a usage error or an incomplete scan. `scan-output.py` also inspects
ZIP and gzip contents by signature, including nested compressed members, without extracting
them. A hit reports the outer file only. This does not enable retaining additional reports.
Encrypted, corrupt or unreadable archives, output symlinks and secret-bearing output paths
fail closed: no output leaves the runner. Inspection is bounded to 128 MiB per file/member,
512 MiB total bytes read/expanded, 10,000 archive entries and four compression layers;
exceeding a bound fails the run rather than skipping content. Python 3 is installed in the
runner. Tests use actual deflated credential canaries, nested archives, corruption and limits.

UI setup sign-in, automatic page contexts and manual contexts also register dynamic OAuth
request codes/verifiers/refresh tokens/client secrets, JSON token responses and rotated
`kn_rt` cookies in the private inventory. The shared observer uses framework-independent structural interfaces;
it requires neither the types nor the runtime of another suite's Playwright installation. It drains in-flight captures at teardown
under a5s total bound. Failed/incomplete capture leaves a private `.minted.incomplete` or
pending `.capture-*` marker: the scanner exits2 before any hit report and releases no output.
The inventory is read with O_NOFOLLOW and verified0600/owned/single-link, bounded32MiB;
responses are decoded only up to64KiB, with64 pending reads, bounded object traversal and
4096 distinct values per context. Playwright owns transport buffering and has no portable
streaming response API; these bounds apply to collector decoding, not a claim of network-
buffer enforcement. Portable canaries exercise delayed responses, rotation, capture failure,
timeout, encoded credentials and private-inventory alias rejection. A portable coverage check prevents UI tests from bypassing the captured fixture or manual-context factory. This tooling does not establish deployed acceptance.


## The runner image

Built by `gate.sh prepare` from the kn-dev root (the context `Dockerfile.dockerignore` narrows
to `acceptance/`) and never pushed. Its tag is the first 12 characters of the git tree hash of
`acceptance/`, so a change to the suites builds a new image:

```bash
docker build -f acceptance/gate/Dockerfile --build-arg PLAYWRIGHT_IMAGE=<distribution.yaml gate.playwright> -t kn-gate-runner .
```

The default `PLAYWRIGHT_IMAGE` is `mcr.microsoft.com/playwright:v1.64.1-noble` by digest. Chromium
is the image's own: nothing downloads a browser and `playwright install` is never run (R22;
`test/dockerfile.test.mjs` checks this, the digest pins and that every suite pins the same
`@playwright/test`, which `distribution.py check` also compares with `gate.playwright`).

CI builds it too: `acceptance.yml`'s `gate runner image` job runs this build with the default
`PLAYWRIGHT_IMAGE` (`test/dockerfile.test.mjs` checks it is `gate.playwright`) on every change
under `acceptance/` and to the image's inputs outside it (`kn-identity/conformance/`, the
`scripts/` and `schemas/` files the Dockerfile copies; `monorepo/affects.toml`), so a broken build
fails its pull request, not a gate run.
`Dockerfile.dockerignore` keeps everything but `acceptance/`, and local `node_modules` and
reports, out of the build context.

In the runner container, `node acceptance/gate/loopback.mjs --target <edge>:8080` (`kn` all-in-one,
`kn-edge` split) forwards `127.0.0.1:8080` to the edge; `--add-host app.localhost:127.0.0.1
--add-host auth.app.localhost:127.0.0.1` gives Node's resolver the split origins. It prints
`loopback: listening on …` once it accepts connections.

## The Phase 1 result

The Phase 1 gate passed on 2026-11-02: kn-dev `gate.yml` workflow run
[41391314036](https://github.com/kelta-io/kn-dev/actions/runs/41391314036) (attempt 1), on kn-dev's
`distribution.yaml` named `phase-1` (sha256 `967ba029…`) and the suites at kn-acceptance `80171bb`,
then pinned as `gate.kn-acceptance`, before they moved here. It ran the `@contract` suites too,
which no longer exist (spec ops/acceptance-in-kn-dev). Each topology passed two runs in a row in one
job, with every running image at its pinned digest and a clean secret scan:

| Topology | Run 1 | Run 2 | Excluded (recorded, not counted) |
|---|---:|---:|---:|
| all-in-one | 655 of 655 | 655 of 655 | 31 |
| split | 656 of 656 | 656 of 656 | 32 |

The merged `gate.json` is `reports/p1-gate.json`, and the parity report generated from it is
[`reports/p1-parity.md`](../../reports/p1-parity.md)
(all 42 Phase 1 rows green on both topologies); the merge commit is tagged `phase-1`. The record of
every attempt is spec p1/12 §9 → Gate attempts.

## The Phase 2 result

The Phase 2 gate passed on 2026-11-11: kn-dev `gate.yml` workflow run
[42879191033](https://github.com/kelta-io/kn-dev/actions/runs/42879191033), with the list `p2.yaml`
and the suites at kn-dev `d50134c`, on the source candidate
`candidates/implemented-platform-cohort-p2-b13.yaml` (sha256 `b170731e…`). Every running image
matched its pinned digest, every run was sealed and the secret scans were clean. Split passed both
runs in attempt 1; all-in-one failed one case in attempt 1 and passed both runs when `gh run rerun
--failed` re-ran it at the same commit (attempt 2). The report job merged both attempts (D7):

| Topology | Attempt | Run 1 | Run 2 | Excluded (recorded, not counted) |
|---|---:|---:|---:|---:|
| all-in-one | 2 | 1662 of 1662 | 1662 of 1662 | 46 |
| split | 1 | 1663 of 1663 | 1663 of 1663 | 47 |

The merged `gate.json` is `reports/p2-gate.json`, and the parity report generated from it is
[`reports/p2-parity.md`](../../reports/p2-parity.md) (all 94 rows through Phase 2 green on both
topologies); the merge commit is tagged `phase-2`. The exit series of attempts is spec p2/39 → 9.
The gate result.

### Phase selection and the Phase 2 list (P2.39)

The manual `gate` workflow accepts `phase` (any phase whose `p<n>.yaml` is committed; the plan job
refuses another) and a tracked `distribution` path inside the checkout (default
`distribution.yaml`). A push that changes `distribution.yaml` runs the phase `distribution.py get
phase` reports (spec p3/16 C5). The gate phase may be at or below the distribution's phase, never
above it (spec ops/monorepo D7.7). The selected complete checked list must exist. [`p2.yaml`](p2.yaml) is Phase 2's cumulative
list: every Phase 1 suite again plus `metadata-contract`, `authz` (and its runtime pass),
`config`, `ui-runtime` and the installed Node probe, with `KN_PHASE=2`. Its Phase 2 fixtures:
tenant C (`gate-c`, empty: the config round trip's `EMPTY_*`), a PAT of tenant A's admin
(`PAT_TOKEN`), a `PORTAL` user on Standard User and the PAT tenant A's admin mints for it
(`PORTAL_TOKEN`, p2/25 R14, p2/33 R19), a limited author on the seeded Solution Manager profile
(`LIMITED_AUTHOR_TOKEN`, p2/41; its `admin-as-views` cases run in their own pass, `kn-ui-runtime-admin`), the member's and minimum user's profile ids (`MEMBER_PROFILE`, `OTHER_PROFILE`)
and the pinned `kn` image's binary copied into the runner (`KN_CONFIG_BIN`,
`KN_CONFIG_EXPORT_BIN`), which packs kn-dev's [`samples/tasks`](../../samples/README.md) for the
config suite's sample case (`KN_SAMPLE_BUNDLE`, spec p2/36 R26; it installs into tenant C, where
full-mode plans leave bundle-owned items alone), and for the platform suite's rate-limit cases (p2/18) the runner's
own stack address as the one trusted proxy and exempt network (`RATE_LIMIT_TEST_PROXY_CIDRS`,
`RATE_LIMIT_EXEMPT_TEST_CIDR`: the edge sees every forwarded connection from it) and tenant A's
issuer (`OIDC_ISSUER`). The Phase 1 cases Phase 2 supersedes were `status: proposed` exclusions
until Craig accepted them (#389). Selecting a phase does not create missing acceptance.
Artifacts use `p<n>-gate-*`, later-phase runs use `out/p<n>/`, and report downloads retain
that phase across attempts. Preflight uses the job's own token for registry reads and the
read-only deploy keys of kn-billing and the kn-sdk-rust mirror for `distribution.py check`.

### The Phase 3 list and budgets (P3.16)

[`p3.yaml`](p3.yaml) is Phase 3's cumulative list (spec p3/16 C1): every entry of `p2.yaml` in its
order, counted at `KN_PHASE=3`, then `kn-automation` (`acceptance/automation`, every case). Its
exclusions are `p2.yaml`'s without the "other kept streams" case, which runs once Phase 3's streams
are built. A fix to `p2.yaml` is carried into `p3.yaml`. `kn-automation`'s variables (`env.sh`):
tenant A's admin, member, tenant B and the platform admin; the shell sign-in `UI_*` with
`UI_SECURE_ORIGINS=1`; the git tenant's `GIT_TENANT_BASE_URL`, `GIT_TENANT_TOKEN` and
`GIT_TENANT_PAT`; `GITHUB_STAND_IN_URL=http://github-stand-in:8080` and `MAILPIT_URL` from
`gate.sh`; and `probe_common`. The runner image installs every suite a committed list names.

Budgets are list data (spec p3/16 C6, D4): `timeouts.run` is the minutes one run may take, every
step included. `gate.yml`'s `plan` job reads the selected list and gives each Run step `run`
minutes and the topology job `runs × run + 45` (preflight and prepare; `runs` is a dispatch's input,
default 2, and 1 on a push: a push to `distribution.yaml` is one diagnostic run per topology, spec
p5/23 Q1, and its `report` fails, since a passing gate needs two runs each). `verdict.mjs validate`
requires `run` in a gate list; a milestone's selection leaves it out. `p1.yaml` and `p2.yaml` keep
the earlier fixed 270; `p3.yaml` keeps 270 and `kn-automation`'s `timeout` 3600: every
measured Phase 3 run fit them (→ spec p3/16 §9, Budgets).

### The Phase 4 list (P4.15)

[`p4.yaml`](p4.yaml) is Phase 4's cumulative list (spec p4/15 C1): every entry of `p3.yaml` in its
order, counted at `KN_PHASE=4`, then `kn-modules` (`acceptance/modules`, every case) and
`kn-conformance` (`acceptance/modules/conformance.sh`, the kit against each module target, C7). Phase 3 closed
without a passing gate run, so this list is the first passing proof of its cases too. A slice that
adds or removes a Phase 4 case moves `kn-modules`' count in its own PR. `kn-modules`' variables
(`env.sh`): tenant A's admin (no platform-admin grant), member, tenant B and the platform admin;
`OIDC_ISSUER` and `CORS_ORIGIN`; the shell sign-ins `UI_*`, `UI_MEMBER_*` and `UI_PLATFORM_*` with
`UI_SECURE_ORIGINS=1`; `MODULE_FIXTURE_ORIGIN=https://module-fixture:8443`;
`CONFORMANCE_STUB_URL=http://kn-module-stub:8080`; `KN_BILLING_URL=http://kn-billing:8080`;
`PORTAL_TOKEN`; `RETIRED_MODULE_VERSION_ID` (fixtures step 12); and `probe_common`. `kn-conformance`'s: `COMPOSE` (the gate's, through which it runs
the kit) and `REGISTER_SECRET`, no fixture user; its count is the sum of the targets' expected
passes (`acceptance/modules/conformance/*.json`). `kn-conformance-notify` (split only,
`conformance-notify.sh`, C6) adds `TENANT_SLUG`, `MODULE_ISSUER` (`$ORIGIN/api/modules`) and
`probe_common`'s database values, to copy tenant A's row into kn-notify's replica. From phase 4 `gate.sh`
starts the runner container with `--network-alias module-fixture`, so core fetches from the
fixture the suite's worker runs. It also hands
`compose/test-ca-bundle.test-only.pem` to compose and the runner as `KN_GATE_TEST_CA_BUNDLE`, which
the Phase 4 gate overlays read. The gate stacks run the module services by digest, and
`fixtures.sh` with `KN_PHASE=4` first waits for their `/readyz` (`KN_GATE_MODULE_READY`, default
`kn-module-stub` and `kn-billing` on port 8081; `KN_GATE_MODULE_READY_SECONDS`, default 120). No
isolated UI origin is set any more: module code UI is retired (kn-dev spec p4/16 C19). Its step 12
stores tenant A's retired module version (`gate-retired-ui` 1.0.0, a manifest with a `ui` member,
as a version fetched before the slice left it) with `psql` as the database superuser, since no API
stores one now (C1); a rerun keeps the row. `./env.sh kn-modules` passes its id as
`RETIRED_MODULE_VERSION_ID`, so the C6 case runs instead of skipping.

### The Phase 5 list (P5.23)

[`p5.yaml`](p5.yaml) is Phase 5's cumulative list (spec p5/23 C1): every entry of `p4.yaml` in its
order, counted at `KN_PHASE=5`, then `kn-auth` (`acceptance/auth`, the identity slices p5/01–p5/11)
and `kn-platform-modules` (`acceptance/platform-modules`, kn-notify, kn-mcp, kn-observability, the CLI
and the shell slices), each with every case and `timeout` 5400. Phases 3 and 4 closed without a
passing gate run, so this list is the first passing proof of their cases too. Then the probes:
`kn-conformance-p5` (`acceptance/modules/conformance-p5.sh`, the kit against kn-mcp's and
kn-observability's twins, 31 + 33, split only, C9), `kn-cli-smoke` (`cli-smoke.sh`, 8, C10) and
`kn-mcp-smoke` (`mcp-smoke.sh`, 6, C11), both in `acceptance/platform-modules`, and `kn-oidf`
(`acceptance/identity/oidf.sh`, the OpenID Foundation plans against tenant A's issuer: basic 31,
RP-initiated logout 11, config 1, C8; `../identity/README.md` → The OIDF probe).
`timeouts.probe` is 2400 s, for the OIDF plans. Every optional variable either
suite reads is set, so no case skips for a missing one (R3; `env.test.mjs › no kn-auth or
kn-platform-modules case reads an optional variable the gate leaves unset`).

`kn-auth`'s variables (`env.sh`, C3): tenant A's API base and issuer, its admin as the code-flow
user with the CLI client (`OIDC_CLIENT_ID`, `OIDC_REDIRECT_URI`), `ALLOW_MUTATION=1`; its member,
tenant B (`TENANT_B_ISSUER`, `TENANT_B_API_BASE_URL`, `TENANT_B_TOKEN`) and the platform admin;
`MODULE_FIXTURE_ORIGIN=https://module-fixture:8443`; the test IdP (`KEYCLOAK_URL` from `gate.sh`,
`KEYCLOAK_ISSUER_ORIGIN=https://keycloak:8443`, and `compose/keycloak.yaml`'s test-only admin
literals); `NODE_EXTRA_CA_CERTS`, the test CA bundle written by content to the secrets file's
tmpfs (never `AUTH_INSECURE_TLS`); and the Phase 5 fixture users: `CUSTOMIZER_TOKEN` (the limited
author, Solution Manager: `CUSTOMIZE_APPLICATION` without `MANAGE_USERS`), `DELEGATE_TOKEN` (a
profile with `API_ACCESS` and `MANAGE_CONNECTED_APPS` alone) and, minted last, `SESSION_TOKEN` with
`SESSION_CLIENT_ID` (a disposable user the p5/01 case deactivates). `GRANT_HOLDER_EMAIL` names a
Standard User whom `env.sh` grants the platform-admin role only while `kn-auth` runs and revokes
after it, whatever the suite's exit, so `kn-api`'s last-platform-admin cases still see one grant.
`AUTH_BASE_URL` stays unset: the runner reaches every issuer at its own origin, and on split a base
would rewrite the issuers to the wrong host.

`kn-platform-modules` keeps the relay variables of spec p5/12 (the relay login now by content,
`KN_GATE_RELAY_AUTH`, as the runner image has no `compose/`) and adds the platform admin,
`OIDC_ISSUER_BASE` (the gate's issuer base), `KN_CLI_PINNED_FILES` (`KN_GATE_CLI_PINNED_FILES`,
`distribution.py get images.kn-cli.files`, by content), the test CA bundle,
`RELAY_MAILPIT_URL=http://mailpit-relay:8025` (from `gate.sh`), `SNS_FIXTURE_HOST=sns-fixture` and
`SNS_FIXTURE_BIND=0.0.0.0`. From phase 5 `gate.sh` starts the runner container with
`--network-alias sns-fixture` too, so kn-notify fetches the SNS fixture the suite's worker serves,
and hands the Phase 5 stand-ins' committed test-only files to compose and the runner by content
(`KN_GATE_KEYCLOAK_CERT`, `KN_GATE_KEYCLOAK_KEY`, `KN_GATE_LGTM_TEMPO`, `KN_GATE_RELAY_CERT`,
`KN_GATE_RELAY_KEY`, `KN_GATE_RELAY_AUTH`), which the Phase 5 gate overlays read (C4, C6).

`fixtures.sh` with `KN_PHASE=5` (C7) first waits for the stand-ins (`KN_GATE_STAND_IN_READY`,
default Keycloak's `/health/ready` on 9000 and LGTM's Tempo, Loki and Prometheus readiness, and on
split kn-mcp's and kn-observability's `/actuator/health/liveness` on 8081;
`KN_GATE_STAND_IN_READY_SECONDS`, default 300). It installs kn-mcp in tenant A (step 9), then (step
10) makes the delegate's profile `Gate connected-app delegate`, the delegate, the session user and
the grant holder, and reads tenant A's id as the platform admin (`GATE_A_TENANT_ID`, the grant's
`granteeTenantId`), and the MCP smoke's own user (`gate-mcp-smoke`, Standard User).
`stack-origin.sh` with `KN_PHASE=5` points the `observability.*.query-url` settings at `lgtm`.

The probes' variables (`env.sh`): `kn-conformance-p5` takes `kn-conformance`'s plus `TENANT_SLUG`
and `TENANT_ID` (tenant A, whose tenant check each twin makes at core). `kn-cli-smoke` takes
`API_BASE_URL` (tenant A), `CLI_PAT` (a PAT of tenant A's admin), `KN_CLI_PINNED_FILES`,
`REGISTER_SECRET` and `WORK_ROOT` (the secrets file's tmpfs). `kn-mcp-smoke` takes `API_BASE_URL`,
`API_TOKEN` (tenant A's admin), `MCP_SMOKE_TOKEN` (the smoke user) and `REGISTER_SECRET`.
`kn-oidf` takes `COMPOSE`, `REGISTER_SECRET`, tenant A's issuer and admin (`OIDF_ISSUER`,
`OIDF_USERNAME`, `OIDF_PASSWORD`) and the suite's clients (`OIDF_CLIENT_{1,2}_{ID,SECRET}`), which
`fixtures.sh` step 4 adds to `identity.clients` (`kn-gate-oidf-1`, `-2`) and whose secrets it sets
with `kn identity-client-secret` in a one-off `kn-bootstrap` container. From phase 5 `gate.sh`
exports `KN_GATE_RUNNER_CONTAINER` (compose/oidf.yaml's `network_mode: container:<runner>`), gives
the runner `--add-host suite.conformance.test:127.0.0.1 --add-host server:127.0.0.2` (the suite
shares its `/etc/hosts`), brings its stack down with `--profile oidf`, and the runner image carries
`kn-identity/conformance/`'s five inputs and the suite's runner scripts at `SUITE_COMMIT`.

### The Phase 6 list and gate groups (P6.11)

[`p6.yaml`](p6.yaml) is not cumulative (spec p6/11, README Q3): it holds the Phase 6 slices' cases
only, each entry selecting its slices by their `@p6-NN` tags (`grep`), so no Phase 1–5 case runs
here. It is the first list with **gate groups** (C2):

- `groups:` maps a name to `{slices, needs, why}`; every entry names its `group`. `alerting`
  (p6/01, p6/02), `sandboxes` (p6/03), `files` (p6/04), `support` (p6/05–p6/07, needs `files`),
  `api-calls` (p6/10), and, since C9's PR (2026-12-08), `campaigns` (p6/08) and `bulk-jobs` (p6/09);
  `browser-push` (p6/14, against `compose/push-stand-in.yaml`, whose admin API `gate.sh` gives the
  runner as `PUSH_STAND_IN_URL`), `billing-external-return` (p6/16), and `documents`
  (p6/12, p6/17, p6/18 part A, approved 2026-12-30).
- `notGated:` lists the slices with no group yet, with their reasons. Their
  cases are marked `notGated` in `cases.json`, counted apart (`counts.notGated`) and never decide a
  verdict; they need no exclusion.
- `verdict.mjs validate` refuses an entry with no group or an unknown one, a slice in two groups, a
  slice of another phase, an unknown need or a needs cycle, and a group with no entry. `counts` and
  `resolve` refuse a case with no slice tag of the list's phase, a case of a slice in no group and
  not in `notGated:`, and a case an entry selects whose tag names another group's slice.
- **Per-group verdicts** (C3): `verdict.json`'s `groups:` holds each group's hash and whether it
  passed: no run-level problem, and every entry of the group and of its `needs` passed every gate
  case with no problem of its own. A group's hash covers the list's phase and env, the group, its
  entries in list order without their `timeout`, and the exclusions that pertain to them; the
  list's `timeouts` and every other group are outside it.
- **Per-group evidence**: `verdict.mjs merge --group <name>` pairs runs by that group's and its
  needs' hashes and checks them against the current list; `gate.sh merge` writes one
  `p6-<group>-gate.json` per group the runs ran (`verdict.mjs groups`). A list without groups keeps
  the Phase 1–5 behaviour byte for byte.
- `KN_GATE_GROUPS` (`gate.yml`'s `groups` input) runs only the named groups and their needs
  (`meta.json`'s `groups`, `plan --groups`); refused below phase 6 and on a list without groups.
- **Exit** (Craig, 2026-11-23, Q1): a group exits once it passed twice in a row on both topologies
  on a platform whose Phase 5 gate passed: the committed `reports/p5-gate.json` has the same
  `platform.commit` and the same digest for every image the Phase 5 stack runs (`distribution.py
  platform-hash`, checked by `parity.py --phase 6 --exit-groups`). **Budget** (Q2): runs are
  counted per dispatch, up to three diagnostics, then the pair; a group that fails in the pair gets
  one re-pair of itself alone.

The entries: `kn-alerting` (`acceptance/tenant-modules`, `testDir: "."`, so its case ids are
`acceptance/tenant-modules/<file> › …`), `kn-conformance-alerting` (`conformance.sh` with
`TARGETS=kn-alerting`), `kn-sandboxes-config` and `kn-sandboxes-auth` (the config and auth folders'
p6/03 cases under their own mappings), `kn-files` (`acceptance/platform-modules`' p6/04 cases),
`kn-conformance-files` (`conformance-files.sh`, the kit against kn-files' twin, split only: it reads
core's internal API), `kn-support`, `kn-conformance-support`, `kn-api-calls`
(`acceptance/automation`'s p6/10 cases), `kn-campaigns` (`acceptance/tenant-modules`' p6/08 cases),
`kn-conformance-campaigns` (`conformance.sh` with `TARGETS=kn-campaigns`) and `kn-bulk-jobs`
(`acceptance/automation`'s p6/09 cases, under `kn-automation`'s mapping).

`kn-tenant-modules`' variables (`env.sh`, C4): tenant A's API base, admin and issuer, tenant B and
its issuer, the platform admin, `MODULE_FIXTURE_ORIGIN=https://module-fixture:8443`, the modules'
own addresses (`KN_ALERTING_URL`, `KN_ALERTING_PREVIOUS_URL`, `KN_SUPPORT_URL`, `KN_CAMPAIGNS_URL`,
`KN_BILLING_URL`: `http://<service>:8080`), `MINIO_URL=http://minio:9000` with MinIO's test-only root login
(registered in `$SECRETS.minted` before use, so the secret scan finds it, R8), the SNS fixture
(`SNS_FIXTURE_HOST=sns-fixture`, `SNS_FIXTURE_BIND=0.0.0.0`), the test CA bundle and the UI users.
`AUTH_BASE_URL` stays unset, as for `kn-auth`. Every optional variable the suite reads is set (R3;
`env.test.mjs › no kn-tenant-modules case reads an optional variable the gate leaves unset`).
`fixtures.sh` with `KN_PHASE=6` also waits for kn-alerting's, kn-alerting-previous' and
kn-support's `/livez`.

### The Phase 8 list

[`p8.yaml`](p8.yaml) follows `p6.yaml`'s shape: grouped, not cumulative, each entry selecting its
slices by their `@p8-NN` tags. Its groups are kn-mcp's:

| Group | Slices | Entries |
|---|---|---|
| `mcp-views` | p8/08, p8/10, p8/11, p8/17, p8/37 | `kn-mcp-views` |
| `mcp-transport` | p8/12 | `kn-mcp-transport` |
| `mcp-operations` | p8/05, p8/09 (its kn-mcp cases only) | `kn-mcp-operations` |
| `mcp-admin` | p8/06 | `kn-mcp-admin` |
| `mcp-oauth` | p8/07 | `kn-mcp-oauth`, `kn-mcp-oauth-clients` |

Every entry is `acceptance/platform-modules` with the fixture `kn-platform-modules`, except
`kn-mcp-oauth-clients`: `acceptance/auth`'s `mcp-oauth.spec.ts` with the fixture `kn-auth`. That file
disables tenant A's kn-mcp install and turns URL clients off, so it must never run beside another
kn-mcp suite: `gate.sh` runs a list's entries one after another, and it is the last. The p8/07 cases
sign in through the client document host, which `compose/overlays/p8.gate.yaml` runs on both
topologies with its files by content (`KN_GATE_CLIENT_DOCS_*`, read by `gate.sh`).

One exclusion is `proposed`. Until Craig approves it, the gate of a dispatch that runs its group
(`mcp-transport`) does not pass (`verdict.mjs merge`); the other groups can pass in a dispatch of
their own. It is the p8/12 held-install case, which always skips, since a stack seeds only its own
build's kn-mcp version.

The gate phase may be at or below `distribution.yaml`'s, which is past 8, so the list can be
dispatched (`gate.yml` with `phase: 8`, `groups` to pick some). A run tests the images of the pinned
`platform.commit`: first pin a commit that holds the fixes the cases need
(`scripts/distribution.py pin`). Until a run passes, `acceptance.yml` validates and counts the list,
and its cases run on a local Phase 5 test stack plus `compose/overlays/p8.test.yaml`
(`.claude/docs/stacks.md` → Phase 8 test overlay).

### The Phase 9 list

[`p9.yaml`](p9.yaml) (spec p9/14) is ungrouped and `wholePhase: true`: `verdict.mjs counts` lists
every suite folder of `acceptance/` with `--grep @p9-` and refuses a Phase 9 case no entry selects
or two entries select, so a Phase 9 case added to any suite cannot fall outside the gate. Every
exclusion states its `status`: `proposed` until Craig approves it, then `accepted` with the
`approved` date (it has none). Its nine entries are all `acceptance/org-tree`, fixture
`kn-org-tree`, by slice family (the tree and sign-in, reach, surfaces, audit and work, node
administration, identity, domains, quotas and billing, lifecycle and the shell, and the gate's
own four files), 356 cases; each entry's timeout stays under the gate token's 7200 s
(`list.test.mjs`). The run budget is 360 minutes, Phase 6's.

`kn-org-tree`'s variables (`env.sh`, C3): tenant A's API base, admin and member, tenant B, the
platform admin with `ALLOW_MUTATION=1`; `OIDC_ISSUER` with the gate token client
(`kn-gate-tokens`) and its redirect URI, so every sign-in of a case lasts as long as `ADMIN_TOKEN`;
`OIDC_SWITCH_CLIENT_ID=kelta-cli`, the refresh client and `OIDC_SPA_CLIENT_ID=kelta-platform`;
Keycloak's URL, issuer origin and test-only admin; `DNS_STAND_IN_URL=http://dns-stand-in:8055`;
`EDGE_URL` and `EDGE_TLS_URL` (`kn:8443`, or `kn-edge:8443` on split); `CUSTOM_HOST_CA_FILE`,
Pebble's issuing root, fetched from `https://pebble:15000/roots/0` (trusting
`KN_GATE_PEBBLE_CA`) into a file beside the fixtures file; `MODULE_FIXTURE_ORIGIN`;
`KN_BILLING_URL=http://kn-billing:8080` (the node-billing cases start the module fixture's
`/kn-billing` proxy themselves, C17); and the test CA bundle. `AUTH_BASE_URL` stays unset. The
stack adds `compose/overlays/p9.test.yaml` and `p9.gate.yaml` (split: `split.p9.*`), after
`p8.gate.yaml`, which runs `client-docs` with its files by content (`.claude/docs/stacks.md` →
Custom domains stand-ins). The
list runs as a gate once `distribution.yaml` pins phase 9; until then `acceptance.yml` validates
and counts it.

### The Phase 11 list

[`p11.yaml`](p11.yaml) (spec p11/01) is ungrouped and `wholePhase: true`, as `p9.yaml` is: a `@p11-`
case added to any suite needs an entry. Each slice has its own entries per suite: the engine's (p11/01)
in `acceptance/api` (23), `acceptance/org-tree` (2) and `acceptance/platform-modules` (1), and saved
reports' (p11/02) in `acceptance/api` (24), `acceptance/org-tree` (2), `acceptance/platform-modules` (1)
and `acceptance/ui-runtime` (11), with those suites' own fixtures, and report AI's (p11/03) in
`acceptance/api` (24), `acceptance/platform-modules` (4) and `acceptance/ui-runtime` (11), and the report
builder's (p11/04) in `acceptance/api` (4) and `acceptance/ui-runtime` (19), and the report files'
(p11/05) in `acceptance/api` (7), `acceptance/automation` (2) and `acceptance/ui-runtime` (3), and the
schedules' (p11/06) in `acceptance/api` (10), `acceptance/automation` (4), `acceptance/platform-modules` (1) and
`acceptance/ui-runtime` (5), and the reports in other places' (p11/07) in `acceptance/api` (6),
`acceptance/automation` (5), `acceptance/modules` (4), `acceptance/platform-modules` (2) and `acceptance/ui-runtime`
(11). The cases of
p11/03 that need a model skip without `LLM_STAND_IN_ADMIN`: the stack takes `compose/overlays/llm.yaml`
and `KN_LLM_STAND_IN=1` for `scripts/stack-origin.sh`. The list runs as a gate only once `distribution.yaml` reaches Phase 11; until then
`acceptance.yml` validates and counts it.

### Phase-aware stack resolution

Distribution files record `phase`; a historical file without one is phase 1. From phase 5 a
distribution is one kn-dev commit, `platform.commit`, which `gate.sh` requires to be the
checkout's `HEAD` or an ancestor of it (spec ops/monorepo D8). Every command binds the gate phase
to the selected checked list. The
offline `distribution.py --file <file> stack-files split --phase 2` prints the ordered base
stack followed by shared Phase2, split Phase2 and Phase2 gate overlays. The final overlay
removes development-only host ports. All Phase2 overlays require `x-kn-phase: 2`; missing
files fail rather than running a Phase1 stack. The stacks take every platform, module
and infrastructure image from `distribution.py env`, and the runner receives every exported image
variable.

From phase 3 (spec p3/16 C4) each phase m adds, in order, `compose/overlays/p<m>.yaml`, then its test
overlay (`compose/overlays/p<m>.test.yaml` on all-in-one; `compose/overlays/split.p<m>.yaml` and
`compose/overlays/split.p<m>.test.yaml` on split), then `compose/overlays/p<m>.gate.yaml`. Each is optional, and
each one present must declare `x-kn-phase: m`. Phase 3 all-in-one is `compose.yaml`,
`compose/overlays/test.yaml`, `compose/overlays/gate.yaml`, `compose/overlays/p2.yaml`, `compose/overlays/p2.gate.yaml`,
`compose/overlays/p3.test.yaml`, `compose/overlays/p3.gate.yaml`; split is `compose.split.yaml`,
`compose/overlays/split.test.yaml`, `compose/overlays/split.gate.yaml`, `compose/overlays/p2.yaml`, `compose/overlays/split.p2.yaml`,
`compose/overlays/p2.gate.yaml`, `compose/overlays/split.p3.yaml`, `compose/overlays/split.p3.test.yaml`,
`compose/overlays/p3.gate.yaml`. The test overlays bring the GitHub stand-in
(`compose/github-stand-in.yaml`, `x-kn-phase: 3`, so Phase 3 infrastructure), which no dev stack
runs. `compose/overlays/p3.gate.yaml`, one file for both topologies, resets the stand-in's published port
and replaces the CA config core trusts (`github-stand-in-ca`) with the content of
`KN_GATE_GITHUB_STAND_IN_CA`: from phase 3 `gate.sh` reads `github-stand-in/certs/ca.test-only.pem`
into it and passes it to compose and the runner container, as it passes the role init script and
the edge key.

`distribution.py pin --phase <n>` (spec p3/16 C5) pins a released file for a phase: it writes
`phase: n` and `name: phase-<n>`, and takes the services (one per `KN_<NAME>_IMAGE` variable that
phase n's compose files read) and the infrastructure from those files. A Phase 3 pin lists
kn-notify, the clock provider as `postgres`, Mailpit and the stand-in, each by digest. Without
`--phase`, `pin` keeps the file's phase. `check` and `get phase` read a phase-3 released file like
any released file.

Before pulling or starting a stack, the runner requires successful, nonempty image-pin
production. It never substitutes inherited images on exporter failure or pulls a partial
list. Failed container enumeration/inspection prevents a provenance receipt. Phase2 runners
receive `MAILPIT_URL=http://mailpit:8025` alongside their exact pinned image environment.

Phase 3 fixtures (`KN_PHASE=3`, spec p3/15 C18) keep Phase 2's and add the git tenant `gate-git`,
which no other case writes, and `github-stand-in:443` in the platform value of
`net.egress.allowed-hosts`, keeping its entries (`scripts/stack-origin.sh` adds it too).
`env.sh kn-automation` maps `acceptance/automation`: tenant A's accounts, the flow designer's
`UI_*` sign-in, and the git tenant's `GIT_TENANT_BASE_URL`, `GIT_TENANT_TOKEN` (its admin's
session), `GIT_TENANT_PAT` (that admin's PAT), `GITHUB_STAND_IN_URL` and `GITHUB_STAND_IN_API`.
Phase 3 runners receive `GITHUB_STAND_IN_URL=http://github-stand-in:8080`; locally it defaults to
`http://localhost:${KN_DEV_GITHUB_PORT:-8027}`. The Phase 3 list is [`p3.yaml`](p3.yaml) (→ The Phase 3
list and budgets).

### Ordinary record fixtures on P2/14

`acceptance/support/owned-record-access.ts` prepares only explicitly requested capabilities for
an owned positive fixture. It resolves the beneficiary's real `/api/me` profile, verifies the
normal admin's profile/collection metadata, creates one `profile-object-permissions` row, and
checks returned and persisted bindings and capability bits. Missing flags are false. The helper
is inactive on P1, and generic collection creation never grants record access. Grant IDs are
tracked and removed before the owned collection through normal APIs. Negative authorization
cases retain their ungranted state. No new environment opt-in or implicit server grant exists.

P2's collection wizard record check has an explicit authorization prerequisite after definition
creation, so it does not claim adjacent-public-HTTP atomicity. P1 retains that adjacency. Native
Core `create_collection_then_record`, `failed_ddl_rolls_back_the_definition`, and
`failed_definition_write_rolls_back_the_ddl` cover database/pipeline atomicity and rollback
(Core c2822a14, successful main run 41657705063); these are distinct from unrun deployed checks.

The selected Notify cases require Mailpit and include actual numeric rendering/comparisons plus
create/list/get JSON:API negotiation and error envelopes. The new picklist UI cases use real
controls. Local typecheck, discovery and helper canaries do not establish deployed acceptance.

## Separate milestone evidence

[Completed-source milestones](../milestones/README.md) reuse evaluator/runner primitives
under an explicit allowlisted host opt-in, with closed wrappers and distinct result kinds.
They do not satisfy this complete phase gate. Unset mode still requires its checked p<n> list;
the official verdict tool rejects milestone manifests, resolved cases and run/aggregate kinds.


### Execution completion (new official runs)

`verdict` writes a provisional evaluation with `passed: false`. Its exit status reports
case evaluation only so the host can finish collecting and scanning results. The host then
requires the private fixture inventory and successful secret scanning, copies only permitted
output, attempts bounded teardown once, records the actual fixture/digest/scan/cleanup
checks, and seals the evaluation. A failed first cleanup cannot become a clean result through
the EXIT fallback. An incomplete scan exports no runner results.

`receipt` and `seal` bind checks to the exact evaluation hash, phase/list, topology/run,
distribution, tests commit and workflow attempt. Pending results cannot aggregate; sealed
failures cannot be resealed green. The official merge reader and independent Python parity
reader verify these bindings. Phase 2+ refuses historical unsealed run shapes. Previously
recorded Phase 1 evidence remains readable; it is not retroactively certified by this change.
Milestone receipts retain their separate namespace and cannot enter the official gate.

### External customer billing return (p6/16)

On Phase 6 and later gate stacks, the runner's private `module-fixture:12112` endpoint
forwards the four kn-billing Stripe operations to the stack's existing stripe-mock. The
`billing-external-return` group alone arms its loopback-only request recorder at
`STRIPE_CAPTURE_URL=http://127.0.0.1:12112`. The record contains session return URL fields,
the checkout idempotency key's digest and whether the mock was called; credential headers
and other form values are never retained. The proxy models Stripe's replay/conflict behavior
for the stateless mock while armed. The pinned mock returns a canned portal session on
`*.dev.stripe.me` with a literal session-secret placeholder. While armed, the proxy adapts only
that successful portal response to a synthetic `billing.stripe.com` URL so the unchanged Core
provider allowlist sees a realistic positive case. Other groups retain transparent passthrough,
including the Phase 4/5 portal-host rejection. No test requires
a payment, payment-provider account or public port. The group includes the 53 expected kn-billing conformance checks on its unchanged isolated twin.
It is released alongside the reviewed kn-billing 0.6+ pin and requires the usual matching Phase 5
report. The live customer
app browser/session rehearsal remains a separate migration acceptance condition.
