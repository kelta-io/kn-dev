# P5.23 — The Phase 5 gate: the cumulative list, the Phase 5 stacks, OIDF, conformance and smoke probes, parity v5

> **Status:** ✅ Built; formal exit passed 2026-12-30. [Workflow 52630593919](https://github.com/kelta-io/kn-dev/actions/runs/52630593919)
> passed all-in-one 3,207/3,207 twice and split 3,309/3,309 twice, with sealed fixture,
> digest, secret-scan and cleanup checks on every run. [Gate evidence](../../reports/p5-gate.json)
> and [parity](../../reports/p5-parity.md) record C14, including the first paired proof of
> Phases 3 and 4. Tests commit `507a2290b13a84b143469cc8d0b2f11b7dcebd90`, platform commit `7636097f4b41756c448a4d54a7d764f032c35838`,
> distribution SHA-256 `cbba826215cd53ce6db09caca43e9aae5186b6eaac10d0e2d4394559969f9c3f` and Phase 5 platform hash `1fbf89f94b4c1f2dc880047a96a59e222db8ff26d1e574b1b61c307f0eee192d`.
>
> **Earlier implementation:** Spec drafted 2026-11-19. Approved as written under Craig's instruction of
> 2026-11-17 ("approve everything and continue on the plan"); Craig answered Q1–Q3 (§5) on
> 2026-11-19 with the recommendations. §10 PR 1 (split wiring) merged as kn-dev #686, PR 2
> (runner and list) as #687, PR 3 (probes) as #688. The diagnostic 1 fix for the OIDF probe
> (D2's decision, #722) adds one security path, `compose/oidf/` (the TLS front's test-only CA and
> leaf). The gate diagnostics and paired exit followed (§10 PR 4 and PR 5, C14).
> **Historical exit recheck (2026-12-25):** the current green platform `fd39cc7c` was pinned by #1142
> (`distribution.yaml`, phase 9). The [initial Phase 5 pair](https://github.com/kelta-io/kn-dev/actions/runs/51803457559)
> stopped on all-in-one during fixture sign-in after the refresh-client helper removed the registered gate clients.
> #1144 fixed that fixture and added a regression test. The [retried pair](https://github.com/kelta-io/kn-dev/actions/runs/51806211341),
> tests commit `88a293bc5753d54197d2bf3ea59c81959e4f17ad`, passed preflight and the refresh-client setup on both topologies,
> then failed in tenant-user fixture setup after the kn-mcp install. Split received 503 reading the Standard User profile
> (core logged `authorization is converging`); all-in-one received 503 creating the connected-app delegate profile.
> No acceptance suite ran in either topology of that retry, and no passing pair was produced.
> The subsequent repairs and the passing 2026-12-30 pair resolved that exit blocker.
> **Not a security slice as specced:** this PR touches `specs/` only. The build (§10) is planned to
> change no path in [`.github/security-paths.yaml`](../../.github/security-paths.yaml). It reads
> `kn-identity/conformance/` (pins, plan config, accepted warnings, expected skips) and
> `kn-mcp/crates/kn-mcp/kn-conformance.json` in place and never edits them. It also feeds the
> committed test-only certificates of `compose/keycloak/`, `compose/mailpit-relay/` and
> `compose/lgtm/` to the gate stacks by content, without changing them. Any build PR that does
> change a listed path, for example an accepted OIDF warning or a fix to a defect the gate finds
> in kn-identity, kn-edge or kn-core's authz, is a security PR, and its body names the paths.
> **Repos:** kn-dev only (`acceptance/gate/`, `acceptance/auth/`, `acceptance/platform-modules/`,
> `acceptance/modules/`, `acceptance/identity/`, `scripts/gate.sh`, `scripts/distribution.py`,
> the Phase 5 compose overlays and `compose/`, `distribution.yaml`, `reports/`,
> `inventory/gen/parity.py`) · **Extractor session:** the p5/23 extractor session, 2026-11-19 ·
> **Implementer session:** the p5/23 implementer session, from 2026-11-19
> **Reference:** Kelta Next only: kn-dev `260643b5` (the runner of specs p2/39, p3/16 and p4/15 as
> built, [`README.md`](README.md) → The gate, specs p5/01–p5/22). Today's Kelta has no gate, so
> this spec reads nothing there.

## 1. Scope

Inventory rows: none of its own. The gate turns green the 45 `target.phase: 5` rows of
`inventory/features.yaml`, and with them the Phase 3 and Phase 4 rows that no gate has passed yet.

This is the Phase 5 gate (ROADMAP → Phase 5; [`README.md`](README.md) → The gate). Every Phase 1–4
suite runs again, plus `acceptance/auth/` and `acceptance/platform-modules/`. The probes run too:
the OIDF plans against the gate stack's issuer, `kn-conformance` against kn-mcp and
kn-observability, and a kn-cli and an MCP smoke. Both topologies must pass twice in a row from
fresh volumes, on one pinned `distribution.yaml` and one kn-dev commit. Then come
`reports/p5-gate.json`, `reports/p5-parity.md` and the tag `phase-5`.

**No gate has passed since Phase 2.** Craig closed Phase 3 on 2026-11-12 without a passing gate
run (spec p3/16 §9), and Phase 4 on 2026-11-15 the same way (`docs/history.md` → Phase 4: run
43779487588 was "the last gate run I am allowing"). There is no `reports/p3-*` or `reports/p4-*`.
This gate is therefore the first passing proof of every Phase 3, 4 and 5 case. Parity v5 is the
first report in which the Phase 3 and 4 rows can be green.

The slice adds what Phase 5 needs and reuses the phase-generic runner. It changes no product
behaviour and asserts nothing new: its Playwright cases are the slices' own. The only new
assertions are the probes' (C8–C11), and each checks a job the README's gate names.

The gate run starts when slices 01–22 are ✅ Built and their images pinned (README → Order and
waves, wave 6). They are all merged as of 2026-11-19 (#679, #681, #682). A run before that is a
diagnostic.

### Terms

The terms of specs p3/16 and p4/15 apply: gate list, test overlay, gate overlay, run budget,
module service, fixture proxy and conformance probe. This spec adds these:

| Term | Meaning |
|---|---|
| Phase 5 gate overlay | `compose/overlays/p5.gate.yaml` (all-in-one) or `compose/overlays/split.p5.gate.yaml` (split), `x-kn-phase: 5`. `distribution.py stack-files` appends it last. |
| content variable | A `KN_GATE_*` variable that carries a committed file's bytes to a compose `configs:` entry (`environment:` source). The gate's daemon cannot see the checkout (stacks.md → Gate stacks). |
| OIDF probe | `acceptance/identity/oidf.sh`: the OpenID Foundation suite's three plans against tenant A's issuer in the gate stack (C8). |
| smoke probe | `acceptance/platform-modules/cli-smoke.sh` or `mcp-smoke.sh`: one real client, end to end, against the gate stack (C10, C11). |

### Current state (kn-dev `260643b5`)

These already carry over to phase 5:

- **`distribution.yaml` is `phase: 5`.** It pins `kn-mcp`, `kn-observability` and `kn-cli` (with
  each CLI file's SHA-256 and size, spec p5/19 C23) as images. `keycloak`, `lgtm` and
  `mailpit-relay` are pinned by digest as infrastructure.
- **`distribution.py stack-files <topology> --phase 5`** already layers `compose/overlays/p5.yaml`,
  `compose/overlays/split.p5.yaml` (split) and `compose/overlays/{,split.}p5.test.yaml` after the Phase 4 gate
  overlay. It would append a Phase 5 gate overlay last, and skips it silently while none exists.
- **The Phase 5 test overlays.** Both include `compose/keycloak.yaml` and `compose/lgtm.yaml` and
  point every platform service's OTLP at `http://lgtm:4318`. The all-in-one overlay also includes
  `compose/mailpit-relay.yaml` and maps `sns-fixture` to the host.
- **kn-mcp and kn-observability run inside `kn`** (`kn/src/serve.rs` → `services()`), so the
  all-in-one stack already serves them.
- **`fixtures.sh` with `KN_PHASE >= 5`** creates the relay tenant `gate-relay`. It allows egress to
  `mailpit-relay:587`, `keycloak:8443` and `sns-fixture:8444`, and sets the SES feedback
  certificate hosts and subjects. It installs or upgrades kn-mcp in tenant A, and skips that on
  split while no kn-mcp version is listed there.
- **`env.sh kn-platform-modules`** exists, with the relay cases' variables only (spec p5/12).
- **`verdict.mjs resolve`** leaves out a case tagged for a later phase's slice. Neither Phase 5
  suite has one: every case is `forSlice('p5/NN')`.
- **`parity.py --phase n`** and `gate.yml` take any committed phase.
- **The OIDF plans** run nightly in `identity-conformance.yml`, against a harness build of
  kn-identity (`kn-identity/conformance/run.sh`). The suite is 5.3.4, pinned in
  `kn-identity/conformance/pins.env`, and takes about 3.5 minutes. The plans are
  `oidcc-basic-certification-test-plan` (discovery, static clients),
  `oidcc-rp-initiated-logout-certification-test-plan` (code) and
  `oidcc-config-certification-test-plan`. `summarize.py` judges them.

These are missing:

1. **`acceptance/gate/p5.yaml` does not exist.** Every push that changes `distribution.yaml`
   since the phase 5 pin fails `gate.yml`'s `plan` job with "complete checked gate list is not
   available": runs 44432177005, 44247558617, 44148011063 and earlier.
2. **No Phase 5 gate overlay.** The Phase 5 test overlays come after the Phase 4 gate overlay, so
   two things come back in the gate stack. One is host ports: `keycloak`
   (`127.0.0.1:${KN_DEV_KEYCLOAK_PORT:-8443}`) and `mailpit-relay` (`…:8026`). The other is
   file-sourced configs that the gate's daemon cannot read: `keycloak-cert`, `keycloak-key`,
   `lgtm-tempo`, `mailpit-relay-cert`, `mailpit-relay-key` and `mailpit-relay-auth`. All-in-one
   also gets `kn.extra_hosts: sns-fixture:host-gateway` back.
3. **The split stack lacks Phase 5 services.** `compose/overlays/split.p5.yaml` has no `kn-mcp` and no
   `kn-observability`: no `KN_MCP_IMAGE`, no `KN_OBSERVABILITY_IMAGE`, no migrate one-shots and no
   `KN_NATIVE_MODULE_URLS` entries. That wiring waited for the image pins (spec p5/14 design call
   18; stacks.md → Phase 5), which now exist. `compose/overlays/split.p5.test.yaml` has no
   `mailpit-relay`, no CA bundle on `kn-notify` (spec p5/12 D13) and no `sns-fixture` route for
   `kn-notify` (spec p5/13 D18).
4. **The runner.** `gate.sh` has no `KN_PHASE >= 5` branch: no `sns-fixture` alias, no in-network
   `KEYCLOAK_URL` or `RELAY_MAILPIT_URL`, and no content variables for the Phase 5 configs.
   `env.sh` has no `kn-auth` mapping, and `kn-platform-modules` lacks the variables of slices
   13–22. The runner image (`acceptance/gate/Dockerfile`) installs neither Phase 5 suite.
5. **No probe.** No OIDF probe runs against a gate stack. `conformance.sh` has no kn-mcp or
   kn-observability target (only `conformance-stub`, `conformance-stub-wasm` and `kn-billing`, plus
   `conformance-notify.sh`). There is no CLI or MCP smoke: `kn-cli/scripts/smoke.sh` is CI's
   binary check (`version`, `auth status`, `api` with no session), not a stack probe.
6. **Phase 4's open failures.** Run 44020797443 (phase 4, `bfd00863`, one run per topology, spec
   ops/monorepo T12) failed 27 cases on all-in-one and 30 on split. They are the same failures as
   in run 43779487588. This gate re-runs them all (D6).

## 2. Behavior to keep

Spec p4/15's R1–R10 hold, read at phase 5:

| # | Rule | Source |
|---|---|---|
| R1 | Phase 5 selects `acceptance/gate/p5.yaml` and sets `KN_PHASE=5` everywhere. A set `KN_SLICES` is refused, and every command and report uses phase 5. | spec p4/15 R1 |
| R2 | The list holds every Phase 1–4 entry again and every Phase 5 case. No missing suite, fixture, stand-in or probe is skipped silently. A case tagged `forSlice('p6/…')` or later is out by rule. Any other exclusion needs Craig. | spec p4/15 R2; README → The gate |
| R3 | Cases resolve before the run, and the list's counts are checked. A run fails on any case that is missing, skipped, failed, timed out, interrupted, flaky or retried. It also fails on a probe's `FAIL` or `SKIP` line or a wrong `PASS` count. Runs use `--retries=0`. A Phase 5 case that skips for a missing optional variable is a skip, so the gate sets every optional variable both suites read (C3). | spec p4/15 R3; spec p5/08 §8, M12 |
| R4 | A topology passes after two consecutive passing runs in one job attempt, each from fresh volumes and fixtures. Both topologies must pass on one distribution hash and one kn-dev commit, except the expressly proved split-only binding in R4a. | spec p4/15 R4 |
| R4a | For Phase 5 only, an official consecutive all-in-one pair from an earlier completed failed dispatch may bind to a new split pair after a canonical split-only fixture correction. The earlier all-in-one job must have succeeded and its split job failed. The source proof requires the earlier tests commit to be an ancestor of the target, identical distribution and gate-list bytes, and a nonempty diff consisting solely of regular-file modifications to `acceptance/modules/conformance/inputs/kn-mcp.json` or `kn-observability.json`. Each modified file must exactly equal its native module's canonical `kn-conformance.json` at the target commit, and the checked list must still declare `kn-conformance-p5` exclusively for split. The merged report preserves all four original sealed run verdicts, their respective tests commits, workflow run and attempt identities, and the verified source proof. The new split job must pass both consecutive fresh runs at the target commit. | Craig's approved split-only evidence-binding amendment, 2027-01-01 |
| R5 | Every image is pulled by digest, and every running container's digest is checked before the fixtures. This covers Keycloak, LGTM, the relay stand-in, the OIDF suite's containers, kn-mcp's and kn-observability's images and their conformance twins. | spec p4/15 R5 |
| R6 | Both topologies keep their origins, keys, test overrides and the gate layout with no host port. No test mail, federation call, telemetry export, OIDF request or SNS fetch leaves the stack. | spec p4/15 R6; README design call 11 |
| R7 | Runs are isolated, every path tears down, and every step is bounded. | spec p4/15 R7 |
| R8 | Run secrets stay private and are scanned out of every retained file. This covers connected-app client secrets, delegated and portal tokens, magic-link and recovery codes, TOTP secrets and recovery codes, PATs the CLI stores, and the OIDF clients' secrets. | spec p4/15 R8 |
| R9 | Artifacts and reports are named `p5-gate-*`, `reports/p5-gate.json` and `reports/p5-parity.md`. The Phase 1 and 2 reports stay reproducible. | spec p4/15 R9 |
| R10 | Parity v5 covers every row with `target.phase <= 5`, the Phase 3 and 4 rows included, and the visible deliberate changes of specs p1–p5. Phase 5 closes only when both pairs pass, the reports are committed, and no row is red or untested. | spec p4/15 R10 |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **The gate list `acceptance/gate/p5.yaml`**: `schema: 1`, `phase: 5`, `topologies: [all-in-one, split]`, `env: { KN_PHASE: "5" }`. It holds every entry of `p4.yaml` in order, with counts measured at `KN_PHASE=5`; these equal `p4.yaml`'s on `260643b5`. After them come `kn-auth`, `kn-platform-modules`, the conformance probe's new targets (C9), and the OIDF and smoke probes (C8, C10, C11). `exclude` is `p4.yaml`'s; there is no new exclusion. The draft is Annex A, with every Playwright count measured. It is committed in the build PR that also lands C2–C7: before then, `env.test.mjs` and `dockerfile.test.mjs` would fail on the suites it names, and every distribution push would start a gate run whose Phase 5 cases cannot pass (Q1). | no | R2; README → The gate |
| C2 | **The Phase 5 suites join the runner.** The runner image runs `npm ci` for `acceptance/auth` and `acceptance/platform-modules`. `dockerfile.test.mjs › the image installs every suite a list names` requires it once `p5.yaml` names them. | no | R2 |
| C3 | **`env.sh` maps both suites with every optional variable set**, so no case skips (R3). **`kn-auth`:** `API_BASE_URL`, `OIDC_ISSUER`, `AUTH_BASE_URL` (tenant A); `admin_a`, `member`, `tenant_b` (`TENANT_B_ISSUER`, `TENANT_B_API_BASE_URL`, `TENANT_B_TOKEN`) and `platform` (`PLATFORM_BASE_URL`, `PLATFORM_TOKEN`); `OIDC_USERNAME`/`OIDC_PASSWORD` (tenant A's admin); `OIDC_CLIENT_ID`/`OIDC_REDIRECT_URI` (the shell's platform client); `MAILPIT_URL` (from `gate.sh`); `ALLOW_MUTATION=1`; and the module fixture's variables, as for `kn-modules`. Three fixture users are needed. `CUSTOMIZER_TOKEN` is a user with `CUSTOMIZE_APPLICATION` and without `MANAGE_USERS` (spec p5/02). `DELEGATE_TOKEN` is a user with `MANAGE_CONNECTED_APPS` and no grant on the cases' scratch collections (spec p5/08). `SESSION_TOKEN`/`SESSION_CLIENT_ID` is a disposable user, minted last, whom the case deactivates (spec p5/01). There are also `KEYCLOAK_URL=https://keycloak:8443`, `KEYCLOAK_ISSUER_ORIGIN=https://keycloak:8443`, `KEYCLOAK_ADMIN=admin`, `KEYCLOAK_ADMIN_PASSWORD` (the test-only literal of `compose/keycloak.yaml`) and `GRANT_HOLDER_EMAIL`. `NODE_EXTRA_CA_CERTS` is the test CA bundle, written by content to the runner's tmpfs, never `AUTH_INSECURE_TLS`. **`kn-platform-modules`** keeps today's relay variables and adds `PLATFORM_BASE_URL`, `PLATFORM_TOKEN`, `MEMBER_TOKEN`, `TENANT_B_BASE_URL`, `TENANT_B_TOKEN` and `API_TOKEN`. It also adds `OIDC_ISSUER_BASE`, the stack's `KELTA_AUTH_ISSUER_URI`: `http://localhost:8080/auth` on all-in-one and `http://auth.app.localhost:8080` on split. `KN_CLI_PINNED_FILES` is `distribution.py get images.kn-cli.files`, passed by content because the runner has no distribution checkout. `RELAY_MAILPIT_URL=http://mailpit-relay:8025`, `SNS_FIXTURE_HOST=sns-fixture` and `SNS_FIXTURE_BIND=0.0.0.0` come last. Each new fixture user's password and tokens are registered in the run's secret inventory before they are printed or sent. `env.test.mjs` gets one case per suite: it receives these variables and no other suite's. | no | R2, R3, R8; specs p5/01 X4, p5/08 §8, p5/12, p5/13 Annex B, p5/14 C22, p5/19 |
| C4 | **The runner reaches what Phase 5 adds.** From phase 5, `gate.sh` starts the runner with `--network-alias sns-fixture`. The SNS fixture listens inside the suite's worker on 8444, so kn-notify reaches it on the stack's network (spec p5/13 D18). `gate.sh` also exports `KEYCLOAK_URL`, `RELAY_MAILPIT_URL` and the content variables of C6, and forwards the test CA bundle to the runner (it already reads it from phase 4). Below phase 5 it sets none of these. In the gate, the module fixture (`module-fixture:8443` on the runner) and Keycloak (`keycloak:8443`, its own container) are different hosts. So spec p5/01's local port clash and `KN_DEV_KEYCLOAK_PORT=8445` do not apply. The CLI's loopback redirect (`127.0.0.1:<port>`, spec p5/19) needs nothing new: the CLI and Chromium both run in the runner. | no | specs p5/06 §9 ("slice p5/23 wires `gate.sh`"), p5/13 D18 |
| C5 | **The split stack runs kn-mcp and kn-observability.** `compose/overlays/split.p5.yaml` adds `kn-mcp` (`KN_MCP_IMAGE`, port 8081, `KN_MODULE_API_BASE: http://kn-edge:8080`, `KN_MODULE_ISSUER`) with its `kn-mcp-migrate` one-shot. It adds `kn-observability` (`KN_OBSERVABILITY_IMAGE`) the same way, with its OTLP endpoint. On both `kn-core` replicas, `KN_NATIVE_MODULE_URLS` names `kn-notify`, `kn-mcp` and `kn-observability`. `compose/overlays/split.p5.test.yaml` includes `compose/mailpit-relay.yaml`, mounts the CA bundle on `kn-notify` (spec p5/12 D13) and points every new service's OTLP at `lgtm`. `fixtures.sh` then stops skipping the kn-mcp install on split. `distribution.py pin --phase 5` discovers the two images from these variables, as it does for kn-billing (spec p4/15 C5). `kn/tests/compose.rs` asserts that both topologies serve the same native modules and that `KN_NOTIFY_INTERNAL_URL` is set on no service. | yes (operators) | specs p5/14 design call 18, p5/17 C32, p5/12 D13; README → Platform modules ("the split stack runs each one's image") |
| C6 | **The Phase 5 gate overlays** `compose/overlays/p5.gate.yaml` and `compose/overlays/split.p5.gate.yaml`. Each sets `ports: !reset []` on `keycloak` and, where present, on `mailpit-relay`. Each moves every file-sourced Phase 5 config to a content variable: `keycloak-cert`, `keycloak-key` (`KN_GATE_KEYCLOAK_CERT`, `KN_GATE_KEYCLOAK_KEY`), `lgtm-tempo` (`KN_GATE_LGTM_TEMPO`), `mailpit-relay-cert`, `mailpit-relay-key` and `mailpit-relay-auth` (`KN_GATE_RELAY_*`). The all-in-one overlay resets `kn.extra_hosts` (the runner is `sns-fixture`, C4). The split overlay gives `kn-notify` no host entry: it resolves the runner's alias. Both run the OIDF suite's containers (C8) and the conformance twins (C9) from pinned images, with `build: !reset null` and no port. `gate.sh` reads each file into its variable from phase 5, as it does for `KN_GATE_TEST_CA_BUNDLE`. The test-only key is a committed test file, not a run secret. `kn/tests/compose.rs` asserts three things: no Phase 5 gate stack publishes a port, every Phase 5 config there has an `environment:` source, and nothing builds. | no | R5, R6; stacks.md → Gate stacks |
| C7 | **Phase 5 fixtures are complete before the suites run.** `fixtures.sh` with `KN_PHASE >= 5` creates C3's three users and the OIDF probe's two confidential connected apps (C8), and sets the kn-observability backend settings: `observability.traces.query-url=http://lgtm:3200`, `.logs.query-url=http://lgtm:3100`, `.metrics.query-url=http://lgtm:9090` (specs p5/17, p5/18). It waits for Keycloak's `/health/ready` and LGTM's three readiness paths, and on split for kn-mcp's and kn-observability's `/livez`, before the first fixture. A missing stand-in then fails `fixtures`, not case after case. `test/fixtures.test.mjs` covers the users, the apps, the settings and the wait. | no | R2; spec p4/15 C8's rule |
| C8 | **The OIDF probe** `acceptance/identity/oidf.sh` runs spec p1/09a's three plans against tenant A's issuer in the gate stack, and only there. The suite's server, nginx and mongo run as one-shot services of a new `compose/oidf.yaml` (`x-kn-phase: 5`, profile `oidf`), at `pins.env`'s digests. Both gate overlays clear the profile. `distribution.py` pins them as infrastructure, and the run's digest check covers them. They share the runner's network namespace (`network_mode: container:<runner>`). Through `loopback.mjs` they therefore reach the issuer at its own URL, so `iss` and discovery match what the shell and the suites see. *Amended 2026-11-19 (D2's decision):* the plans run against tenant A's issuer at a twin of the stack's edge and identity with the https issuer base `https://op.conformance.test` (plus the stack's issuer path), behind `compose/oidf.yaml`'s TLS front `oidf-front`; `env.sh` maps `kn-oidf` to that issuer, the services the twin copies and the front's test-only CA. The two static clients are confidential connected apps of tenant A (spec p5/08) that `fixtures.sh` creates, with the suite's redirect and post-logout URIs. Their secrets go into the run's secret inventory. The test user is tenant A's admin. The probe takes `plan-config.json`, `accepted-warnings.json`, `expected-skips.json` and `summarize.py` from `kn-identity/conformance/` as they are. It prints one `PASS <plan> › <module>` line for each module that summarize passes (PASSED, or REVIEW). An expected skip prints `INFO`. Every other outcome prints `FAIL`: a FAILURE, a WARNING not accepted by name, an unexpected skip, a module the plan should run but did not, or a config module that is not PASSED. The count is the sum of the expected passes: 43 on the 2026-11-01 numbers (basic 31: 23 PASSED, 4 REVIEW and the 4 modules whose WARNINGs were fixed; logout 11; config 1). The first diagnostic run confirms it. It runs on both topologies. A probe entry has no timeout of its own, so the list's `timeouts.probe` rises from 600 to 2400 s: the plans take about 3.5 minutes, and the nightly bounds each at 1500 s. `env.sh` maps `kn-oidf` to tenant A's issuer, the apps' ids and the compose command. No formal certification (README Q4). | no | README → The gate; ROADMAP Phase 5 gate ("OIDF conformance … run against the gate stack"); spec p1/09a Q2; D2 |
| C9 | **`kn-conformance` against kn-mcp and kn-observability.** `compose/modules.yaml`'s `conformance` profile gains `kn-mcp-conformance` and `kn-observability-conformance`: twins from `KN_MCP_IMAGE` and `KN_OBSERVABILITY_IMAGE` that trust the kit's issuer (`http://kn-conformance:9000/api/modules`) and name no stack service. They follow spec p4/15's twin pattern. The kn-observability twin names no telemetry backend; its checks are routing, auth and lifecycle. `conformance.sh` gains the targets `kn-mcp` and `kn-observability` as `--native` runs, each with fixtures `acceptance/modules/conformance/<target>.json`. Those list every check the kit reports, each `passed` or `skipped` with a reason. The manifest is a copy of the module's `kn-module.json` under `inputs/<target>/`. `distribution.py check` refuses a copy whose version is not the pinned image's, as for kn-notify (spec p4/15 §9). The `kn-conformance` entry's count rises by the two targets' expected passes. If a twin turns out to need core's internal API, its target goes split only, beside `kn-conformance-notify`, with a reasoned exclusion on all-in-one, and §9 records why. | no | README → The gate ("`kn-conformance` against kn-mcp and kn-observability"); spec p5/14 C23 (the in-process run is CI's, not the gate's) |
| C10 | **The CLI smoke** `acceptance/platform-modules/cli-smoke.sh`. The test cases call a CLI built from this checkout; this probe uses the pinned binary. It fetches `kelta-linux-x64` from the stack's `kn-cli` service through the edge (`/cli/…`, spec p5/19) and checks its SHA-256 and size against `KN_CLI_PINNED_FILES`. It signs in with `auth login --with-token` (a PAT minted by `env.sh` and registered as a secret), with `KN_CREDENTIAL_STORE=file` and its own `HOME` on the tmpfs. Then it runs one read command of each group: `config <type> list` (spec p5/20), `records list`, `flow-runs list` and `audit list` (spec p5/21), and `docs` (spec p5/22). Last it runs `auth logout`. It prints one `PASS` line per step: 8. A non-zero exit, a non-JSON `--json` answer or a missing field prints `FAIL`. | no | README → The gate ("the pinned binary signs in, then runs a command of each kind"); ROADMAP ("`kn-cli` … smoke against Kelta Next"); spec p5/21 ("the CLI smoke probe of slice 23 runs one command of each group") |
| C11 | **The MCP smoke** `acceptance/platform-modules/mcp-smoke.sh`. A real MCP client runs over Streamable HTTP against tenant A's kn-mcp route (revision 2025-11-25, spec p5/14): the official TypeScript SDK `@modelcontextprotocol/sdk`, pinned in the suite's lockfile, through a small node script. Its steps are: `initialize`; `tools/list` (it holds the record tools); `tools/call` of a read tool; and `resources/list`. Then, with a disposable tenant A user's token, a `tools/call` succeeds through the delegated token. The platform admin suspends that user. A second `tools/call` is refused (spec p5/01: the user's revocation ends the delegation). It prints one `PASS` per step: 6. The disposable user is the probe's own, never `SESSION_TOKEN`'s. | no | README → The gate ("an MCP client lists the tools and calls one, then a delegated call is refused after the user is suspended") |
| C12 | **Budgets.** Phase 4's last full run took 205 min on all-in-one and 212 min on split (run 44020797443, one run per topology). That is already above `p4.yaml`'s `run: 270` once the C9 rule's 50 % is added. Phase 5 adds 637 cases on one worker each. They include waits of up to 150 s (metrics), 90 s (observability), the 300 s magic-link expiry (spec p5/10) and TOTP step waits of up to 30 s (spec p5/05). The list starts at `timeouts.run: 540`: about 360 min measured, plus 50 %. `kn-auth` and `kn-platform-modules` get `timeout: 5400` each. `timeouts.probe` becomes 2400 for the OIDF probe (C8); it bounds every probe, and the smokes finish in minutes. The first diagnostic runs measure them. The implementer lowers or raises each number in a kn-dev PR and records it in §9, as spec p4/15 C9 did. At `run: 540` a topology job may take `2 × 540 + 45` = 1125 min. That is inside GitHub's 5-day limit for a self-hosted job, and the implementer checks that the job token still uploads at the end. | no | spec p4/15 C9; D5 |
| C13 | **The README's gate section is corrected** (done in this spec's PR). [`README.md`](README.md) → The gate names one gate overlay, `compose/overlays/p5.gate.yaml`. The split stack has its own, `compose/overlays/split.p5.gate.yaml`, as in Phase 4 (C6). The same section gains the OIDF probe's place (C8) and the smoke probes' names (C10, C11). | no | the README must match the stacks |
| C14 | **Exit.** These steps run in order once both topology pairs pass in one workflow run, or a Phase 5 R4a report verifies both official pairs with its split-only source proof. (1) `verdict.mjs merge` writes `reports/p5-gate.json`. The mapping is frozen as `reports/p5-acceptance-tests.json` and `p5-acceptance-meta.json`. (2) `parity.py --phase 5 --exit` writes `reports/p5-parity.md` with no row red or untested, the Phase 3 and 4 rows included. The report reads no `reports/p3-*` or `p4-*` file, since none exists (`test_parity.py` covers it, §6). (3) One kn-dev PR commits them. The same PR sets ROADMAP's Phase 5 status, [`README.md`](README.md)'s status and row 23 to ✅, and records in `.claude/docs/gate.md` that Phase 5's gate passed and that it is the first passing proof of Phases 3 and 4. (4) That PR's merge commit is tagged `phase-5`. No exception ends here: rule 10 has applied as written all through Phase 5. | no | R10; README → The gate → Exit |
| C14a | **Split-only evidence binding.** A reviewed main `gate.yml` dispatch with `phase=5`, `runs=2`, no groups, `reuse_all_in_one=<run-id>/<attempt>` and `tests_commit=<full-target-sha>` validates R4a before the plan schedules split alone. The GitHub API verifies the previous official `gate.yml` dispatch, repository, source commit, exact attempt, completed failed workflow, successful all-in-one job and failed split job. The split job checks out the authorized target exactly and runs the existing full preflight and two complete fresh split runs. The report job reauthorizes, downloads only the named previous all-in-one artifact and this split attempt's artifact from the same repository, and merges the untouched receipts with a `splitFixtureReuse` source proof. The merge and inventory parity independently recompute the checked Git diff and validate exact run bindings. Missing, expired, malformed, unsealed, failing, mismatched or partial evidence cannot make the gate pass. The ordinary merge rules and every other phase are unchanged. | no | R4a; p1/12 R6–R7 |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| A Phase 5 source candidate | Phase 5's images come from kn-dev commits, and `distribution.yaml` pins one (spec ops/monorepo D7.7) | spec p3/16 D1 |
| Formal OpenID certification | Not in Phase 5. The plans and their results carry over to a later certification. | README Q4 (Craig, 2026-11-14) |
| SAML interop | SAML is `later` | README Q2 |
| A gate against real SES, SNS, an external IdP or a hosted telemetry backend | Mailpit, the relay stand-in, the SNS fixture, Keycloak and LGTM stand in for them (R6) | README design call 11 |
| The OIDF harness binary (`kn-identity-conformance`) in the gate | The gate proves the pinned images. The nightly keeps the harness, which also runs on every kn-identity change. | D2 |
| kn-ai and kn-analytics cases | Not planned | Craig, 2026-11-17 |

## 5. Open questions

Product and cost calls for Craig, each with a recommendation. Everything else is a design call
(below).

- **Q1. When should gate runs start?** Once `p5.yaml` is on `main`, every push that changes
  `distribution.yaml` starts a gate run (`gate.yml`'s push trigger). At C12's budget a run holds
  two `kelta-large` runners for up to about 19 hours. `concurrency: kn-gate` keeps one run queued.
  Phase 4's budget of runs ran out (run 43779487588 was "the last gate run I am allowing").
  *Recommendation:* commit `p5.yaml` in the wiring PR (§10, PR 2), so the first push-started run
  is a real diagnostic. Allow up to three diagnostic runs, then the pair. Each diagnostic is one
  run per topology, dispatched as `gate.sh run <topology> 1`, as for spec ops/monorepo Q5. The
  alternative is the push trigger as it is, which starts a run on every pin.
  **Answer (Craig, 2026-11-19: "Yes, 3 then pair"):** up to three diagnostic runs, each one run
  per topology (`gate.sh run <topology> 1`), then the pair. The orchestrator session starts and
  counts every run; an implementer never dispatches `gate.yml` or pushes a `distribution.yaml`
  change that would start one. A fourth diagnostic needs Craig's OK.
- **Q2. Phase 4's open failures.** Run 44020797443 failed 27 cases on all-in-one and 30 on split.
  Five of them failed on one topology only. Each one is in this gate.
  *Recommendation:* fix them; exclude none. The first Phase 5 diagnostic triages them into
  `reports/phase5-gate-triage-<date>.md`, and each fix is its own PR before the last pin, as
  spec p4/15 D6 planned for Phase 3's. An exclusion stays possible case by case, with your OK, if
  a fix would need a product change.
  **Answer (Craig, 2026-11-19):** fix every one; exclude none without Craig's OK.
- **Q3. Closing without a pass again?** Phases 3 and 4 closed without a passing gate run. If
  Phase 5 does too, Phase 7 moves tenants with no gate passed since Phase 2.
  *Recommendation:* make this gate's pass a hard condition for the first Phase 7 tenant move.
  ROADMAP's Phase 7 line already makes the external review a hard condition.
  **Answer (Craig, 2026-11-19):** yes, a passing Phase 5 gate is a hard condition for the first
  Phase 7 tenant move.

Design calls open to review:

- **D1. Released, not a source candidate** (spec p3/16 D1, unchanged).
- **D2. OIDF against the gate stack, through the runner's network namespace.** The README's gate
  asks for the plans "against the gate stack's issuer, through the runner's loopback". The suite
  containers share the runner's namespace, so they reach the issuer at the URL its tokens name.
  The issuer's own URL stays the one every other case uses, with no second origin and no TLS
  front. If the suite refuses the gate's `http` issuer with a FAILURE, not a WARNING, that is a
  finding for §9. The fallback is a TLS front in the gate overlays with a name in the test CA
  bundle, and adding that name is a security path (`compose/test-ca-bundle.test-only.pem`). The
  nightly harness stays: it runs on every kn-identity change, and the gate proves the pinned
  image.

  **Decided 2026-11-19 (diagnostic 1, run 44630620541): the fallback, as a twin behind a TLS
  front.** Suite 5.3.4 fails `oidcc-discovery-endpoint-verification` (config) and
  `oidcc-rp-initiated-logout-discovery-endpoint-verification` with the FAILUREs
  `CheckDiscEndpointIssuerIsValidUrl` (RFC 8414: the issuer is https) and
  `CheckDiscEndpointAllEndpointsAreHttps`, on both topologies; the other 41 modules pass. A TLS
  front alone cannot fix it: kn-identity's issuer is its bootstrap `KELTA_AUTH_ISSUER_URI` and
  never a forwarded header (spec p1/09a → Sessions), so discovery behind a front still names
  `http`. Moving the whole gate stack to an https issuer would change every suite's origin, the
  shell's, the CLI's and the browser's cookies for one probe. So `oidf.sh` starts, for the plans
  only, a twin of the stack's edge and identity: `compose run` of the stack's own services (`kn`
  all-in-one; `kn-identity` then `kn-edge` split), the pinned images gate.sh's digest check saw,
  on the same database, NATS, keys, tenants and clients, with only the issuer base changed to
  `https://op.conformance.test` plus the stack's issuer path (`/auth` all-in-one), the edge's
  public scheme `https` and, on split, the edge twin's identity upstream. No alias: the stack's
  names keep their containers. `oidf-front` (`compose/oidf.yaml`, the suite's pinned nginx, no new
  image) terminates TLS on the runner's `127.0.0.3:443` for that one name with a test-only leaf
  and proxies to the edge twin. The leaf's CA (`compose/oidf/`, generated like Keycloak's,
  name-constrained to `DNS:op.conformance.test`) is not added to the test CA bundle: no platform
  service calls the front, so nothing in the stack needs to trust it. The suite does not check
  the OP's certificate chain (the nightly's harness serves a self-signed one); `oidf.sh` checks the
  front's certificate against the CA and that discovery names the twin's tenant issuer before
  any plan. `compose/oidf/` is a security path. The twin is a second origin only for the
  probe's three plans, which run after every suite; it is removed on exit.
- **D3. OIDF clients are connected apps.** The nightly seeds its clients with a harness command.
  In the gate they are ordinary confidential connected apps (spec p5/08) that the fixtures create
  through the API. So the plans also prove that a connected app does the code flow, and nothing
  bypasses the config types.
- **D4. Smoke probes are probes, not more cases.** The suites already cover each command and tool
  in depth. A smoke proves the shipped client against the shipped stack: the pinned CLI file
  with its digest, and a third-party MCP client, not the suite's helpers. The probes stay short
  and print one `PASS` per step, so a broken client fails the gate with a step's name.
- **D5. Diagnostics measure the budget.** The 540-minute start comes from Phase 4's measured run
  plus an estimate for Phase 5's 637 cases. The first diagnostic replaces the estimate (C12).
- **D6. Phase 3 and 4 defects are this gate's** (Q2). Spec p4/15 D6 named three Phase 3 defects:
  - the config backstop closes tenant authorization;
  - `rate_authority FOR UPDATE` waits;
  - a list's filter is lost on re-read.

  The triage confirms whether each still recurs.
- **D7. The draft list is in this spec, not on `main`.** A committed list must name only suites
  the runner installs and maps (`env.test.mjs`, `dockerfile.test.mjs`) and only probes that
  exist (`counts`). It would also start a gate run on every pin before the stack can pass (Q1).
  Annex A is the list the wiring PR commits, with every Playwright count already measured.

## 6. Test map

The black-box result of this slice is the gate itself: `gate.yml` with phase 5, both topology
pairs passing, merged into `reports/p5-gate.json`. Its tooling has these tests.

| Rule | Test | Where |
|---|---|---|
| R1, C1 | `acceptance.yml`: `verdict.mjs validate` and `counts` on `p5.yaml` at `KN_PHASE=5`; `list.test.mjs › every committed list validates at its own phase` | kn-dev |
| R2, C2, C3 | `env.test.mjs › every suite and probe script of every committed list has a mapping`, `› kn-auth receives its variables and no other suite's`, `› kn-platform-modules receives every optional variable of its cases`; `dockerfile.test.mjs › the image installs every suite a list names` | kn-dev |
| R3 | `env.test.mjs › no kn-auth or kn-platform-modules case reads an unset optional variable` (each `optional()` name in `support/` against the mapping) | kn-dev |
| C4 | `scripts/gate_test.sh`: at phase 5 the runner has `--network-alias sns-fixture` and receives `KEYCLOAK_URL`, `RELAY_MAILPIT_URL` and the content variables; at phase 4 none of them | kn-dev |
| C5 | `kn/tests/compose.rs › the phase 5 split stack serves kn-mcp and kn-observability by image`, `› both topologies serve the same native modules`, `› no phase 5 service sets KN_NOTIFY_INTERNAL_URL`, `› split kn-notify mounts the test CA bundle` | kn-dev |
| C5 | `scripts/test_distribution.py › pin --phase 5 takes kn-mcp and kn-observability from the split overlay` | kn-dev |
| C6, R5, R6 | `kn/tests/compose.rs › the_phase_five_gate_overlays_close_the_stand_ins_ports_and_pass_their_files_by_content` (each overlay closes the stand-ins' ports, overrides every stand-in file config by content and nothing else, so it builds nothing; the stand-ins run by digest) | kn-dev |
| C7 | `fixtures.test.mjs › fixtures.sh with KN_PHASE=5`: the stand-in wait before any fixture and its failure, kn-mcp's install, the delegate's profile and the users, tenant A's id; the OIDF apps with PR 3; the backend settings are `stack-origin.sh`'s | kn-dev |
| C8, R8 | `acceptance/gate/test/oidf.test.mjs` (a stubbed suite): a PASSED or REVIEW module prints `PASS`; an expected skip prints `INFO`; a FAILURE, an unaccepted WARNING, an unexpected skip, a missing module and a non-PASSED config module each print `FAIL`; the apps' secrets are in the secret inventory before the first plan | kn-dev |
| C8 | `scripts/test_distribution.py › the OIDF suite images are pinned at pins.env's digests` | kn-dev |
| C9 | `conformance.test.mjs › the kn-mcp and kn-observability targets`; `test_distribution.py › the probe's kn-mcp and kn-observability manifests carry the pinned versions`; `compose.rs › the phase 5 conformance twins name no stack service` | kn-dev |
| C10 | `acceptance/gate/test/cli-smoke.test.mjs` (a stubbed binary and server): a digest or size mismatch, a non-zero exit and a non-JSON answer each print `FAIL`; the PAT is registered before use | kn-dev |
| C11 | `acceptance/gate/test/mcp-smoke.test.mjs` (a stubbed MCP server): a refused call after the suspension passes, and an accepted one prints `FAIL`; a missing tool prints `FAIL` | kn-dev |
| R9, R10, C14 | `inventory/gen/test_parity.py › phase 5 reads and writes its own files`, `› Phase 3 and 4 rows are covered by the phase 5 report without a p3 or p4 report` | kn-dev |
| R4a, C14a | `inventory/gen/test_split_fixture_evidence.py` verifies canonical source changes, rejects unrelated changes and mismatched official provenance, and rechecks original receipts in parity; `acceptance/gate/test/merge.test.mjs › Phase 5 split fixture evidence binding` requires two consecutive fresh split runs and preserves the original all-in-one verdicts | kn-dev |

## 7. Contracts touched

- `acceptance/gate/schema/gate-list.schema.json`: unchanged. The `fixture` enum gains an id only
  if an entry names one.
- `schemas/distribution.schema.json`: unchanged. The OIDF images are more `infrastructure`
  entries.
- No kn-protocol change.

## 8. Docs to update

- `.claude/docs/gate.md`: the Phase 5 list, the runner's Phase 5 alias and content variables, and
  the OIDF and smoke probes. At exit: Phase 5's pass.
- `.claude/docs/stacks.md`: kn-mcp and kn-observability on split, the split relay, the Phase 5
  gate overlays and `compose/oidf.yaml`.
- `.claude/docs/acceptance.md`: both Phase 5 suites are gate suites.
- `acceptance/gate/README.md`: the Phase 5 list and the `kn-auth`, `kn-platform-modules`,
  `kn-oidf` and smoke variables.
- `acceptance/auth/README.md` and `acceptance/platform-modules/README.md`: "No gate lists this
  suite before slice p5/23" becomes the gate's values.
- `acceptance/modules/README.md`: the two new conformance targets.
- [`README.md`](README.md): row 23, The gate (C13); at exit the status. ROADMAP's Phase 5 status
  at exit.
- `inventory/README.md`: parity v5.

## 9. Build record

It records the budgets measured (C12), the OIDF count and any D2 finding (C8), the conformance
targets' counts and topologies (C9), and the triage of Phase 4's failures (Q2).

- **PR 1, split wiring (C5), 2026-11-19.** `compose/overlays/split.p5.yaml` runs `kn-observability` and
  `kn-mcp` with their migrate one-shots, chained after `kn-notify-migrate` in `kn migrate`'s order;
  `kn-core` and `kn-bootstrap` wait for both. Two corrections to the spec's sketch, from the
  binaries: the split images serve module calls on `SERVER_PORT` 8080, not 8081, so
  `KN_NATIVE_MODULE_URLS` names `http://kn-mcp:8080/modules/kn-mcp` and
  `http://kn-observability:8080/modules/kn-observability`; and their probe listener 8081 serves
  kn-service's `/actuator/health/{liveness,readiness}`, not kn-module's `/livez`, so C7's wait reads
  `/actuator/health/liveness` there. Both binaries accept the compose environment (checked by
  running each `serve` against it). No re-pin follows: `distribution.yaml` already pins both as
  in-tree images (affects.toml), and `pin` keeps a compose-read in-tree image an image, not a
  module (`test_distribution.py › test_pin_phase_5_takes_kn_mcp_and_kn_observability_from_the_split_overlay`).
  `compose/overlays/split.p5.test.yaml` runs the relay stand-in, gives `kn-notify` the CA bundle and points
  both new services' OTLP at `lgtm`; it resolves no `sns-fixture` (the gate's runner is that host,
  C4). `fixtures.sh` step 9 no longer skips the kn-mcp install on split.
- **PR 2, runner and list (C2, C3, C4, C6, C7), 2026-11-19.** `acceptance/gate/p5.yaml` holds
  `p4.yaml`'s entries at `KN_PHASE=5`, then `kn-auth` (335 cases) and `kn-platform-modules` (302),
  each with `timeout` 5400; `timeouts.probe` stays 600 until PR 3's probes. Choices the spec left
  open, and corrections:
  - **`AUTH_BASE_URL` stays unset**, against C3's list. The suite uses it to rewrite every issuer to
    one base. The runner reaches each issuer at its own origin, and on split the base would send
    tenant B's and the platform's issuers to the wrong host.
  - **`CUSTOMIZER_TOKEN` is the limited author** of p2/41 (Solution Manager), which already has
    `CUSTOMIZE_APPLICATION` without `MANAGE_USERS`: no fourth user.
  - **The delegate needs its own profile.** Only System Administrator holds
    `MANAGE_CONNECTED_APPS`, and it also grants every object. Step 10 makes the profile
    `Gate connected-app delegate` with `API_ACCESS` and `MANAGE_CONNECTED_APPS` alone.
  - **`GRANT_HOLDER_EMAIL` holds its platform-admin grant only while `kn-auth` runs.** A standing
    grant in tenant A would make `kn-api`'s last-platform-admin cases skip (R3). `env.sh` grants it
    before the suite and revokes it after, keeping the suite's exit code. The grant names tenant
    A's id, which step 10 reads as the platform admin.
  - **The relay login reaches the runner by content** (`KN_GATE_RELAY_AUTH`). The runner image has
    no `compose/`, so `env.sh`'s read of `compose/mailpit-relay/auth.test-only.txt` found nothing.
  - **C7's waits on split read `/actuator/health/liveness`**, as PR 1 found.
  - **The backend settings were already set.** `stack-origin.sh` with `KN_PHASE=5`, which
    `fixtures.sh` runs, sets `observability.*.query-url`. C7's OIDF apps come with the OIDF probe
    in PR 3.
- **Diagnostic 1 fix, the OIDF probe's https issuer (C8, D2), 2026-11-19.** Run 44630620541
  failed the two discovery modules on the `http` issuer (D2's finding). Built D2's fallback as
  decided there: `oidf.sh` starts the twin (`<runner>-oidf-op`, and on split
  `<runner>-oidf-identity`) with `compose run -d --no-deps`, then the suite and `oidf-front`; it
  waits for discovery through the front with `--cacert`, fails `suite › the issuer` when
  discovery names another issuer, keeps the twins' logs and removes them on exit. `gate.sh` passes
  the front's leaf, key and CA by content (`KN_GATE_OIDF_CERT`, `KN_GATE_OIDF_KEY`,
  `KN_GATE_OIDF_CA`) and maps `op.conformance.test` to `127.0.0.3` in the runner. Tests:
  `oidf.test.mjs` (the twin per topology, its failure, a discovery naming another issuer, an https
  issuer without the CA), `env.test.mjs › kn-oidf`, `gate_test.sh`, `kn/tests/compose.rs ›
  only_the_phase_five_gate_overlays_run_the_openid_conformance_suite` (the front). The count stays
  43. Security path: `compose/oidf/` (new entry).
- **PR 3, probes (C8–C11), 2026-11-19.** `p5.yaml` gains `kn-conformance-p5` (64, split only),
  `kn-oidf` (43), `kn-cli-smoke` (8) and `kn-mcp-smoke` (6); `timeouts.probe` is 2400. Choices and
  corrections:
  - **The OIDF clients are `identity.clients` entries, not connected apps** (against C8 and D3).
    kn-identity treats every connected app as a PKCE client with no post-logout redirect
    (spec p5/08 C9), and most Basic-plan modules send no `code_challenge`; allowing either would be
    a security-path change to the connected-app model. `fixtures.sh` step 4 adds `kn-gate-oidf-1`
    and `-2` in `kn-identity/conformance/clients.json`'s shape (the nightly's) and sets each secret
    with `kn identity-client-secret` in a one-off `kn-bootstrap` container.
  - **`compose/oidf.yaml` is included by both Phase 5 gate overlays, its profile kept, not cleared.**
    `up --wait` runs before the runner exists, so `network_mode: container:<runner>` cannot start
    then; `oidf.sh` starts the suite itself and checks its three images' digests against
    `pins.env`, which gate.sh's digest step never sees. The suite server listens on
    `127.0.0.2:8080`, since `loopback.mjs` holds `127.0.0.1:8080` in the shared namespace. The
    probe replaces `plan-config.json`'s client ids with the gate's; it runs no
    `first_sign_in.py`, so tenant A's admin must not be forced to change its password. D2 (an
    `http` issuer) is answered by the first diagnostic run.
  - **C9's targets are split only**, as C9 allowed. kn-mcp's and kn-observability's split binaries
    read their settings and tenant check from core's internal API, which the kit does not serve, so
    the twins (`compose/overlays/split.p5.gate.yaml`, profile `conformance`) take `KN_CORE_INTERNAL_URL`,
    the kit's issuer and its native JWKS route, behind the stack's test-only internal token. They
    run as their own entry (`conformance-p5.sh`, like `conformance-notify.sh`), with a reasoned
    exclusion on all-in-one; `kn-conformance`'s count stays 108. The expected outcomes are the
    kit's in-process run in each crate's `conformance_tests` (kn-mcp 31 of 57 checks, kn-observability
    33); the manifest copies are kn-protocol's files, byte for byte (`distribution.py check`).
  - **A push run is one diagnostic.** `gate.yml` ran run 1 and run 2 on each topology for every
    push to `distribution.yaml`, so this PR's pins (the OIDF images) would have spent two runs per
    topology. A dispatch now takes `runs` (default 2, the pair) and a push runs one per topology
    (Q1: three diagnostics, each one run per topology, then the pair by dispatch). A push run's
    `report` fails, as a passing gate needs two runs each. This PR's merge is diagnostic 1.
  - **C10's commands** are the CLI's: `--output json` (no `--json`), `config permissions list`,
    `records list users`, `flow-runs list`, `audit events` (no `audit list`), `docs`; `auth logout`
    keeps env.sh's PAT valid.
  - **C11's suspension** is tenant A's admin setting the smoke user `INACTIVE` (`PATCH
    /api/users/{id}`): the platform admin's token is refused at tenant A, and `SUSPENDED` is a
    tenant status. `tools/list` must hold `list_collections`, the record tool every catalog lists.
    The smoke user is fixtures' `gate-mcp-smoke`, its own. The SDK is
    `@modelcontextprotocol/sdk` 1.32.2 in `acceptance/platform-modules`' lockfile; acceptance/gate's
    `npm test` installs that package when the SDK is missing, so the gate tooling job runs the
    smoke's tests.

## 10. Still to do

The implementer builds in this order, one kn-dev PR each. The gate cannot pass before all of
them are done.

| # | PR | Holds | Security? |
|---|---|---|---|
| 1 | Split wiring | C5, with its `kn/tests/compose.rs` and `test_distribution.py` cases; the re-pin that follows | no |
| 2 | Runner and list | C2, C3, C4, C6, C7, `p5.yaml` from Annex A with the Playwright entries only, and the docs of §8 | no |
| 3 | Probes | C8, C9, C10, C11, their list entries and counts, and their tests | no, unless an OIDF warning must be accepted in `kn-identity/conformance/` |
| 4 | Diagnostics | Up to three runs (Q1); the budgets (C12); the triage (Q2); one fix PR per defect, each in its own area | each fix per its paths |
| 5 | The pair and exit | C14 | no |

## Annex A — draft `acceptance/gate/p5.yaml`

Every Playwright count was measured on kn-dev `260643b5` with `node acceptance/gate/verdict.mjs
counts` at `KN_PHASE=5` (each suite `npm ci`-installed). The Phase 1–4 entries list the same
counts as `p4.yaml`. `kn-auth` has 335 cases in 12 files: connected-apps 38, consent 27,
delegated-tokens 17, headless-portal 40, jit-provisioning 26, mfa 24, oidc-federation 51,
password-policy 17, password-recovery 33, portal-sign-in 34, sign-in-methods 14 and sign-in-pages
14. `kn-platform-modules` has 302 cases in 15 files: cli-agent 20, cli-commands 21, cli-config 15,
cli 32, config-items 17, mcp-automation 20, mcp-config 22, mcp 31, metrics 29, observability 35,
ses-feedback 21, suppression 16, tenant-relay-ui 2, tenant-relay 19 and token-snippet 2. No case
of either suite is tagged for a later phase. Per topology the list runs 2898 Playwright cases (2261
from Phases 1–4, 637 from Phase 5), less the exclusions, plus the probes.

`verdict.mjs validate` accepts this list except for its three probe scripts, which do not exist yet ("missing or not executable"); so PR 2 (§10) commits it without the `kn-oidf` and smoke entries, and PR 3 adds them with their scripts. The probe counts marked `# first run confirms` are the spec's expectation (C8–C11). A slice that
adds or removes a case moves its count in its own PR, as before.

```yaml
# The Phase 5 gate cases (kn-dev spec p5/23, C1). The cumulative list: every entry of p4.yaml in
# its order, with KN_PHASE=5 and KN_SLICES unset, then the Phase 5 suites (C2, C3), the new
# conformance targets (C9), the OIDF plans (C8) and the CLI and MCP smokes (C10, C11).
# No gate has passed since Phase 2 (specs p3/16 §9, p4/15; docs/history.md), so this list is the
# first passing proof of every Phase 3, 4 and 5 case.
# (p4.yaml's remaining header comments carry over unchanged.)
schema: 1
phase: 5
topologies: [all-in-one, split]
env: { KN_PHASE: "5" }
suites:
  # Phases 1–4: p4.yaml's entries, unchanged.
  - { id: kn-api,      dir: acceptance/api,      cases: 592, timeout: 3600 }
  - { id: kn-edge,     dir: acceptance/edge,     cases: 85,  timeout: 1200 }
  - { id: kn-identity, dir: acceptance/identity, grepInvert: "@direct-login-off", cases: 147, timeout: 1800 }
  - { id: kn-identity-direct-login-off, dir: acceptance/identity, grep: "@direct-login-off", cases: 1, timeout: 600 }
  - { id: kn-platform, dir: acceptance/platform, cases: 125, timeout: 1800 }
  - { id: kn-metadata-contract, dir: acceptance/metadata-contract, cases: 69, timeout: 1800 }
  - { id: kn-authz,    dir: acceptance/authz,    cases: 167, timeout: 1800 }
  - { id: kn-authz-runtime, dir: acceptance/authz, config: playwright.runtime.config.ts, cases: 1, timeout: 1200 }
  - { id: kn-config,   dir: acceptance/config,   cases: 93, timeout: 2400 }
  - { id: kn-ui,       dir: acceptance/ui,       cases: 182, timeout: 3300 }
  - { id: kn-ui-runtime, dir: acceptance/ui-runtime, grepInvert: "P2\\.41 admin as views", cases: 146, timeout: 3300 }
  - { id: kn-ui-runtime-admin, dir: acceptance/ui-runtime, fixture: kn-ui-runtime, grep: "P2\\.41 admin as views", cases: 36, timeout: 1800 }
  - id: kn-probes
    dir: acceptance/platform
    probes:
      package-rows.sh: 12
      provisioning.sh: 7
      reconcile.sh: 5
      user-tables.sh: 11
      identity-bootstrap.sh: 13
      identity-startup.sh: 11
      identity-sessions.sh: 1
  - { id: kn-sdk-node, dir: acceptance/sdk-node, probes: { sdk-node.sh: 1 } }
  - { id: settings-propagation, dir: acceptance/platform, probes: { settings-propagation.sh: 3 }, topologies: [all-in-one] }
  - { id: edge-lifecycle, dir: acceptance/platform, probes: { edge-lifecycle.sh: 3 }, env: { CASES: lifecycle }, topologies: [split] }
  - { id: kn-automation, dir: acceptance/automation, cases: 264, timeout: 3600 }
  - { id: kn-modules, dir: acceptance/modules, cases: 353, timeout: 3600 }
  # The conformance kit (spec p4/15 C7), now also against kn-mcp and kn-observability (spec p5/23
  # C9): 54 + 4 + 48 + kn-mcp's + kn-observability's expected passes.
  - { id: kn-conformance, dir: acceptance/modules, probes: { conformance.sh: 108 } }   # + C9's targets, first run confirms
  - { id: kn-conformance-notify, dir: acceptance/modules, probes: { conformance-notify.sh: 35 }, topologies: [split] }
  # Phase 5 (spec p5/23 C1–C3): identity (slices 01–11), then notify, kn-mcp, kn-observability
  # and kn-cli (slices 12–22). One worker each; budgets from C12.
  - { id: kn-auth, dir: acceptance/auth, cases: 335, timeout: 5400 }
  - { id: kn-platform-modules, dir: acceptance/platform-modules, cases: 302, timeout: 5400 }
  # The OIDF plans against tenant A's issuer (C8): basic 31, RP-initiated logout 11, config 1.
  - { id: kn-oidf, dir: acceptance/identity, probes: { oidf.sh: 43 } }              # first run confirms
  # The shipped clients against the shipped stack (C10, C11).
  - { id: kn-cli-smoke, dir: acceptance/platform-modules, probes: { cli-smoke.sh: 8 } }
  - { id: kn-mcp-smoke, dir: acceptance/platform-modules, probes: { mcp-smoke.sh: 6 } }

exclude:
  # p4.yaml's exclusions, unchanged; no new one (R2).

timeouts:                              # seconds, except run
  run: 540                             # C12: Phase 4's measured ~210 min plus Phase 5's estimate, plus 50 %
  job: 72000
  preflight: 300
  pull: 900
  build: 1200
  leftover: 300
  up: 900                              # Keycloak and LGTM join the stack
  digests: 120
  fixtures: 1200                       # C7's users, apps and waits
  probe: 2400                          # the OIDF plans (C8); the smokes finish in minutes
  verdict: 120
  teardown: 300
  report: 900
```
