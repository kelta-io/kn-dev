# P4.15 — The Phase 4 gate: the cumulative list, the module stacks, conformance probes, parity v4

> **Status:** 🟡 Spec reviewed (Phase 4 exception, Craig 2026-11-11: "Auto-approve everything").
> Drafted 2026-11-13. Built with this spec: the list `acceptance/gate/p4.yaml` (C1, every case the
> suites list today), `env.sh`'s `kn-modules` mapping (C2), the runner container's module-fixture
> alias, isolated-origin host and CA bundle by content, and the runner image's `acceptance/modules`
> install (C3). Built 2026-11-14 (§9): the module services in the test and gate stacks (C4), their
> pinned images and the SDK-version check (C5), the conformance probe against the stub, its
> wasm-only version and kn-billing (C7, as built: a kit run per target), and the fixtures' readiness
> wait (C8). kn-notify's `KN_NOTIFY_MODULE_CALL_JWKS_URL` (C6) merged in kelta-io/kn-notify#62
> (released in v2.0.2), and its conformance replica and target run on split (C6, C7). The rest
> waits for the pin and the gate run (→ §10).
> **A security slice** (reviewer bot, 2026-11-13): C6 moves where a gate-only kn-notify replica gets
> its module-call trust, and the Phase 4 test stacks' CA bundle and the module fixture's CA decide
> what core's outbound TLS accepts, as `github-stand-in/certs/` does. This PR adds
> `compose/test-ca-bundle.test-only.pem` and `acceptance/modules/support/certs/` to CLAUDE.md rule
> 10 and CODEOWNERS. Under the Phase 4 exception its PRs merge on green and name these paths.
> Its exit ends that exception, and then `allow_auto_merge` goes off for kn-identity and kn-edge (C11).
> **Repos:** kn-dev (`acceptance/gate/`, `acceptance/modules/`, `scripts/gate.sh`,
> `scripts/distribution.py`, `compose/`, the Phase 4 overlays, `distribution.yaml`, `reports/`,
> `inventory/gen/parity.py`), kn-notify (C6) · **Extractor session:** the p4/15 extractor session,
> 2026-11-13 · **Implementer session:** —
> **Reference:** Kelta Next only: kn-dev `694a66b` (the runner of specs p2/39 and p3/16 as built,
> [`README.md`](README.md) → The gate, specs p4/01–p4/14). Today's Kelta has no gate, so this
> spec reads nothing there.

## 1. Scope

This is the Phase 4 gate (ROADMAP → Phase 4; [`README.md`](README.md) → The gate). Every Phase
1–3 suite runs again, plus `acceptance/modules/`, and conformance probes run against each module.
Both topologies must pass twice in a row from fresh volumes, on one pinned `distribution.yaml` and
one kn-dev commit. Then come `reports/p4-gate.json`, `reports/p4-parity.md`, the tag `phase-4`,
and turning off the Phase 4 auto-merge exception.

Phase 3 closed without a passing gate run (spec p3/16 §9, Craig 2026-11-12: "just pass phase 3
gate as complete. we will catch anything in phase 4"). This gate is therefore the first passing
proof of every Phase 3 case too, and parity v4 turns the Phase 3 rows green.

This slice adds what Phase 4 needs and reuses the phase-generic runner. It changes no product
behavior and asserts nothing new: its cases are the slices'. The one product change is C6, a
kn-notify bootstrap value that only a gate replica sets.

The gate run starts when slices 01–14 are ✅ Built and released (README → Order and waves,
wave 7). A run before then is a diagnostic. Those runs find failures early, as Phase 3's did.

### Terms

Spec p3/16's terms apply: gate list, test overlay, gate overlay and run budget. This spec adds
these:

| Term | Meaning |
|---|---|
| module service | A module that runs as its own container on the stack's network for the gate: `kn-module-stub`, `kn-billing`, and the gate-only `kn-notify-conformance`. |
| fixture proxy | The module fixture's `proxy(prefix, upstream)` (spec p4/10 C35). Core reaches a module service only through it, over the fixture's TLS, CA and egress entry. |
| conformance probe | `acceptance/modules/conformance.sh`, which runs the `kn-conformance` CLI against one module and prints a `PASS` line for each check. |

### Current state (kn-dev `694a66b`)

These already carry over to phase 4:

- **`scripts/gate.sh`** takes any phase and reads `acceptance/gate/p<n>.yaml`. It checks the
  list's phase against the distribution's, which is already `phase: 4` (kelta-io/kn-dev#524). It
  writes `out/p4`, names projects `kn-gate-p4-<topology>`, and adds Mailpit and the stand-in from
  phases 2 and 3.
- **`distribution.py stack-files <topology> --phase 4`** layers the Phase 4 overlays after
  Phase 3's: `compose/overlays/p4.test.yaml` then `compose/overlays/p4.gate.yaml` (all-in-one), or
  `compose/overlays/split.p4.yaml`, `compose/overlays/split.p4.test.yaml` then `compose/overlays/split.p4.gate.yaml` (split,
  in place of the shared gate overlay).
- **The Phase 4 overlays (spec p4/01 C24).** They give core the CA bundle and the name
  `module-fixture`, and the gate overlays reset that name and take the bundle by content from
  `KN_GATE_TEST_CA_BUNDLE`.
- **`fixtures.sh` with `KN_PHASE >= 4`** adds `module-fixture:8443` to
  `net.egress.allowed-hosts` and sets `modules.fetch.max-per-minute` to `600`.
- **`verdict.mjs resolve`** leaves a case tagged for a later phase's slice (`@p<phase>-<nn>`, which
  `forSlice` sets) out by rule, so `@p5-…` and later never count. `parity.py --phase n` and
  `gate.yml` take any committed phase (spec p3/16 C3, C6, C7).
- **Phase 4's cases.** All are in `acceptance/modules/`, none in another suite (README →
  Definition of done): 299 cases in 13 files at `KN_PHASE=4`. Spec p4/07 re-keys
  `acceptance/automation`'s email-step cases behind `sliceBuilt('p4/07')` and keeps their count.
  Every other suite lists the same count at `KN_PHASE=3` and `4`.

These are missing or still named only for phase 3:

1. `acceptance/gate/p4.yaml` does not exist. A distribution push to `main` therefore fails the
   gate workflow's `plan` job ("A missing complete phase list fails…").
2. `env.sh` has no `kn-modules` entry, and the runner image does not install `acceptance/modules`.
3. The runner container does not have the network alias `module-fixture`, so core cannot reach
   the fixture the suite runs. Its Chromium is fine (it resolves `*.localhost` itself), but
   `module-ui.localhost` (spec p4/14 C21) has no `--add-host` line for curl. `gate.sh` reads the
   stand-in's CA but never sets `KN_GATE_TEST_CA_BUNDLE`, which the Phase 4 gate overlays need:
   `up` fails without it.
4. Neither the stub module, kn-billing nor `stripe-mock` is in any stack, and no probe runs
   `kn-conformance` (spec p4/10 X2).
5. No `kn-billing` service is in `distribution.yaml`, and no kn-billing repo exists yet
   (slice 12).

## 2. Behavior to keep

Spec p3/16's R1–R10 hold, read at phase 4:

| # | Rule | Source |
|---|---|---|
| R1 | Phase 4 selects `acceptance/gate/p4.yaml` and sets `KN_PHASE=4` everywhere. A set `KN_SLICES` is refused, and every command and report uses phase 4. | spec p3/16 R1 |
| R2 | The list holds every Phase 1–3 suite again and every Phase 4 case. No missing suite, fixture, module service or probe is skipped silently. A later-phase case is out by rule; any other exclusion needs Craig. | spec p3/16 R2; README → The gate |
| R3 | Cases resolve before the run and the list's counts are checked. A missing, skipped, failed, timed-out, interrupted, flaky or retried case fails the run, and so does a probe's `FAIL` or `SKIP` line or a wrong `PASS` count. Runs use `--retries=0`. | spec p3/16 R3 |
| R4 | A topology passes after two consecutive passing runs in one job attempt, each from fresh volumes and fixtures. Both topologies must pass on one distribution hash and one kn-dev commit. | spec p3/16 R4 |
| R5 | Every image is pulled by digest, and every running container's digest is checked before fixtures. The module services' digests are checked too. | spec p3/16 R5 |
| R6 | Both topologies keep their origins, keys, test overrides and the gate layout with no host port. No test mail, git push, Stripe call or module fetch leaves the stack. | spec p3/16 R6; README → The gate |
| R7 | Runs are isolated, every path tears down, and every step is bounded. | spec p3/16 R7 |
| R8 | Run secrets stay private and are scanned out of every retained file. This covers module principal tokens, the stub's hook secret, Stripe test keys, and the conformance kit's signing keys and fixtures. | spec p3/16 R8 |
| R9 | Artifacts and reports are `p4-gate-*`, `reports/p4-gate.json` and `reports/p4-parity.md`. Phase 1 and 2 reports stay reproducible. | spec p3/16 R9 |
| R10 | Parity v4 covers rows with `target.phase <= 4`, including Phase 3's, and the visible deliberate changes of specs p1–p4. Phase 4 closes only when both pairs pass, the reports are committed, and no row is red or untested. | spec p3/16 R10 |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **The gate list `acceptance/gate/p4.yaml`**: `schema: 1`, `phase: 4`, `topologies: [all-in-one, split]`, `env: { KN_PHASE: "4" }`. It holds every entry of `p3.yaml` in order, with counts measured at `KN_PHASE=4` (`node acceptance/gate/verdict.mjs counts`). Then `kn-modules` (`dir: acceptance/modules`, every case, `timeout` from C9), then `kn-conformance` (`dir: acceptance/modules`, `probes: { conformance.sh: <n> }`, C7). `exclude` is `p3.yaml`'s; an entry that a Phase 4 slice turns live is removed. `timeouts` is `p3.yaml`'s (C9). A slice that adds or removes a case moves the count in its own PR, as before. | no | R2; README → The gate |
| C2 | **The modules suite joins the runner.** `env.sh` maps `kn-modules` to: tenant A's admin, member, tenant B and the platform admin (`admin_a`, `member`, `tenant_b`, `platform`); `CORS_ORIGIN` (as `kn-edge`); `OIDC_ISSUER` (tenant A's issuer); the shell sign-ins `UI_BASE_URL`, `UI_TENANT_SLUG`, `UI_USERNAME`, `UI_PASSWORD`, `UI_MEMBER_USERNAME`, `UI_MEMBER_PASSWORD`, `UI_PLATFORM_TENANT_SLUG`, `UI_PLATFORM_USERNAME`, `UI_PLATFORM_PASSWORD` and `UI_SECURE_ORIGINS=1`; `MODULE_FIXTURE_ORIGIN=https://module-fixture:8443`; `CONFORMANCE_STUB_URL=http://kn-module-stub:8080` (C4); and `probe_common`. `MODULE_ISSUER` stays unset: its default, `API_BASE_URL`'s origin plus `/api/modules`, is the gate's. The suite's `support/run-secrets.ts` registers what it mints, so the scan finds a leak. The runner image installs `acceptance/modules` (`npm ci`), which `test/dockerfile.test.mjs` requires once a committed list names the suite. | no | R2, R8 |
| C3 | **The runner container reaches what Phase 4 adds.** From phase 4, `gate.sh` makes three changes. It starts the runner with `--network-alias module-fixture`, so core's fetches and calls reach the fixture inside the suite's worker on the stack's network (the gate overlays already reset core's `extra_hosts`). It adds `--add-host module-ui.localhost:127.0.0.1`, so a probe's curl reaches the isolated origin through `loopback.mjs` as Chromium does. It reads `compose/test-ca-bundle.test-only.pem` into `KN_GATE_TEST_CA_BUNDLE`, exports it for compose and forwards it to the runner, as the stand-in's CA is from phase 3. Below phase 4 it sets none of these. | no | spec p4/01 C24 left the runner's half to this slice |
| C4 | **The module services join the test stacks.** `compose/modules.yaml` (`x-kn-phase: 4`) defines `kn-module-stub` (spec p4/10 C33), `kn-billing` (slice 12) and `stripe-mock`. Both Phase 4 test overlays include it (`compose/overlays/p4.test.yaml`, `compose/overlays/split.p4.test.yaml`), and each overlay sets the values that name its edge: the stub's `KN_MODULE_JWKS_URL` and `KN_MODULE_API_BASE` (`http://kn:8080/…` all-in-one, `http://kn-edge:8080/…` split), and the same for kn-billing. No module service publishes a port in a gate stack; the gate overlays reset any. The base URL a module service declares is the fixture proxy's: `KN_MODULE_BASE_URL=https://module-fixture:8443/conformance-stub` and `…/kn-billing`. So core fetches and calls each through the TLS host it already trusts (spec p4/10 D5), and no new CA, name or egress entry is needed. kn-billing reaches Stripe only at `http://stripe-mock:12111`, with `stripe-mock`'s test key as its credential. That is a kn-billing test-stack value, and no file outside the test overlays sets it. The stub is installed by URL into tenant A, so its UI runs isolated (spec p4/14). The platform admin registers kn-billing's version by URL in its suite cases (slice 12), so it is a registered version. | no | README → The gate; spec p4/10 X2; R6 |
| C5 | **The platform's images are pinned.** `kn-billing` is a service of the distribution: a released tag, commit and image digest, read through `KN_BILLING_IMAGE` (`distribution.py pin --phase 4` discovers it from `compose/modules.yaml`'s image variable). `kn-module-stub` and `kn-conformance` are services too, though they are not deployables: each is an image of kn-sdk-rust (spec p4/10 C2), listed by tag, commit and digest (`KN_MODULE_STUB_IMAGE`, `KN_CONFORMANCE_IMAGE`). `distribution.py check` then refuses a file whose stub or kit tag differs from the pinned kn-sdk-rust library tag, so the kit tests the SDK the modules are built on. `stripe-mock` is third-party infrastructure, pinned by digest in `compose/modules.yaml`. | no | R5; a tag rule needs a tag, which only a service entry has |
| C6 | **kn-notify's conformance replica** (spec p4/10 X2). kn-notify gains the bootstrap value `KN_NOTIFY_MODULE_CALL_JWKS_URL`. Its default is core's internal module-call JWKS route, as today; when it is set, kn-notify logs one `warn` at startup, and it fetches the JWKS on the first call with an unknown `kid`, never at startup, so readiness does not wait on it. Both Phase 4 gate overlays add `kn-notify-conformance`: a second kn-notify from `KN_NOTIFY_IMAGE` with the value set to `http://kn-conformance:<the kit's listener>/internal/modules/module-call-jwks` (C7). **It shares no state with the platform's kn-notify:** its own database `kn_notify_conformance` on the stack's PostgreSQL (migrated by a one-shot `kn-notify-conformance-migrate`), its own NATS server `nats-conformance`, and no SMTP relay. So its outbox relay and consumers cannot take the platform's rows or durable consumers, and a send it accepts never reaches Mailpit. Its M13 tenant check reads tenant A from core's internal API with the stack's internal token, as the platform's kn-notify does. `kn/tests/compose.rs` asserts that only the gate overlays set the value, that the replica names no platform database, NATS or SMTP host, and that no other service trusts the kit. | no | spec p4/10 X2: the kit must be the JWKS source to sign the calls it checks; a shared store would let the replica send or log mail the platform's kn-notify should have, hiding a failure; the `KN_TLS_EXTRA_CA_FILE` pattern keeps a trust redirect out of every non-gate stack |
| C7 | **Conformance probes.** The kit runs as one long-lived service `kn-conformance` in both Phase 4 gate overlays (`kn-conformance serve`: it holds its signing keys on a volume for the whole run and serves its JWKS and fixtures listener; started by `up`, so it exists before `kn-notify-conformance` first calls it). The service name is project-scoped, so two gate projects on one daemon never collide. `acceptance/modules/conformance.sh` runs `docker compose exec -T kn-conformance kn-conformance run …` once for each of four targets: the stub (`http://kn-module-stub:8080`), the stub's wasm-only version (`--manifest`, spec p4/10 C34), kn-billing (`http://kn-billing:8080`, with slice 12's `kn-conformance.json`), and kn-notify (`--native kn-notify` against `kn-notify-conformance`, with `--fixtures` naming tenant A, which passes its M13 tenant check). Each target's fixtures file (`acceptance/modules/conformance/<target>.json`) lists every check it expects, each `passed` or `skipped` (for the stub, `version.ui`, and `version.wasm-components` for the main version). The probe prints `PASS <target> › <check id>` for an expected pass that passed, and `INFO <target> › <check id> skipped as declared` for an expected skip that skipped. Every other outcome prints `FAIL`: a failure, an error or an unknown status, an undeclared skip, a declared skip that ran, an expected check the kit did not report, and a check the kit reported that the file does not list. The list entry's count is the sum of the four targets' expected passes. `env.sh` maps `kn-conformance` to tenant A's id and base and the compose command. The kit's keys and the tokens it mints are written to the run's secret inventory before the first target runs. | no | README → The gate ("`kn-conformance` green against kn-billing, kn-notify and the stub module"); spec p4/10 X2; R3: only a declared skip is not a failure, and it is never a `SKIP` line |
| C8 | **Phase 4 fixtures are complete before the suites run.** `fixtures.sh` and `scripts/stack-origin.sh` with `KN_PHASE >= 4` set `edge.isolated-ui.origin` to `http://module-ui.localhost:${KN_DEV_HTTP_PORT:-8080}` (spec p4/14 C21, which lands both with slice 14's build and tests them in `scripts/stack-origin_test.sh`). `fixtures.sh` also waits until the module services answer their readiness probes before it writes a fixture, so a missing service fails `fixtures` instead of failing cases one by one. `test/fixtures.test.mjs` covers the wait and the setting. | no | R2; spec p4/14 X1 |
| C9 | **Budgets.** The list starts with `p3.yaml`'s values: `timeouts.run: 270`, Phase 2's literal run budget, and `kn-modules` `timeout: 3600`. Phase 3's measured runs were 160.5 min (all-in-one) and 165.1 min (split), with `kn-automation` at 1481 s and 1422 s (spec p3/16 §9, Budgets). The first Phase 4 diagnostic runs measure the whole run and the `kn-modules` suite. If the longer run plus 50 % exceeds `run`, or the suite's longest time plus 50 % exceeds its `timeout`, the implementer raises them in a kn-dev PR and records the numbers in §9. | no | spec p3/16 C6, D4 |
| C10 | **The manifest schema leaves draft before the last pin.** kn-protocol releases manifest v2 as `2.0.0` and closes PR #1 (spec p4/01 §7: "Slice p4/15 closes it"). kn-core and kn-sdk-rust re-vendor it, and the distribution is re-pinned on them. The gate then proves the schema that ships. | yes (module authors) | spec p4/01 → "Until the Phase 4 gate the schema is a draft" |
| C12 | **The split stack's native module address** (spec p4/07 C16, X4). `compose/overlays/split.p4.yaml` sets `KN_NATIVE_MODULE_URLS=kn-notify=http://kn-notify:8081/modules/kn-notify` on both `kn-core` replicas and restates `kn-core`'s and `kn-identity`'s `environment` with `!override`, without the `KN_NOTIFY_INTERNAL_URL` that `compose/overlays/split.p3.yaml` sets. A released kn-core before slice 07 refuses the new variable and needs the old one, so the change lands with slice 07's kn-dev PR, on the pin that carries slice 07. This slice's gate requires it, and `kn/tests/compose.rs` asserts that the Phase 4 split stack sets `KN_NOTIFY_INTERNAL_URL` on no service. | yes (operators) | spec p4/07 X4 hands the gate stacks this value |
| C11 | **Exit.** These steps run in order once both topology pairs pass in one workflow run. (1) `verdict.mjs merge` writes `reports/p4-gate.json`, and the mapping is frozen as `reports/p4-acceptance-tests.json` and `p4-acceptance-meta.json`. (2) `parity.py --phase 4 --exit` writes `reports/p4-parity.md` with no row red or untested, Phase 3's rows included. (3) One kn-dev PR commits them. The same PR sets ROADMAP's Phase 4 status and [`README.md`](README.md)'s status and row 15 to ✅. It also records in CLAUDE.md rule 10 that the Phase 4 exception has ended, and in `.claude/docs/gate.md` that Phase 4's gate passed. (4) The PR's merge commit is tagged `phase-4`. (5) `allow_auto_merge` is turned off for kn-identity and kn-edge (`gh api -X PATCH repos/kelta-io/<repo> -F allow_auto_merge=false`), and rule 10 applies again as written. The repos' settings are read back to confirm. | no | R10; CLAUDE.md rule 10 → Phase 4 exception |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| A Phase 4 source candidate | Phase 4's repos tag and release after each merge, so a released pin exists; `distribution.yaml` is already `phase: 4` | spec p3/16 D1; kelta-io/kn-dev#524 |
| A gate run against Stripe or a public module host | `stripe-mock` and the module fixture stand in for them (R6) | spec p4/10 C35; README → The gate |
| kn-billing, the stub or `stripe-mock` in the dev stack | they are test doubles or a tenant module; a dev stack used with real tokens must not carry a test key or the fixture's trust | spec p3/15 C18's rule, applied to Phase 4 |

## 5. Open questions

None for Craig. Design calls open to review:

- **D1. Released, not a source candidate** (spec p3/16 D1, unchanged).
- **D2. Module services behind the fixture proxy.** A direct TLS listener for each module service
  would need a name-constrained CA of its own in core's bundle. That is a security path (rule 10,
  as `github-stand-in/certs/`) and adds no coverage. Spec p4/10 D5 already put the stub behind the
  proxy, and kn-billing follows it. The cost is that core reaches a module service only while the
  modules suite's worker runs. That suffices: only that suite installs them, and the conformance
  probes call the modules directly.
- **D3. One conformance probe, four targets, a `PASS` line per check.** The gate counts the kit's
  checks as cases, so a silently skipped check fails the run as a Playwright skip would.
  Expected skips are declared per target in a fixtures file, so the probe has no list of its own.
- **D4. The kn-notify conformance replica is gate-only** (spec p4/10 X2). A local Phase 4 test
  stack runs the kit against the stub and kn-billing, and its kn-notify target is a gate probe.
- **D5. Diagnostics from the first push.** Once `p4.yaml` lands, every push that changes
  `distribution.yaml` runs a Phase 4 gate on `kn-runner` (`gate.yml`'s push trigger). Before
  slices 07–14 are built those runs fail by design. Each still re-runs every Phase 3 case and
  measures the budgets, which is how Phase 3's diagnostics found most of its failures (spec p3/16
  §9). `concurrency: kn-gate` keeps at most one run queued.
- **D6. Phase 3's open defects are this gate's.** Spec p3/16 §9 named three:
  - a failed config backstop closes the edge's tenant authorization for a whole period;
  - `rate_authority FOR UPDATE` waits about 7 s every ~23 min;
  - a list's filter is lost across a manifest re-read.

  Each fails a gate run when it recurs. Each is a fix in its own repo before the last pin (§10),
  not an exclusion.

## 6. Test map

The black-box result of this slice is the gate itself: `gate.yml` with phase 4, both topology
pairs passing, merged into `reports/p4-gate.json`. Its tooling has these tests.

| Rule | Test | Where |
|---|---|---|
| R1, C1 | `acceptance.yml`: `verdict.mjs validate` and `counts` on `p4.yaml` at `KN_PHASE=4`; `list.test.mjs › every committed list validates at its own phase` | kn-dev |
| R2, C2 | `env.test.mjs › every suite and probe script of every committed list has a mapping`, `› kn-modules receives its variables and no other suite's`; `dockerfile.test.mjs › the image installs every suite a list names` | kn-dev |
| C3 | `scripts/gate_test.sh`: at phase 4, the runner has `--network-alias module-fixture` and `--add-host module-ui.localhost:127.0.0.1`, and `KN_GATE_TEST_CA_BUNDLE` reaches compose and the runner by content; at phase 3 none of them | kn-dev |
| C12 | `kn/tests/compose.rs › the phase 4 split stack sets KN_NATIVE_MODULE_URLS and no KN_NOTIFY_INTERNAL_URL` | kn-dev |
| C4, C6 | `kn/tests/compose.rs › the conformance replica shares no database, NATS or SMTP host with the platform`, `› the phase 4 module services are in the test overlays only`, `› no gate stack publishes a module service's port`, `› only the gate overlays set KN_NOTIFY_MODULE_CALL_JWKS_URL`, `› stripe-mock's key is set only in the test overlays` | kn-dev |
| C5 | `scripts/test_distribution.py › pin --phase 4 takes kn-billing and the module infrastructure`, `› the stub and the kit match the pinned kn-sdk-rust tag` | kn-dev |
| C6 | `config::tests::module_call_jwks_url_defaults_to_core_and_warns_when_set` | kn-notify |
| C7 | `acceptance/gate/test/conformance.test.mjs` (a stubbed kit): an expected pass prints `PASS`; a declared skip prints `INFO`, never `PASS` or `SKIP`; a failure, an error, an unknown status, an undeclared skip, a declared skip that ran, a missing check and an unlisted check each print `FAIL`; the kit's keys are in the secret inventory | kn-dev |
| C8 | `fixtures.test.mjs › phase 4 sets the isolated origin and waits for the module services` | kn-dev |
| R9, R10, C11 | `inventory/gen/test_parity.py › phase 4 reads and writes its own files`, `› Phase 3 rows are covered by the phase 4 report` | kn-dev |
| C10 | kn-protocol `scripts/validate.mjs` on the `2.0.0` schema; kn-core's and kn-sdk-rust's vendored-schema checks | kn-protocol, kn-core, kn-sdk-rust |

## 7. Contracts touched

- kn-protocol: the module manifest schema `2.0.0` (C10); no other change.
- `acceptance/gate/schema/gate-list.schema.json`: unchanged. The `fixture` enum gains
  `kn-modules` only if an entry names it.
- `schemas/distribution.schema.json`: unchanged (`kn-billing` is one more service).

## 8. Docs to update

- kn-dev `CLAUDE.md`:
  - Phase 4 test stacks: the module services and `compose/modules.yaml`.
  - Gate runner: the runner's alias, host and CA bundle.
  - `distribution.yaml`: `kn-billing` and the SDK-version rule.
  - At exit, rule 10 (the Phase 4 exception has ended).
- `.claude/docs/gate.md` and `stacks.md`.
- `acceptance/gate/README.md`: the Phase 4 list, the `kn-modules` and `kn-conformance` variables.
- `acceptance/modules/README.md`: the gate's values for its variables, and `conformance.sh`.
- [`README.md`](README.md): row 15 and the status; ROADMAP's Phase 4 status at exit.
- `inventory/README.md`: parity v4.

## 9. Build record

- **2026-11-13, with this spec (C1–C3):**
  - `acceptance/gate/p4.yaml` holds `p3.yaml`'s entries at `KN_PHASE=4`, unchanged counts
    (`verdict.mjs counts`), and `kn-modules` with every case the suite lists today. It has no
    `kn-conformance` entry until C7 exists: an entry for a missing script would fail `counts`.
  - `env.sh` maps `kn-modules`.
  - `gate.sh` gives the runner the alias, the host and the CA bundle from phase 4.
  - The runner image installs `acceptance/modules`.

- **2026-11-14, the wiring (C4, C5, C7, C8; slice 15 implementer):**
  - `compose/kn-billing.yaml` is now `compose/modules.yaml`: profile `modules` (`stripe-mock`,
    `kn-billing`, `kn-module-stub`), profile `conformance` (`kn-module-stub-conformance`,
    `kn-billing-conformance`, each trusting the kit's issuer `http://kn-conformance:9000/api/modules`
    and naming no stack service) and profile `kit` (`kn-conformance`). Local builds default to the
    released tags (kn-billing `v0.2.0`, kn-sdk-rust `v0.37.2`). The installed modules' issuer and
    edge are compose variables (`KN_DEV_MODULES_PLATFORM_ORIGIN`, `KN_DEV_MODULES_EDGE_URL`) with
    the all-in-one defaults; `compose/overlays/split.p4.gate.yaml` sets the split values.
  - Both Phase 4 gate overlays run every module service by `KN_BILLING_IMAGE`,
    `KN_MODULE_STUB_IMAGE` and `KN_CONFORMANCE_IMAGE`, reset builds, build secrets and ports, and
    clear every profile but the kit's; the installed modules start once the edge is healthy.
  - `distribution.py`: the stub and the kit are services of kn-sdk-rust whose tag is the pinned
    `kn-sdk-rust` library's (`sdk_image_problems` in `check`). `pin --phase 4` discovers them and
    kn-billing from the compose image variables, so the pin follows this wiring.
  - **As built, C7: a kit run per target, not `kn-conformance serve`.** kn-sdk-rust is frozen at
    v0.37.2, whose kit has `run` and `version` only and makes its keys per run. So
    `conformance.sh` runs `docker compose run --rm --no-deps -T --use-aliases kn-conformance run …`
    per target (project-scoped, on the stack's network as `kn-conformance`), against a twin of
    each module started to trust the kit; the installed modules trust the stack's issuer and cannot
    be a target. Input fixtures reach the kit on stdin (`--fixtures /dev/stdin`): its image has no
    shell and the daemon cannot see the checkout. Their secret strings are registered in the run's
    secret inventory before the first run. The kit's keys are never written, so there is nothing
    of the kit's to register. `env.sh` maps `kn-conformance` to `COMPOSE` and `REGISTER_SECRET`
    only: no target needs a tenant.
  - Targets and counts: `conformance-stub` 54 (skips `version.ui`, `version.wasm-components`),
    `conformance-stub-wasm` 4 (no base URL, no fixtures), `kn-billing` 48 (the outcomes of
    kn-billing's own CI conformance run at `v0.2.0`). `p4.yaml`'s `kn-conformance` entry counts
    106. Each target runs under 180 s (`RUN_TIMEOUT`), so three fit the probe's 600 s.
  - **As built, C6: the kn-notify target is split only, and follows its release.** In the
    all-in-one stack core's internal API listens on `kn`'s loopback, so a separate kn-notify cannot
    read its settings or tenants. kn-notify's migrations also need core's tables (`public.tenant`,
    `public.platform_user`, `public.module_version`), so the replica's own database needs core's
    schema and tenant A's rows. kn-notify reads the override from kelta-io/kn-notify#62 (the JWKS
    is already fetched lazily, on an unknown `kid`); the replica and its target land in the
    follow-up kn-dev PR below.
  - `fixtures.sh` with `KN_PHASE >= 4` waits for `KN_GATE_MODULE_READY` (default the stub's and
    kn-billing's `/livez` on 8081; the stub's image is distroless and has no healthcheck) before
    the first fixture. Not `/readyz`: an http module fetches the platform's keys on its first
    call, so `/readyz` answers 503 until then (spec p4/10 C8). Gate run 43631074481 stopped in
    `up --wait` on the installed kn-billing's `/readyz` healthcheck, which now reads `/livez` too.
    After `stack-origin.sh` (now passed `KN_PHASE`), it fails unless
    `edge.isolated-ui.origin` reads back as `module-ui.localhost` on the origin's scheme and port.
  - **As built: a fixture failure leaves its evidence** (gate run 43640217369, where split's
    platform first access answered 400 and only a classification left the runner). A supervised
    script that exits with a code no longer closes the run's secret inventory: every supervised
    script registers a value before it prints or sends it, and a registration that fails closes
    the inventory itself; a signal, a spawn failure or the supervisor's deadline still closes it.
    When the fixtures failed before writing their file, `scan-secrets.sh` searches for what they
    registered (`KN_GATE_SECRETS.minted`), so `fixtures.log` and the container logs are scanned
    and kept (R24 holds: nothing unscanned leaves). `fixture-diagnostic.json` also names a refused
    claim's password rules as closed codes (`min-length`, `max-length`, `dictionary`,
    `personal-data`, `confirm-differs`). The fixture password (`Pw-` and 16 random bytes in
    decimal, at least 19 characters) meets kn-core v0.56.0's seeded rules (15 to 128 characters,
    the common-password list, personal data; no character classes).
  - `env.sh kn-modules` also exports `KN_BILLING_URL=http://kn-billing:8080` and `PORTAL_TOKEN`.
  - Tests, against §6's names: C7 `acceptance/gate/test/conformance.test.mjs` (13 cases); C8
    `fixtures.test.mjs › fixtures.sh with KN_PHASE=4` (3 cases); C5
    `test_distribution.py › test_pin_phase_4_takes_kn_billing_and_the_sdk_images`,
    `› test_the_stub_and_the_kit_match_the_pinned_kn_sdk_rust_tag`; C4
    `kn/tests/compose.rs › only_the_p4_test_overlays_run_the_module_services` (test overlays only,
    profiles, loopback ports, the twins name no stack service) and
    `› the_phase_four_gate_overlays_reset_the_fixture_name_and_pass_the_bundle_by_content` (no gate
    port, pinned images, nothing built). No compose file sets a Stripe key: kn-billing's comes from
    the credential the cases create. C6's compose assertions land with the replica.

- **2026-11-14, the kn-notify target (C6, C7; slice 15 implementer):**
  - `compose/overlays/split.p4.gate.yaml` runs `kn-notify-conformance` from `KN_NOTIFY_IMAGE` with
    `KN_NOTIFY_MODULE_CALL_JWKS_URL=http://kn-conformance:9000/internal/modules/module-call-jwks`.
    Its own database `kn_notify_conformance` is created by a one-shot `psql` and migrated first by
    kn-core's migrate (kn-notify's migrations and its seed check read core's `tenant`,
    `platform_user` and module tables) and then by kn-notify's. It has its own `nats-conformance`
    and `mailpit` resolves to loopback. It reads settings and tenants from the platform's core.
  - `conformance-notify.sh` (gate entry `kn-conformance-notify`, split only, with a reasoned
    exclusion on all-in-one) runs `conformance.sh`'s `kn-notify` target: tenant A's row copied
    into the replica's database (`COPY`, as the database superuser), the replica recreated so it
    reads `platform.public-base-url` as set by the fixtures (its NATS gets no `ConfigChanged`),
    then a volume seeded by `docker cp` with the manifest, the fixtures `{tenant: A}` and the
    replica's internal token, and one native kit run with the platform's issuer.
  - The manifest is a copy: a native module serves none. `inputs/kn-notify/` holds kn-notify's
    `kn-module.json` and `kn-package.json`; `distribution.py check` refuses a copy whose version
    is not the pinned kn-notify tag's.
  - Expected: 35 pass. Skipped: the lifecycle checks and `auth.unknown-install` (natives get no
    notice), `auth.route-claim-missing` and every route check (no route), the async-action and
    event checks, `token.only-to-the-api` (no token), and `version.module-routes`, `.settings`,
    `.ui`, `.wasm-components` (the package has none). The first gate run confirms them.
  - Tests: `conformance.test.mjs › the kn-notify target`, `env.test.mjs › kn-conformance-notify`,
    `compose.rs › the_notify_conformance_replica_shares_no_state_with_the_platform`,
    `test_distribution.py › test_the_probes_kn_notify_manifest_carries_the_pinned_version`.

- **The reviewer bot** (2026-11-13, on kelta-io/kn-dev#544): 2 blockers, 4 major and 5 minor,
  all taken.

  | Severity | Finding | Disposition |
  |---|---|---|
  | blocker | The split stack lacks spec p4/07 C16's `KN_NATIVE_MODULE_URLS` and keeps `KN_NOTIFY_INTERNAL_URL` | New C12 and a §10 row: it lands with slice 07's pin, since a released kn-core before slice 07 refuses it |
  | blocker | A kit started per target (`compose run --rm`) cannot be the replica's JWKS source | C7: one long-lived `kn-conformance serve` with persisted keys, started by `up`; C6: kn-notify fetches the JWKS lazily, never at startup |
  | major | `--name kn-conformance` collides across projects on one daemon | C7: a project-scoped compose service, reached by `exec` |
  | major | The replica could take the platform's outbox rows and consumers | C6: its own database, its own NATS, no SMTP relay, asserted in `kn/tests/compose.rs` |
  | major | Not a security slice is wrong: C6 and the CA material are trust anchors | Status line reclassified; the CA bundle and the fixture's certs join rule 10 and CODEOWNERS in this PR |
  | major | C7 leaves other kit outcomes and omitted checks unmapped, and the skip line has no prefix | C7: anything but an expected pass or a declared skip is `FAIL`; the declared skip is an `INFO` line |
  | minor | C8 names one script and a fixed port | C8: both scripts and `${KN_DEV_HTTP_PORT:-8080}`, as spec p4/14 C21, with its test |
  | minor | A tag rule on infrastructure entries | C5: the stub and the kit are services by tag |
  | minor | C9 calls 270 "Phase 3's measured" | C9: Phase 2's literal, with Phase 3's measurements cited |
  | minor | `compose/overlays/split.p4.test.yaml`'s usage omits `compose/overlays/split.p4.yaml` | Fixed in this PR |
  | minor | "verdict.mjs drops `forSlice('p5/…')`" misnames the mechanism | Current state: `verdict.mjs resolve`'s later-phase tag rule |

## 10. Still to do

Each item is done by the named slice's PR or by this slice's implementer once that slice is built.
The gate cannot pass before all of them are done.

| Item | Needs | Who |
|---|---|---|
| ✅ `compose/modules.yaml` with `kn-module-stub` and its overlay values, C4 | the stub image (slice 10) | slice 15 implementer (2026-11-14) |
| ✅ `kn-billing` and `stripe-mock` in `compose/modules.yaml`, C4; `KN_BILLING_IMAGE`, C5 | kn-billing released (slice 12) | slice 15 implementer (2026-11-14) |
| ✅ The stub and kit as services by tag, and the SDK-version check, C5 | kn-sdk-rust's two image jobs (slice 10) | slice 15 implementer (2026-11-14) |
| ✅ `KN_NOTIFY_MODULE_CALL_JWKS_URL` (kelta-io/kn-notify#62), and on split `kn-notify-conformance` with its own database, NATS and no relay, its target and count, C6. The probe's manifest copy follows kn-notify v2.0.2 | kn-notify v2.0.2 | slice 15 implementer (2026-11-14) |
| ✅ `conformance.sh`, its fixtures files, the `kn-conformance` list entry and its count, `env.sh`'s mapping, C7 (stub, wasm-only stub, kn-billing) | `kn-conformance` (slice 10), kn-billing's fixtures (slice 12) | slice 15 implementer (2026-11-14) |
| ✅ `edge.isolated-ui.origin` in `fixtures.sh` and `stack-origin.sh`, C8, and the readiness wait | slice 14 | slice 14 (its C21); slice 15 the wait and the read-back (2026-11-14) |
| `KN_NATIVE_MODULE_URLS` and the `!override` without `KN_NOTIFY_INTERNAL_URL` in `compose/overlays/split.p4.yaml`, and its `kn/tests/compose.rs` assertion, C12 | slice 07's kn-core release | slice 07's kn-dev PR |
| ~~`kn-conformance serve`~~, C7: not needed. kn-sdk-rust is frozen at v0.37.2; the probe runs the kit per target (§9) | — | — |
| Count moves in `p4.yaml` | each slice that adds or removes a case (12, 13, and any re-key) | that slice's PR |
| Manifest schema `2.0.0` and the re-vendor, C10 | slices 01–14 built | slice 15 implementer |
| Fixes for the three Phase 3 defects (D6) | — | kn-sdk-rust/kn-edge (config backstop), kn-core (`rate_authority`), kn-shell (list filter) |
| Budget measurement, C9 | the first diagnostic runs | slice 15 implementer |
| The pin, both pairs, the exit, C11 | everything above | slice 15 implementer |
