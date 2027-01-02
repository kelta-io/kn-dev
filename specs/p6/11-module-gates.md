# P6.11 — Module gates: `acceptance/gate/p6.yaml`, gate groups, the Phase 6 gate stacks, conformance, parity v6

> **Status:** ✅ Built and formally gated (2027-01-02): all eleven groups passed two consecutive fresh runs on both topologies on the same pinned platform; all 47 Phase 6 inventory rows are green. [Parity and group evidence](../../reports/p6-parity.md) records the [original group run](https://github.com/kelta-io/kn-dev/actions/runs/53233927777), the [corrected Public Media/Files group run](https://github.com/kelta-io/kn-dev/actions/runs/53264256100) and the [matching Phase 5 report](../../reports/p5-gate-9c8f796f2d9b.json). The build was a security PR (2026-11-23, §10 → As built); Craig approved D1–D5 and Q1/Q2. C9’s Campaigns and Bulk Jobs groups joined on 2026-12-08.
> **Security:** the build (§10) is a security PR: it changes `.github/workflows/gate.yml` (CODEOWNERS always covers `/.github/`) and
> adds one entry to [`.github/security-paths.yaml`](../../.github/security-paths.yaml) (C11). It
> reads kn-alerting's and kn-support's `kn-conformance.json` and `kn-files/crates/kn-files/kn-conformance.json`
> in place and never edits them.
> **Repos:** kn-dev only (`acceptance/gate/`, `acceptance/modules/`, `acceptance/tenant-modules/`,
> `scripts/gate.sh`, `scripts/distribution.py`, `.github/workflows/gate.yml`, the Phase 6 compose
> overlays and `compose/modules.yaml`, `distribution.yaml`, `reports/`, `inventory/gen/parity.py`).
> kn-alerting and kn-support are pinned by tag; neither repo changes. · **Extractor session:** the
> p6/11 extractor session, 2026-11-23 · **Implementer session:** the p6/11 implementer session, 2026-11-23
> **Reference:** Kelta Next only: kn-dev `3febdc50` (the runner of specs p2/39, p3/16, p4/15 and
> p5/23 as built; [`README.md`](README.md) → The gate and its Decisions; specs p6/01–p6/07 and
> p6/10 as built). Today's Kelta has no gate, so this spec reads nothing there.

## 1. Scope

Inventory rows: none of its own. The gate turns green the 11 `target.phase: 6` rows:
`alerting.watch-model`, `alerting.member-watches`, `alerting.availability-matcher`,
`environments.sandboxes`, `files.attachments`, `support.mailbox-admin`, `support.inbound-ingest`,
`support.console`, `support.sla-escalation`, `support.auto-reply` and `external-data.call-api`.

This is the Phase 6 gate (ROADMAP → Phase 6: "each module's slice tests, its inbound webhook cases
included"; [`README.md`](README.md) → The gate). Craig decided its shape on 2026-11-19 (README
Q3): each module is gated on its own, twice in a row on both topologies, without re-running
Phases 1–5, on a platform whose Phase 5 gate passed. This slice makes that work with the
phase-generic runner. It adds:

- the list `acceptance/gate/p6.yaml`, whose entries fall into **gate groups**, one per job a
  moving tenant needs: `alerting`, `sandboxes`, `files`, `support`, `api-calls`;
- a verdict, a report and an exit **per group**, so a failing group never holds back another
  group's tenant;
- the Phase 6 gate overlays, with kn-alerting and kn-support pinned in `distribution.yaml`;
- `kn-conformance` against kn-alerting, kn-support and kn-files;
- parity v6, the report of the Phase 6 rows.

The slice changes no product behaviour and asserts nothing new: its Playwright cases are the
slices' own (288, all measured, §1 → The groups). Its only new assertions are the probes'
expected conformance outcomes (C6) and the inbound-route cases C8 adds to the module suites.

Slices 08 (campaigns) and 09 (bulk jobs) are built (README → Status: Craig un-parked them on
2026-11-23). C9 kept their room, and each joined as a group of its own on 2026-12-08 (`campaigns`,
`bulk-jobs`; §10 → C9's groups), with no change to the groups before them. Documents waited in `notGated:` until Craig approved
the existing document, form and layout-block gate on 2026-12-30 (C16).

### Terms

The terms of specs p3/16, p4/15 and p5/23 apply. This spec adds these:

| Term | Meaning |
|---|---|
| gate group | A named set of a gate list's entries, `group: <name>` on each, and the slices whose cases they hold. A group has its own verdict, report and exit. |
| group hash | SHA-256 of a group's canonical definition: the list's `phase` and `env`, the group's `groups:` item, its entries in order and the `exclude` items that match them. Evidence binds to it in place of the list's hash (C3). |
| Phase 6 gate overlay | `compose/overlays/p6.gate.yaml` (all-in-one) or `compose/overlays/split.p6.gate.yaml` (split), `x-kn-phase: 6`, appended last by `distribution.py stack-files`. |
| not-gated slice | A slice of the list's phase that has no group yet, named in the list's `notGated:` with its reason. Its cases are recorded, not run, and need no exclusion (C9). |

### The groups

Counts are `npx playwright test --list` at `KN_PHASE=6`, `KN_SLICES` unset, with the entry's
`--grep`, on kn-dev `3febdc50`. Each suite's `support/slices.ts` tags a case `@p6-NN`.

| Group | Slices | Needs | Entries | Cases |
|---|---|---|---|---|
| `alerting` | p6/01, p6/02 | — | `acceptance/tenant-modules`, `--grep "@p6-01\|@p6-02"`: `kn-alerting/watches.spec.ts` 27, `ingest.spec.ts` 14, `dispatch.spec.ts` 26; `conformance.sh` with `TARGETS=kn-alerting` | 67 + 43 probe passes |
| `sandboxes` | p6/03 | — | `acceptance/config`, `--grep @p6-03`: `sandboxes.spec.ts` 28; `acceptance/auth`, `--grep @p6-03`: `sandbox-admin.spec.ts` 12 | 40 |
| `files` | p6/04 | — | `acceptance/platform-modules`, `--grep @p6-04`: `files.spec.ts` 28; `conformance-files.sh` (split only) | 28 + kn-files' passes (split) |
| `support` | p6/05, p6/06, p6/07 | `files` | `acceptance/tenant-modules`, `--grep "@p6-05\|@p6-06\|@p6-07"`: `kn-support/mailboxes.spec.ts` 9, `inbound.spec.ts` 54, `console.spec.ts` 23, `sla-auto-reply.spec.ts` 21; `conformance.sh` with `TARGETS=kn-support` | 107 + 42 probe passes |
| `api-calls` | p6/10 | — | `acceptance/automation`, `--grep @p6-10`: `api-operations.spec.ts` 46 | 46 |
| `campaigns` | p6/08 | — | `acceptance/tenant-modules`, `--grep @p6-08`: `kn-campaigns/campaigns.spec.ts` 26; `conformance.sh` with `TARGETS=kn-campaigns` | 26 + 41 probe passes (C9, 2026-12-08) |
| `bulk-jobs` | p6/09 | — | `acceptance/automation`, `--grep @p6-09`: `bulk-jobs.spec.ts` 36 | 36 (C9, 2026-12-08) |

Playwright total: 288 for the first five groups; C9's two groups add 62 (2026-12-08). The probe counts are each module's own `conformance.yml` report at the tag
the gate pins: kn-alerting `v0.2.0` (run 44792758692: 43 passed, 14 skipped) and kn-support
`v0.3.0` (run 45196803345: 42 passed, 12 skipped). kn-files' count is measured by the implementer
from its in-process conformance test (C6). C8 adds 3 cases to `alerting`'s entry.

Which tenant needs which group (README → Decisions, Q1): alerting, 1 tenant; support (and with
it files), 2 tenants; sandboxes, 1 tenant; API calls, 1 tenant. A tenant moves once every group
it uses has exited (Phase 7).

### Current state (kn-dev `3febdc50`)

These already carry over:

- **`fixtures.sh` with `KN_PHASE >= 6`** waits for MinIO (and kn-files' probe listener on
  split), writes kn-files' store settings and platform credential, sets tenant A's
  `kn-files-sweep` schedule to every minute, and adds `api.stand-in.test:443` to
  `apis.call.private-hosts`.
- **`env.sh kn-automation` with `KN_PHASE >= 6`** exports the API-call cases' stand-in variables.
- **The Phase 6 test overlays** `compose/overlays/p6.test.yaml`, `compose/overlays/split.p6.yaml` and
  `compose/overlays/split.p6.test.yaml` run MinIO (`compose/minio.yaml`) and, on split, kn-files by
  `KN_FILES_IMAGE`.
- **`compose/modules.yaml`'s `tenant-modules` profile** builds kn-alerting
  (`KN_DEV_ALERTING_REF`, default `v0.2.0`) and kn-support (`KN_DEV_SUPPORT_REF`, default
  `v0.3.0`) from their git contexts, behind the module fixture's proxy.
- **The images exist:** `ghcr.io/kelta-io/kn-alerting:0.2.0` (commit `b556910e`) and
  `ghcr.io/kelta-io/kn-support:0.3.0` (commit `0fd377df`), and the `conformance-<sha>` images.
- **The deploy keys exist** as kn-dev secrets: `KN_ALERTING_DEPLOY_KEY`, `KN_SUPPORT_DEPLOY_KEY`
  (specs p6/01 C14, p6/05 C25).
- **`sliceBuilt`** treats every `p6/NN` slice as built at `KN_PHASE=6` with `KN_SLICES` unset,
  and `verdict.mjs resolve` leaves out a case of a later phase's slice. The Phase 5 list therefore
  records every `@p6-*` case as later-phase and runs none.

These are missing:

1. **No `acceptance/gate/p6.yaml`.** `gate.yml`'s `plan` job fails on a phase 6 distribution.
2. **No groups.** A verdict, a merge and a report cover a whole list; evidence binds the list's
   hash, so adding a group later would orphan every earlier report.
3. **No Phase 6 gate overlay.** The test overlays come back after the Phase 5 gate overlay with
   MinIO's host port, kn-support's `extra_hosts: sns-fixture:host-gateway`, and kn-support's
   file-sourced `support-test-ca-bundle`. kn-alerting and kn-support stay in a profile and would
   build from git.
4. **`distribution.yaml` is `phase: 5`.** It pins neither tenant module, nor kn-files' image, nor
   MinIO, nor kn-alerting's previous version (the upgrade case's `KN_ALERTING_PREVIOUS_URL`).
5. **The runner.** The runner image does not install `acceptance/tenant-modules`. `env.sh` has no
   mapping for it. The `fixture` enum lacks `kn-auth`, `kn-automation` and
   `kn-platform-modules`, which the Phase 6 entries of those folders need. `run.mjs` requires a
   report's `rootDir` to end in `<dir>/<testDir>`, and tenant-modules' `testDir` is `.`.
   `gate.yml` passes only the kn-billing and kn-sdk-rust deploy keys.
6. **No conformance targets** for kn-alerting, kn-support or kn-files: no twins in the
   `conformance` profile, no `acceptance/modules/conformance/<target>.json`.
7. **Parity** is cumulative through a phase and reads one `reports/p<n>-gate.json`.

## 2. Behavior to keep

Spec p5/23's R1–R10 hold, read at phase 6, except where Craig's Q3 decision changes them (R2,
R4, R10):

| # | Rule | Source |
|---|---|---|
| R1 | Phase 6 selects `acceptance/gate/p6.yaml` and sets `KN_PHASE=6` everywhere. A set `KN_SLICES` is refused, and every command, artifact and report uses phase 6. | spec p5/23 R1 |
| R2 | The list holds every case of every built Phase 6 slice, each in exactly one group, and no Phase 1–5 entry. A case tagged for a not-gated slice or a later phase is out by rule. Any other exclusion needs Craig. | README Q3; spec p5/23 R2 |
| R3 | Cases resolve before the run, and the counts are checked. A run fails on a missing, skipped, failed, timed out, interrupted, flaky or retried case, and on a probe's `FAIL` or `SKIP` line or a wrong `PASS` count. `--retries=0`. The gate sets every optional variable a gated case reads, so none skips. | spec p5/23 R3 |
| R4 | A group passes on a topology after two consecutive runs in one job attempt in which every one of its entries and every entry of its `needs` passed, each run from fresh volumes and fixtures. A group exits when it passed on both topologies, on one distribution and one kn-dev commit. | README Q3; spec p5/23 R4 |
| R5 | Every image is pulled by digest, and every running container's digest is checked before the fixtures, the tenant modules and their conformance twins included. | spec p5/23 R5 |
| R6 | Both topologies keep their origins, keys, test overrides and the gate layout with no host port. No inbound mail, S3 read, SNS fetch, API call or poller report leaves the stack. | spec p5/23 R6; README design call 11 |
| R7 | Runs are isolated, every path tears down, and every step is bounded. | spec p5/23 R7 |
| R8 | Run secrets stay private and are scanned out of every retained file: the poller's connected-app secret, mailbox HMAC secrets, the reply-token and SES-bucket credentials, MinIO's root login, API-call credentials and every PAT the suites mint. | spec p5/23 R8 |
| R9 | Artifacts are `p6-gate-*`; reports are `reports/p6-<group>-gate.json` and `reports/p6-parity.md`. Earlier phases' reports stay reproducible. | spec p5/23 R9 |
| R10 | Parity v6 covers every `target.phase: 6` row and the visible deliberate changes of specs/p6. A row is green when every group that runs its tests has exited. Phase 6 closes when every group has exited and no Phase 6 row is red or untested. | README → The gate → Exit |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **The list `acceptance/gate/p6.yaml`**: `schema: 1`, `phase: 6`, `topologies: [all-in-one, split]`, `env: { KN_PHASE: "6" }`, then `groups:`, `notGated:`, `suites:`, `exclude:` and `timeouts:`. It is **not cumulative** (README Q3): no entry of `p5.yaml` comes back. Every entry selects its slices' cases with `--grep` on their tags, so a Phase 1–5 case of the same folder is never selected. Its entries are §1 → The groups, in that order. `exclude` holds one item: `acceptance/modules/conformance-files.sh › *` on all-in-one, "kn-files' conformance twin reads core's internal API, which the all-in-one stack keeps on kn's loopback (spec p5/23 C9)". The draft is Annex A. | no | R1, R2; README → The gate |
| C2 | **Gate groups in the list schema.** `groups:` maps a name (`^[a-z][a-z0-9-]*$`) to `{ slices: [p<phase>/<nn>, …], needs: [<group>, …], why: <text> }`. Every suite entry carries `group: <name>`. `verdict.mjs validate` refuses: an entry without a group or with an unknown one; a slice in two groups; a `needs` cycle or an unknown name; a slice of another phase than the list's. `verdict.mjs counts` additionally refuses a listed case whose `@p<phase>-<nn>` tag names a slice that is in no group and not in `notGated:`, and a case an entry selects whose tag names another group's slice. Lists of phases 1–5 have no `groups:` and keep today's behaviour byte for byte: the whole list is one implicit group. | no | R2. Tags already are the one slice declaration (acceptance/gate/README → Declaring a case's slice), so a group selects by them and needs no file list. The two `counts` checks make a forgotten case impossible: a new case in a gated slice changes its entry's count, and a case of an ungrouped slice fails the check |
| C3 | **Verdicts, merges and evidence per group.** `verdict.mjs verdict` writes, beside today's fields, `groups: { <name>: { hash, passed, cases, failed, skipped } }`; a group passes a run when all its entries and its `needs`' entries pass. The run's `passed` stays "every group in the run passed". `merge` binds each group's runs by **group hash** (Terms) in place of the list hash, plus the existing phase, distribution hash and tests commit. `merge --group <name>` writes one group's evidence, `reports/p6-<group>-gate.json`, with its hash, its runs and the `needs` groups' results. A list edit that leaves a group's definition alone (a new group, a timeout) leaves its hash and its report valid; an edit to its entries, its exclusions or the list's `env` invalidates it. `timeouts` is not hashed: it bounds a run, it selects no case. | no | README → The gate → Exit, per module; R4, R9. The list hash would orphan every passed group's report each time a later group (08, 09) joins |
| C4 | **Selecting groups for a run.** `gate.sh` reads `KN_GATE_GROUPS` (comma-separated names; empty means all), and `gate.yml` gains the dispatch input `groups` (default empty). `verdict.mjs plan --groups` keeps the selected groups' entries and those of their `needs`, transitively, in list order; the verdict records the groups that ran. A push run takes every group. `fixtures.sh` makes every fixture whatever runs, so a group's run is the same stack as a full run's. `KN_GATE_GROUPS` selects whole groups and is refused below phase 6 (no `groups:`); it is not `KN_SLICES`, which stays refused. | no | Q2: a re-pair of one failed group costs that group's cases, not all 288 |
| C5 | **The Phase 6 gate overlays** `compose/overlays/p6.gate.yaml` and `compose/overlays/split.p6.gate.yaml`, as Phase 4's do for kn-billing: `kn-alerting`, `kn-alerting-previous` and `kn-support` from `KN_ALERTING_IMAGE`, `KN_ALERTING_PREVIOUS_IMAGE` and `KN_SUPPORT_IMAGE` (`distribution.py env`, C7), with `build: !reset null`, `profiles: !reset []`, `ports: !reset []` and `depends_on` the platform's healthy edge (`kn` all-in-one; `kn-edge` split, whose module variables `compose/overlays/split.p4.gate.yaml` already sets). kn-support's `extra_hosts` is reset (the runner is `sns-fixture` from phase 5, spec p5/23 C4), and its `support-test-ca-bundle` config takes `environment: KN_GATE_TEST_CA_BUNDLE`, which `gate.sh` already sets. MinIO's and its one-shot's ports are reset. The conformance twins of C6 run by image, nothing builds, and the module services' build secrets are reset. `kn-alerting-previous` is kn-alerting at the tag before the pinned one (`v0.1.0`), with `KN_MODULE_BASE_URL=https://module-fixture:8443/kn-alerting-previous`, so the upgrade case runs. `kn/tests/compose.rs` asserts that no Phase 6 gate stack publishes a port, builds, or reads a file-sourced config. | no | R5, R6; spec p4/15 C4–C5; stacks.md → Gate stacks |
| C6 | **`kn-conformance` against each Phase 6 module.** `compose/modules.yaml`'s `conformance` profile gains `kn-alerting-conformance` and `kn-support-conformance`, twins that trust the kit's issuer and name no stack service, as `kn-billing-conformance` does. kn-support's twin gets no S3, SNS or files host: the kit's records API holds no mailbox, so every inbound call is `404` before auth (spec p6/05 C25). `conformance.sh` gains the targets `kn-alerting` and `kn-support` (http modules) and `kn-files` (`--native`, its manifest copied under `inputs/kn-files/`, as kn-mcp's). `kn-files` runs split only, from `compose/overlays/split.p6.gate.yaml`'s `kn-files-conformance`, through the wrapper `conformance-files.sh`, as `conformance-p5.sh` does for kn-mcp. `acceptance/modules/conformance/<target>.json` lists every check the kit reports, `passed` or `skipped` with its reason, taken from the module's own report at the pinned tag (kn-files: from `kn-files`' in-process conformance test at `platform.commit`). `distribution.py check` refuses a target file whose module version is not the pinned one. The list's probe counts are the files' passes. | no | README → Definition of done ("A module passes `kn-conformance` … in its gate (11)"); spec p5/23 C9's twin pattern |
| C7 | **The pin.** `distribution.yaml` at `phase: 6` pins `modules.kn-alerting` (`v0.2.0`), `modules.kn-alerting-previous` (repo `kelta-io/kn-alerting`, `v0.1.0`) and `modules.kn-support` (`v0.3.0`), each by tag, peeled commit and image digest, and kn-files' image and MinIO as `images` and `infrastructure`. `distribution.py env` names a module's variable from its key (`KN_ALERTING_IMAGE`, `KN_ALERTING_PREVIOUS_IMAGE`, `KN_SUPPORT_IMAGE`), so two keys may share a repo. `pin --phase 6` discovers them from the Phase 6 overlays, as `--phase 4` does kn-billing. `gate.yml`'s topology jobs and `distribution.yml` pass `KN_ALERTING_DEPLOY_KEY` and `KN_SUPPORT_DEPLOY_KEY` beside kn-billing's; the job token pulls the images (`packages: read`), which needs each package to grant kn-dev read access (§9, Craig's UI step if not already granted). The gate ignores `KN_DEV_*_REF`: those are the local test stacks' build refs. **The implementer never pushes a `distribution.yaml` change**: a push of a phase 6 pin starts a gate run, so the pin is the orchestrator's step (spec p5/23 Q1's answer). | yes (operators) | R5; CLAUDE.md → Releases (`distribution.yaml` pins each module's image) |
| C8 | **Every inbound route has its five negative cases** (README → Definition of done). kn-dev's Phase 6 inbound routes are kn-support's mailbox route (SES through SNS, HMAC) and kn-alerting's ingest route (a machine token, no signature). The audit against §6's map: kn-support's has all five (bad signature, wrong or missing key, replayed id, oversized body, another tenant's route). kn-alerting's lacks three, which this slice adds to `kn-alerting/ingest.spec.ts` under `forSlice('p6/02')`: **no `Authorization` header is `401`**; **an expired machine token is `401`**; **a body over the route's `maxBodyBytes` (262144) is `413`** and applies nothing (spec p6/02 C2: the edge checks the cap first). A repeated observation is already `unchanged` (the replay rule for a route without an event id). `alerting`'s count rises by 3. | no | README → Definition of done; spec p6/02 C2 |
| C9 | **How 08 and 09 join.** `p6.yaml` names them in `notGated:` with a reason that says they are built and not gated yet (`acceptance/gate/p6.yaml`). A case tagged `@p6-08` or `@p6-09` is then recorded as not gated, counted apart (`counts.notGated`), and needs no exclusion. When a slice is built, its gate is one PR: move the slice from `notGated:` to a new group (`campaigns` with its `acceptance/tenant-modules/kn-campaigns/` entry and `TARGETS=kn-campaigns`, pinned as C7 does; `bulk-jobs` with `acceptance/automation`'s `--grep @p6-09` entry, where spec p6/09 §6 put its cases), and dispatch with `groups: <it>`. Every other group's hash, and so its report, stays valid (C3). If a slice is renumbered into a later phase instead, it leaves `notGated:` and its cases become later-phase by rule. | no | The brief: leave room, gate nothing unbuilt; R2 |
| C10 | **The runner reaches the tenant modules.** The runner image runs `npm ci` in `acceptance/tenant-modules`. `env.sh` maps a new fixture id `kn-tenant-modules` (both tenant-modules entries name it) with every variable its README lists: `API_BASE_URL`, `API_TOKEN`, `PLATFORM_*`, `TENANT_B_*`, `OIDC_ISSUER`, `TENANT_B_ISSUER`, `AUTH_BASE_URL`, `MAILPIT_URL`, the module fixture's variables, `KN_ALERTING_URL=http://kn-alerting:8080`, `KN_ALERTING_PREVIOUS_URL=http://kn-alerting-previous:8080`, `KN_SUPPORT_URL=http://kn-support:8080`, `KN_BILLING_URL=http://kn-billing:8080`, `MINIO_URL=http://minio:9000` with `MINIO_ROOT_USER`/`MINIO_ROOT_PASSWORD` (the test-only literal of `compose/minio.yaml`, registered as a secret), `SNS_FIXTURE_HOST=sns-fixture`, `SNS_FIXTURE_BIND=0.0.0.0`, `UI_*` and `UI_PORTAL_USER_ID` (tenant A's PORTAL user, who holds no password and signs in by magic link through Mailpit, spec p5/10). The `fixture` enum gains `kn-auth`, `kn-automation`, `kn-platform-modules` and `kn-tenant-modules`, so the Phase 6 entries of those folders get their folder's mapping under their own ids. `run.mjs` normalizes `testDir: "."` before its `rootDir` check. | no | R3, R8; acceptance/tenant-modules/README → Environment |
| C11 | **The test senders' keys are a security path.** `acceptance/tenant-modules/support/certs/` (the SNS fixture's CA, leaf and signing keys, a copy of spec p5/13 Annex B's) joins `.github/security-paths.yaml` beside `acceptance/platform-modules/support/certs/`: it decides which SNS signer the gate's kn-support trusts. The mailbox HMAC secrets are per-run, minted by the suite, never committed. No new CA enters `compose/test-ca-bundle.test-only.pem`. | no | README row 11 → Security paths; rule 10 |
| C12 | **Budgets.** The list's 288 cases run on one worker per entry. The longest waits are kn-support's redrive (two minutes idle, twice), the SLA due times (one and two minutes) and kn-files' sweep (200 s). Starting values: `tenant-modules` entries `timeout: 3600` each; `config`, `auth`, `platform-modules` and `automation` entries `1800`; `timeouts.probe: 900` (three conformance targets at 180 s each); `timeouts.run: 240`; the rest as `p5.yaml`. The first diagnostic measures them and the implementer adjusts them in a kn-dev PR with the numbers in §9. `timeouts` changes no group hash (C3). | no | spec p5/23 C12; D4 |
| C13 | **Parity v6** (`parity.py --phase 6`). Phase 6's list is not cumulative, so its report is not either: it covers the `target.phase: 6` rows and the visible changes of `specs/p6/`, and links `reports/p5-parity.md` for the rows through Phase 5. Its inputs are every committed `reports/p6-<group>-gate.json`, each checked against its group's current hash, and the mapping frozen once as `reports/p6-acceptance-tests.json` and `p6-acceptance-meta.json` at each exit. A row's state per topology is that of the groups whose entries run its `kn-dev:` tests (`environments.sandboxes`: `sandboxes`; `support.*`: `support`); a row whose group has not exited is `pending` with the group's name, and `--exit` refuses a `pending`, red or untested row. Phases 1–5's reports stay byte-stable. | no | R10 |
| C14 | **Exit, per group.** When a group passed on both topologies in one workflow run, and Q1's Phase 5 condition holds: (1) `verdict.mjs merge --group <name>` writes `reports/p6-<group>-gate.json`; (2) `parity.py --phase 6` regenerates `reports/p6-parity.md`; (3) one kn-dev PR commits them and turns the group's rows green in the inventory, and notes the group in ROADMAP's Phase 6 status and in [`README.md`](README.md)'s status. When the last group exits, that PR also sets README row 11 and ROADMAP's Phase 6 to ✅, records Phase 6's pass in `.claude/docs/gate.md`, and its merge commit is tagged `phase-6`. | no | README → The gate → Exit |
| C15 | **Later inventory rows already exercised by Phase 5 (approved 2026-12-30).** The explicit row list in `specs/p6/phase5-coverage.json` names the late core and UI additions whose cases are in the cumulative Phase 5 list. For each of these rows with no Phase 6 group coverage, parity v6 reads the passing Phase 5 report on the same platform hash as its newest committed Phase 6 group report. It verifies the sealed topology pairs and checked list at the Phase 5 report’s exact tests commit, extracts that commit’s acceptance README mappings, and evaluates every mapped applicable case on both topologies. It records the proof path and tests commit. A missing proof is pending, an absent mapped case is untested, and a missing or failed required case is red. No Phase 6 group result is replaced by this proof. The UI-core mapping requires an applicable mapped case in each of its five named runtime, record-page, chart and control files on every run of both topologies; the earlier published Phase 5 report and mapping remain frozen. | no | R10, Q1; p2/46 C2, C6 |
| C16 | **Documents group (approved 2026-12-30).** Move p6/12, p6/17 and p6/18 part A from `notGated:` to a `documents` group, using `acceptance/automation` and its existing `kn-automation` fixture, selecting `@p6-12\|@p6-17\|@p6-18` (92 discovered cases). The group has no dependency on another group. The separate planned `documents.form-layouts` row (p6/18 part B, generated PDF source for a form template) moves to `later` with no assigned phase. Every built document/form and layout-block case remains required and the seven built document inventory rows must be green. | no | R2, R10, C9; Craig’s 2026-12-30 decision |
| C17 | **Public media group (approved 2026-12-30).** Slice p6/15 joins `public-media`, with `files` as its prerequisite. `acceptance/platform-modules/tests/public-media.spec.ts` uses the disposable native Files fixture, `@p6-15`, 14 discovered cases including three moderator browser cases. Its exit requires the existing paired, matched-platform receipt (C3, C14). The converter's private import authority and production photo rehearsal remain in Phase 7. | no | [p6/15](15-privacy-projections-public-media.md) B1–B9, §6. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| A cumulative Phase 6 list (every Phase 1–5 entry again) | Craig decided per-module groups without Phases 1–5 (README Q3); the Phase 5 gate covers those cases | README → Decisions |
| A gate for 12 (documents) | Initially deferred (Craig, 2026-11-24); the existing document/form group has since joined by Craig’s 2026-12-30 decision (C16). | README → Status |
| Gates for kn-telehealth, kn-analytics, kn-ai, SCIM | Not planned, or no slice in Phase 6 | README → Decisions, Q2; Craig 2026-11-17, 2026-11-19 |
| A per-group list file (`p6-<group>.yaml`) | One list keeps one `KN_PHASE`, one fixture set and one `exclude`, and C3's group hash gives each group independent evidence | D1 |
| A gate against real SES, S3, SNS or a real poller | MinIO, the SNS fixture and the suites' own HMAC sender and poller app stand in (R6) | README design call 11 |
| Re-running the modules' own unit and integration tests in the gate | They run in each module repo's CI at the pinned tag; the gate proves the pinned image black-box | README → Definition of done |

## 5. Open questions

Product and cost calls for Craig, each with a recommendation. Everything else is a design call
(below).

- **Q1. Which Phase 5 pass does a Phase 6 group need?** **Decided (Craig, 2026-11-23): as recommended.** README Q3 says "on a distribution whose
  Phase 5 gate passed". Read literally, the distribution hash must match `reports/p5-gate.json`'s.
  But the phase 6 pin differs from a phase 5 pin by the phase, the two tenant modules, kn-files'
  image and MinIO, none of which the Phase 5 list runs. So a literal reading forces the Phase 5
  pair to run again on the phase 6 pin, or forces the phase 6 pin before the Phase 5 pair.
  *Recommendation:* a group's exit needs a committed `reports/p5-gate.json` with the same
  `platform.commit` and the same digest for every image the Phase 5 stack runs; the modules,
  images and infrastructure only Phase 6 adds may differ. `distribution.py` gets `platform-hash`
  (the commit plus those digests) and C14's exit checks it. Any kn-dev fix between the two gates
  still means a new commit and a new Phase 5 pair. The alternative is the literal hash: then the
  orchestrator pins phase 6 (after this slice is built) before the Phase 5 pair, and both lists run
  on that one pin, with `phase: 5` dispatched for the Phase 5 runs.
- **Q2. The run budget for Phase 6.** **Decided (Craig, 2026-11-23): as recommended.** README Q3 applies Phase 5's budget per module group: up to
  three diagnostic runs, then the pair. With groups in one list, one run proves every group at
  once. *Recommendation:* count runs per dispatch, not per group. Phase 6 gets up to three
  diagnostic runs (each one run per topology, every group), then the pair. A group that fails in
  the pair gets one re-pair of that group alone (`groups: <name>`, C4) without asking; anything
  beyond that asks you. Five groups each with three diagnostics and a pair would be up to 20
  dispatches.

Design calls open to review:

- **D1. Groups in one list, not one list per module.** One list keeps one `KN_PHASE`, one
  fixtures pass and one exclusion set, and `gate.yml`'s phase-to-list rule stays as it is. The
  group hash (C3) gives what separate files would: a group's evidence survives an edit to any other
  group.
- **D2. Core slices get groups of their own.** README → The gate folded the core-slice cases
  (03, 04, 10) into "the module that uses them". But sandboxes and API calls are used without any
  tenant module, by different tenants (README Q1), so binding them to a module would hold a tenant
  back for a module it never uses. Support depends on files (`needs`), as the slice table's
  Depends on column says, so `support` cannot exit without `files`.
- **D3. Select by tag, not by file.** The entries grep the `@p6-NN` tags that `forSlice` already
  writes; C2's two checks make a mis-tagged or ungrouped case fail `counts` on the PR that adds
  it. A file list would need a schema change for tenant-modules' `testDir: "."` and drift when a
  file is added.
- **D4. Diagnostics measure the budget** (C12), as in spec p5/23 D5.
- **D5. kn-alerting's previous version is pinned too.** Its upgrade case (spec p6/01) otherwise
  skips, and a skip fails the gate (R3). Pinning it by tag like any module is cheaper than an
  exclusion and keeps the upgrade path proven against images. With 0.4.0 pinned the
  previous version is 0.3.1, the first release that installs on core (spec p6/02, As built).

## 6. Test map

The black-box result of this slice is the gate: `gate.yml` with phase 6, each group passing on
both topology pairs, merged into `reports/p6-<group>-gate.json`. Its tooling has these tests.

| Rule | Test | Where |
|---|---|---|
| R1, C1 | `acceptance.yml`: `verdict.mjs validate` and `counts` on `p6.yaml` at `KN_PHASE=6`; `list.test.mjs › every committed list validates at its own phase` | kn-dev |
| R2, C2 | `list.test.mjs › an entry without a group, an unknown group, a slice in two groups and a needs cycle are refused`; `counts.test.mjs › a case of an ungrouped slice is refused`, `› a case of another group's slice is refused`, `› a not-gated slice's case is counted apart`; `› lists without groups are unchanged` (p1–p5 fixtures) | kn-dev |
| R4, C3 | `merge.test.mjs › group runs bind by group hash`, `› a new group leaves another group's hash unchanged`, `› an edited entry invalidates its group's report`, `› timeouts change no group hash`, `› a group fails when a needs group failed` | kn-dev |
| C4 | `run.test.mjs › plan --groups keeps the selected groups and their needs in list order`; `scripts/gate_test.sh`: `KN_GATE_GROUPS` refused below phase 6; `gate.yml`'s `groups` input reaches `gate.sh` | kn-dev |
| C5, R5, R6 | `kn/tests/compose.rs › the_phase_six_gate_overlays_publish_no_port_build_nothing_and_read_configs_by_content`, `› the tenant modules run by digest on both topologies`, `› kn_support_has_no_host_entry_in_the_gate` | kn-dev |
| C6 | `conformance.test.mjs › the kn-alerting, kn-support and kn-files targets`; `test_distribution.py › a conformance target's version is the pinned module's`; `compose.rs › the phase 6 conformance twins name no stack service` | kn-dev |
| C7 | `test_distribution.py › pin --phase 6 takes kn-alerting, its previous version and kn-support from the overlays`, `› two module keys may share a repo`, `› env names each module's variable from its key`; `gate_test.sh › the topology job receives every module deploy key` | kn-dev |
| C8 | `acceptance/tenant-modules/kn-alerting/ingest.spec.ts › no Authorization header is 401`, `› an expired machine token is 401`, `› a body over maxBodyBytes is 413 and applies nothing` | Kelta Next suite (black-box) |
| C8 | The five negatives of kn-support's route: `inbound.spec.ts › ses: a bad signature is 403 and records nothing`; `› an unknown mailbox key is 404, and recipients never choose the mailbox`, `› hmac: no header, a bad header, a stale t or a wrong signature is 401`; `› a repeated SNS MessageId is 200 and stores one message`, `› a repeated hmac body is 200 and stores one message`; `› ses: a body that is not an SNS message is 400; over 524288 bytes is 413`; `› tenant A's mailbox key under tenant B's slug is 404`, `› hmac: a signature for the same key under another tenant's slug is 401, with one secret in both` | Kelta Next suite (black-box) |
| C8 | kn-alerting's other negatives: `ingest.spec.ts › another tenant's machine token on this tenant's route is 401`, `› a module's principal token on the ingest route is 403; a machine token without KN_ALERTING__INGEST is 403`, `› a first open sighting is opened with an episode; a repeat is unchanged with the same episode` | Kelta Next suite (black-box) |
| C9 | `counts.test.mjs › a notGated slice moved into a group needs no other group's change` | kn-dev |
| C10, R3, R8 | `env.test.mjs › kn-tenant-modules receives every variable of its README and no other suite's`, `› no kn-tenant-modules case reads an unset optional variable`, `› MinIO's root login is registered before use`; `dockerfile.test.mjs › the image installs every suite a list names`; `run.test.mjs › testDir "." matches the report's rootDir` | kn-dev |
| C11 | `scripts/codeowners.py --check` (CODEOWNERS lists `acceptance/tenant-modules/support/certs/`) | kn-dev |
| R9, R10, C13, C14 | `inventory/gen/test_parity.py › phase 6 reads every group report and checks its hash`, `› a row of an unexited group is pending and refused by --exit`, `› phase 6 covers only phase 6 rows and links p5`, `› phases 1–5 stay byte-stable`; Q1's check: `test_distribution.py › platform-hash ignores Phase 6 additions` | kn-dev |

## 7. Contracts touched

- `acceptance/gate/schema/gate-list.schema.json`: `groups`, `notGated`, a suite's `group`, the
  `fixture` enum's four ids (C2, C10).
- `acceptance/gate/schema/gate-result.schema.json`: a verdict's `groups`, a group report's shape
  (C3).
- `schemas/distribution.schema.json`: unchanged; two module keys may share a `repo` (C7).
- No kn-protocol change.

## 8. Docs to update

- `.claude/docs/gate.md`: groups, `KN_GATE_GROUPS` and the `groups` input, the Phase 6 list,
  per-group evidence; at each exit the group's pass.
- `.claude/docs/stacks.md`: the Phase 6 gate overlays, the tenant modules by digest, the twins.
- `.claude/docs/distribution.md`: the phase 6 modules, two keys of one repo, the deploy keys.
- `.claude/docs/acceptance.md`: `acceptance/tenant-modules` is a gate suite.
- `acceptance/gate/README.md`: gate groups and not-gated slices; `kn-tenant-modules`' variables.
- `acceptance/tenant-modules/README.md`: "No gate list names this suite until spec p6/11" becomes
  the gate's values.
- `acceptance/modules/README.md`: the three new conformance targets.
- `inventory/README.md` → Parity report: parity v6.
- [`README.md`](README.md): row 11, The gate (D2's groups); at each exit the status. ROADMAP's
  Phase 6 status at each exit.

## 9. Build record

The build (2026-11-23, one PR, → As built):

- **Counts.** `verdict.mjs counts --list acceptance/gate/p6.yaml` matches every entry: kn-alerting
  70 (C8's three negatives included), kn-sandboxes-config 28, kn-sandboxes-auth 12, kn-files 28,
  kn-support 107, kn-api-calls 46. The probes: kn-alerting 43 passes (its CI report at v0.2.0, run
  44792758692, kit 0.42.0), kn-support 42 (its CI report at v0.3.0, run 45196803345, kit 0.44.0),
  kn-files 38 (C6; measured here with the kit in process at 8e02ddda, kit 0.44.0, 19 skips).
- **kn-files' 38 is measured in process**, with an in-memory store and a tenant check that always
  agrees. The gate's twin checks the tenant at core and reads the real store settings, so the first
  diagnostic confirms it; a different count there is a list fix, not a product call.
- **Budgets (C12)**: `timeouts.run` 240 and `probe` 900 are Annex A's estimates. The first
  diagnostic measures them.
- **Package access (C7)**: not checked from here (the agent token has no package admin scope). If
  the first diagnostic's pull of `kn-alerting` or `kn-support` is denied, granting kn-dev read
  access to each package is Craig's GitHub UI step, as it was for kn-billing.
- **Not run**: `gate.yml`, `scripts/gate.sh run` and any `distribution.yaml` change (the
  orchestrator pins phase 6 after this merges, C7). Checked locally: the gate tooling's tests,
  `scripts/gate_test.sh`, `scripts/test_*.py`, the parity tests, `docker compose config` of both
  Phase 6 gate stacks with every profile, and `cargo test -p kn --test compose`.

## 10. Still to do

The build, in three kn-dev PRs, each its own security PR where it touches a listed path:

1. **Groups in the runner** (C2–C4, C9's `notGated`): the schema, `validate`, `counts`, `plan
   --groups`, the per-group verdict and merge, `KN_GATE_GROUPS`, `gate.yml`'s `groups` input and
   the two deploy keys (C7). Lists of phases 1–5 unchanged. Security (`.github/`).
2. **The stacks and the runner** (C5–C8, C10, C11): the gate overlays, the twins and target files,
   `distribution.py`'s module keys and `pin --phase 6` (not run against `main`'s file), the runner
   image, `env.sh`, the fixture ids, `run.mjs`'s `testDir`, kn-alerting's three new cases, the
   security path. Security (`.github/security-paths.yaml`).
3. **The list and parity** (C1, C12–C13): `p6.yaml` from Annex A with measured counts,
   `parity.py --phase 6`. It does not pin: the orchestrator pins phase 6 and starts the first
   diagnostic (C7).

### As built (2026-11-23)

Changes from the spec, each the implementer's call:

- **One PR, not three.** §10's three PRs landed as one security PR: every part touches a listed
  path or the gate list the other parts check, and splitting them would have merged runner code no
  list exercises.
- **The group tests live in `acceptance/gate/test/groups.test.mjs`**, not in §6's list, counts,
  merge and run test files: they share one grouped fixture list (`helpers.mjs › groupedList`).
- **An entry's `timeout` is outside its group's hash**, as the list's `timeouts` are (C3): a
  timeout is a budget, not what the cases prove.
- **`AUTH_BASE_URL` stays unset for `kn-tenant-modules`** (C10 lists it), as for `kn-auth`: the
  runner reaches every issuer at its own origin, and on split a base would rewrite the issuers.
- **Q1's check is `parity.py --phase 6 --exit-groups`**, which finds each group report's
  `distribution.yaml` in git history and compares `distribution.py platform-hash` with the one
  `reports/p5-gate.json` was judged on. `parity.yml` therefore checks out full history, runs on a
  change to `acceptance/gate/p*.yaml` or `scripts/distribution.py`, accepts
  `p<n>-<group>-gate.json` from phase 6, and refuses a `p6-gate.json` beside group reports.
- **A conformance target records its module's version** (`moduleVersion` in
  `acceptance/modules/conformance/<key>.json`); `distribution.py check` refuses one that differs
  from the pinned tag, so a pin that moves a module moves its expected outcomes too. kn-files'
  target has none (a native module, pinned by image).
- **`distribution.py`'s default module repo drops a trailing `-previous`**: the key
  `kn-alerting-previous` reads `kelta-io/kn-alerting` without a `repo:` field (C7 allows either).
- **kn-files' twin inputs** (`acceptance/modules/conformance/inputs/kn-files/`) join
  `distribution.py`'s byte-for-byte copy check beside kn-notify's, kn-mcp's and kn-observability's.
- **kn-support's target deselects three kit checks** (`kitArgs: --skip auth.valid
  auth.replayed-jti auth.unknown-kid-refetches`), as its own CI does: its inbound route answers 404
  for a mailbox the kit cannot create, so those checks cannot pass. The kit reports no deselected
  check, so the target still lists every check it reports. `conformance.sh` appends a target's
  `kitArgs`.
- **kn-support's twin gets a files host after all** (C6 says none): `KN_SUPPORT_FILES_HOSTS` is a
  required variable, so it takes the filler its CI uses, `files.example.com:443`, which nothing
  calls.
- **`kn-alerting-previous` is new in `compose/modules.yaml`** (profile `tenant-modules`, port
  8095, `KN_DEV_ALERTING_PREVIOUS_REF` default `v0.1.0`), so the local test stacks run the upgrade
  case as the gate does.
- **`fixtures.sh` waits for the Phase 6 modules**: from `KN_PHASE=6` the default
  `KN_GATE_MODULE_READY` adds kn-alerting's, kn-alerting-previous' and kn-support's `/livez`.
- **specs/p6/04's §3 C1 row is one line again**: it was broken across three, which parity's
  table parser reads as three rows.

### C9's groups (2026-12-08)

One security PR (it changes `.github/workflows/gate.yml` and `distribution.yml`) moved p6/08 and
p6/09 out of `notGated:` into two groups. No earlier group's entries, exclusions or `env` changed,
so their hashes and any report of theirs stay valid (C3).

- **`campaigns`** (p6/08): `kn-campaigns` (`acceptance/tenant-modules`, `--grep @p6-08`, fixture
  `kn-tenant-modules`, 26 cases) and `kn-conformance-campaigns` (`conformance.sh` with
  `TARGETS=kn-campaigns`, 41 passes). Wired as C5–C7 wired kn-support: `kn-campaigns` and its twin
  `kn-campaigns-conformance` by `KN_CAMPAIGNS_IMAGE` in both Phase 6 gate overlays (the twin's build
  is also reset in the Phase 4 gate overlays, as kn-support's is); the twin in `compose/modules.yaml`'s
  `conformance` profile, naming no stack service; `fixtures.sh` waits for its `/livez` from phase 6;
  `env.sh` maps `kn-conformance-campaigns` as the other targets; `gate.yml` and `distribution.yml`
  pass `KN_CAMPAIGNS_DEPLOY_KEY` (the secret exists since 2026-11-24). The target file
  `acceptance/modules/conformance/kn-campaigns.json` takes kn-campaigns' own conformance report at
  `v0.1.1` (run 48100376536, kit 0.45.0: 40 passed, 17 skipped), with `version.ui` (skipped, "no
  UI") read as `version.no-ui` (passed), the name the gate's kit reports (spec p4/16 C11), so 41
  passes and 16 skips; its inputs are kn-campaigns' `kn-conformance.json` at `v0.1.1`. `pin --phase 6`
  finds the module from the overlays (`--module kn-campaigns=v0.1.1`, repo `kelta-io/kn-campaigns`
  by default); the pin stays the orchestrator's step (C7). The group was added against `v0.1.0`
  (run 45322748800, the same outcomes), which cannot be installed (below); `v0.1.1` (2026-12-08)
  drops the colliding `inverseName`, and the target file, `KN_DEV_CAMPAIGNS_REF`'s default and
  `conformance.test.mjs` moved to it in a follow-up PR. The v0.1.2 release (2027-01-01) corrects the
  typed identifier compatibility and installation contract. Its release-commit conformance report (run
  53166349229, kit 0.48.1) records 41 passes and 26 declared skips; the canonical request fixture is
  unchanged. The pin, catalog, local compose reference and target test now use v0.1.2.
- **`bulk-jobs`** (p6/09): `kn-bulk-jobs` (`acceptance/automation`, `--grep @p6-09`, fixture
  `kn-automation`, 36 cases). C9 named `acceptance/api`; the cases are in `acceptance/automation`
  (spec p6/09 §6), so the entry is there. Nothing else changes: core serves bulk jobs on both
  topologies.
- **Counts**: `verdict.mjs counts` matches all twelve entries.
- **Checked locally**: `verdict.mjs validate` and `counts`; the gate tooling's tests in a Linux
  container (no failure that `main` does not have in the same container); `scripts/gate_test.sh`;
  `cargo test -p kn --test compose` (45 passed); `distribution.py check` against a scratch phase 6
  pin at `33bad0a5` (never committed).
- **Local runs** (2026-12-08, `gate.sh pair` from a Linux container on an arm64 Mac, the amd64 images
  emulated; a scratch phase 6 pin at `33bad0a5`, never committed; local runs are evidence, never a
  gate pass, `.claude/docs/gate.md`):
  - **At the pin, kn-campaigns v0.1.0** (all-in-one, run 1): `kn-conformance-campaigns` passed (41);
    `kn-campaigns` failed at install, so its 25 other cases did not run: v0.1.0's package names
    `kn_campaigns_recipients.send`'s inverse `recipients`, a field `kn_campaigns_sends` already has
    (spec p6/08, Status). `kn-bulk-jobs` failed 6 of 36 cases, all of them the cases' own drift (spec
    p6/09 §1); this PR corrects them.
  - **With the cases corrected and a local kn-campaigns image** (v0.1.0 without that one
    `inverseName`, `KN_GATE_LOCAL_IMAGES=1`, every other image the pin's): split pair, two runs in a
    row passed, 103 of 103 gate cases each (`kn-campaigns` 26, `kn-conformance-campaigns` 41,
    `kn-bulk-jobs` 36); all-in-one pair likewise, two runs in a row passed, 103 of 103 each. Two cases of `kn-campaigns` were corrected on the way (spec
    p6/08, Gate suites).
  - **A core defect the fixtures meet** (not this PR's): on the all-in-one stack's two kn pods, a
    platform-scope `PATCH /api/admin/setting-values/{id}` of `identity.clients` reached both pods'
    kn-identity at once (`clients.changed` within 5 ms), yet `GET /api/admin/settings/identity.clients`
    on the pod that did not take the write still answered the old list 2.5 s later. The fixtures'
    `acceptance/platform/identity-refresh-client.sh` writes back what it reads, so when its read
    lands there it drops every gate client and the next sign-in fails (`kn-gate-tokens`, authorize
    `400`). Three of the five local all-in-one runs without a workaround failed in the fixtures this way. The
    runs above used a local, uncommitted change to that script (base the write on the stored
    `setting-values` row); a core fix (rule 3) is its own change.

## Annex A — draft `acceptance/gate/p6.yaml`

The counts are measured on `3febdc50` (§1), except `alerting`'s, which C8 raises to 70, and the
probe counts, which the target files of C6 fix.

```yaml
# The Phase 6 gate cases (kn-dev spec p6/11, C1). Not cumulative (spec README Q3): the Phase 6
# slices' cases only, each in one gate group, judged and reported per group (C3). Read by
# scripts/gate.sh (KN_GATE_PHASE=6, KN_GATE_GROUPS) through `verdict.mjs plan` and by verdict.mjs.
# The rules are p1.yaml's (R1–R5); a case of a not-gated slice or a later phase is out by rule.
schema: 1
phase: 6
topologies: [all-in-one, split]
env: { KN_PHASE: "6" }
groups:
  alerting:  { slices: [p6/01, p6/02], needs: [], why: "kn-alerting: watches, ingest, dispatch" }
  sandboxes: { slices: [p6/03], needs: [], why: "sandboxes (core)" }
  files:     { slices: [p6/04], needs: [], why: "kn-files: attachments" }
  support:   { slices: [p6/05, p6/06, p6/07], needs: [files], why: "kn-support: inbound, console, SLA and auto-reply" }
  api-calls: { slices: [p6/10], needs: [], why: "API calls (core)" }
notGated:
  - { slice: p6/08, why: "kn-campaigns is built (spec p6/08, kn-campaigns v0.1.0) and is not gated yet: its `campaigns` group comes with spec p6/11 C9" }
  - { slice: p6/09, why: "bulk record jobs are built (spec p6/09, kn-dev #819) and are not gated yet: a group for them comes with spec p6/11 C9" }
suites:
  - { id: kn-alerting, group: alerting, dir: acceptance/tenant-modules, testDir: ".", fixture: kn-tenant-modules, grep: "@p6-01|@p6-02", cases: 70, timeout: 3600 }
  - { id: kn-conformance-alerting, group: alerting, dir: acceptance/modules, env: { TARGETS: kn-alerting }, probes: { conformance.sh: 43 } }
  - { id: kn-sandboxes-config, group: sandboxes, dir: acceptance/config, fixture: kn-config, grep: "@p6-03", cases: 28, timeout: 1800 }
  - { id: kn-sandboxes-auth, group: sandboxes, dir: acceptance/auth, fixture: kn-auth, grep: "@p6-03", cases: 12, timeout: 1800 }
  - { id: kn-files, group: files, dir: acceptance/platform-modules, fixture: kn-platform-modules, grep: "@p6-04", cases: 28, timeout: 1800 }
  - { id: kn-conformance-files, group: files, dir: acceptance/modules, probes: { conformance-files.sh: 1 }, topologies: [split] }   # count: C6
  - { id: kn-support, group: support, dir: acceptance/tenant-modules, testDir: ".", fixture: kn-tenant-modules, grep: "@p6-05|@p6-06|@p6-07", cases: 107, timeout: 3600 }
  - { id: kn-conformance-support, group: support, dir: acceptance/modules, env: { TARGETS: kn-support }, probes: { conformance.sh: 42 } }
  - { id: kn-api-calls, group: api-calls, dir: acceptance/automation, fixture: kn-automation, grep: "@p6-10", cases: 46, timeout: 1800 }
exclude:
  - case: "acceptance/modules/conformance-files.sh › *"
    topologies: [all-in-one]
    why: "kn-files' conformance twin reads core's internal API, which the all-in-one stack keeps on kn's loopback (spec p5/23 C9)"
timeouts:
  run: 240                             # C12: the first diagnostic measures it
  job: 72000
  preflight: 300
  pull: 900
  build: 1200
  leftover: 300
  up: 900
  digests: 120
  fixtures: 1200
  probe: 900
  verdict: 120
  scan: 900
  teardown: 300
  report: 900
```
