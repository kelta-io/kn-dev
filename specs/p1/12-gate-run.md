# P1.12 — Gate run: the Phase 1 suites on both topologies, twice; parity report v1

> **Status:** ✅ Built (2026-11-02). The gate passed: `gate.yml` workflow run 41391314036, both topologies twice on `distribution.yaml` sha256 `967ba029…` (§9 → The gate passed); report `reports/p1-parity.md`. Spec reviewed 2026-11-01. Q1–Q4 decided as recommended (§5) under Craig's
> standing direction to make product calls and keep going; Craig may overturn any of them.
> **Repos:** kn-dev (`distribution.yaml`, the split stack, the gate workflow, the parity report);
> kn-acceptance (the gate list, the gate runner image, the fixtures, the verdict tool; Kelta Next
> support in `identity/` and `platform/`; the `## Inventory rows` tables of the `kn/` suites);
> kn-core, kn-identity, kn-edge (a `Dockerfile` and a published image each; kn-identity and
> kn-edge are security repos) · **Extractor session:** subagent of the kn-dev orchestrator
> session, 2026-11-01 · **Implementer session:** —
> **Reference:** no behavior is ported. The gate's `@contract` cases are kn-acceptance's, proven
> on today's Kelta by its `contract` check (reference build `main-73425a2`). Suites read at
> kn-acceptance `7c8bbca`; stacks read at kn-dev `8dae14f` plus kn-dev#81 (open: the edge in
> `kn serve`, the test stack without `test-edge`).
>
> **Since 2026-11-02 (spec [ops/acceptance-in-kn-dev](../ops/acceptance-in-kn-dev.md)):** Kelta
> Next keeps no compatibility with today's Kelta, so there are no `@contract` cases, no
> `CONTRACT_SUITES` and no `contract` check: R9 is retired, and the gate is every phase suite of
> kn-dev's `acceptance/`. The suites and the gate tooling moved from kn-acceptance into kn-dev:
> read kn-acceptance's `kn/<suite>/` and `kn/gate/` as kn-dev's `acceptance/<suite>/` and
> `acceptance/gate/`, and "the kn-acceptance commit" as the kn-dev commit the gate runs from
> (`distribution.yaml` has no `gate.kn-acceptance`; `KN_GATE_GH_TOKEN` is unused). The rest of this
> spec is the Phase 1 record as built; `CLAUDE.md` → Gate runner and `acceptance/gate/README.md`
> describe the gate as it runs now.

## 1. Scope

Inventory rows: none of its own. The slice gates the 42 `target.phase: 1` rows of
`inventory/features.yaml` and adds no row: the gate tooling is not something today's Kelta does.

This slice turns the Phase 1 gate (ROADMAP → Phases → Phase 1; ROADMAP → Verification: "`@contract`
and the phase's Kelta Next suites green on the pinned distribution, twice in a row; progress
report published") into one recorded, repeatable run. It adds what the gate needs and does not
have yet: the split topology as a stack, `distribution.yaml` (the pinned platform), published
images for every service, a gate runner on `kn-runner` and a parity report generated from the
inventory and the run's results. It ends Phase 1: when the gate passes, the Phase 1 exception of
the agent guide's rule 10 lapses.

### What this slice builds

1. **The gate list**: which cases gate Phase 1, per topology, as data (§The gate cases).
2. **The split stack**: `compose.split.yaml` with the same images and shape a split install
   uses (§The split topology).
3. **`distribution.yaml`** and its tool `scripts/distribution.py` (`pin`, `check`, `env`)
   (§distribution.yaml).
4. **Published images**: kn-core, kn-identity and kn-edge get a `Dockerfile` and an image job;
   kn-dev publishes the all-in-one `kn` image (kn-shell already publishes its image).
5. **The gate runner**: kn-dev's `gate.yml` workflow and `scripts/gate.sh`, and kn-acceptance's
   `kn/gate/` (the list, the runner image, the fixtures, the verdict) (§The gate runner).
6. **Parity report v1**: `inventory/gen/parity.py` and the committed `reports/p1-parity.md`
   (§Parity report v1).

### Assumptions

- Slices 01–11 are ✅ Built before the first gate attempt. Today 09a, 10 and 11 are not
  (§Blockers and prerequisites).
- The `kn-runner` scale set keeps sharing its node's Docker daemon (kn-acceptance
  `contract.yml`): stacks run on the node, outside the runner pod.
- kn-acceptance's suites at the pinned commit are the gate's tests. This slice writes no new
  product test; it writes the fixtures, the list and the tooling around them.

## Terms

| Term | Meaning |
|---|---|
| case | one Playwright test (id: its suite folder, file and title path joined with ` › `, as kn-acceptance's `kn-acc:` ids), or one named case of a `kn/platform/*.sh` probe script (id: `kn/platform/<script> › <case>`) |
| gate case | a case the gate list selects for a topology and does not exclude for it |
| run | one fresh stack of one topology (`down -v`, then `up`), its fixtures, every gate case of that topology once, the verdict, teardown |
| topology pass | two consecutive passing runs of one topology in one job |
| gate pass | both topologies passed on the same `distribution.yaml` hash and kn-acceptance commit |
| attempt | one workflow run of `gate.yml` |

## What green means

- **Every gate case passes, once.** A run passes when every gate case of its topology ends
  `passed` on its first and only attempt. These all fail the run: `skipped` (a `test.skip()` at
  runtime included), `failed`, `timedOut`, `interrupted`, an expected failure (`test.fail`,
  `test.fixme`), `flaky`, and a gate case missing from the results. For a probe script, any line
  other than `PASS` fails the run, and so does a count of `PASS` lines other than the list's.
- **A gate case may not skip.** Today's suites skip a case when an optional fixture is missing
  (the member user, the expired token) or a slice is not built. At the gate every fixture exists
  and every slice is built, so a skip means a broken fixture or an unbuilt slice. A case that
  cannot run on a topology is excluded for it in the gate list, with its reason; Craig reviews
  every exclusion (Q1). A case tagged for a later phase's slice is out by rule instead, with no
  list entry (Q1, amended 2026-11-02; §9 → Later-phase cases by rule).
- **No retries.** Every Playwright run gets `--retries=0`, whatever the suite's config says
  (kn/api's sets 1 under `CI`, X2). The verdict refuses a result with a retry.
- **Twice in a row.** Two consecutive passing runs of a topology in one job, each from fresh
  volumes, on the same `distribution.yaml` hash and kn-acceptance commit. A failed run ends the
  job. Nothing reruns a single case or a single suite: rerunning the job starts a new pair from
  run 1. The two topologies may pass in different attempts (D7), as long as both ran the same
  distribution and the same suites.
- **The same suites everywhere.** `KN_PHASE=1` and `KN_SLICES` unset for every suite (every
  slice built, Phase 2 cases skip): the runner refuses a set `KN_SLICES`. `@contract` cases come
  only from suites in kn-acceptance's `CONTRACT_SUITES`, and the pinned kn-acceptance commit's
  `contract` check must be green, so each one passed on today's Kelta first.

## The gate cases

The gate is `@contract` plus every Phase 1 Kelta Next suite (ROADMAP → "each gate = `@contract` +
that phase's Kelta Next suites green"). The p1 README's gate line (the ~35 UI cases and the router
goldens) names the cases ported from today's `ui/` and `api/` suites; they are a subset (X3).

Counts at kn-acceptance `7c8bbca` (the verdict records the exact list of every run):

| Group | Suite (kn-acceptance) | Gate cases | Topologies |
|---|---|---|---|
| `@contract`, records | `api/` `records/record-crud` 24, `records/list-query` 24, `errors/validation` 17, `user-collection-storage` 3 | 68 | both |
| `@contract`, edge | `api/` `edge/tenant-resolution` 3, `edge/jwt` 4 | 7 | both |
| `@contract`, `/api/me` | `api/` `endpoints/apps-me` | 7 | both |
| `@contract`, OIDC | `api/` `endpoints/oidc` 9, `endpoints/oidc-sessions` 8; `identity/` `sign-in` 7 (5 code + PKCE, 2 refresh rotation) | 24 | both |
| `@contract`, isolation | `platform/` `tenant-isolation` | 4 | both |
| Kelta Next | `kn/api/` (includes the 40 router goldens, `tests/router-golden.spec.ts`) | 158 | both |
| Kelta Next | `kn/edge/` | 50 | both |
| Kelta Next | `kn/identity/` | 112 | both |
| Kelta Next | `kn/platform/` Playwright | 63 | both |
| Kelta Next | `kn/ui/` (includes the 10 files of the p1 README's gate line: 49 cases, among them the 35 numbered in `kn/ui/README.md`) | 108 | both, less the exclusions |
| Kelta Next | `kn/platform/` probes: `package-rows`, `provisioning`, `reconcile`, `user-tables`, `identity-bootstrap`, `identity-startup`, `identity-sessions` | ≈60 | both |
| Kelta Next | `kn/platform/settings-propagation.sh` | 3 | all-in-one (X1) |
| Kelta Next | `kn/platform/edge-lifecycle.sh`, lifecycle group | 3 | split |

In all: 110 `@contract` cases, 491 Kelta Next Playwright cases and ≈66 probe cases, about 667
per run.

**Not gate cases** (the list's `exclude:` entries; each states why):

| Case | Why | Topologies |
|---|---|---|
| `api/tests/records/include.spec.ts` (4 `@contract`) | `core.query.includes` is Phase 2 (spec p1/08 C33) | both |
| `api/tests/edge/pat.spec.ts` (4 `@contract`) | `edge.pat-auth` is Phase 2 (spec p1/10 Q1) | both |
| `platform/tests/presence.spec.ts` (1 `@contract`) | `edge.realtime` is Phase 2 | both |
| `identity/tests/portal.spec.ts` (4), `identity/tests/oidc-federation.spec.ts` (2) | magic-link, portal and federation rows are Phase 5 | both |
| `api/tests/endpoints/config-webhooks.spec.ts` (1), `api/tests/messaging/availability-event.spec.ts` (1) | `notify.ses-feedback` Phase 5, `alerting.availability-matcher` Phase 6 | both |
| `kn/ui` `setup-hub.spec.ts › filter tab narrows the visible groups` | needs two setup groups; Phase 1 seeds only `core` | both |
| `kn/ui` `security.spec.ts › sign-in works with the issuer on its own origin` | needs the issuer on its own origin | all-in-one |
| `kn/platform/edge-lifecycle.sh`, lifecycle group | the all-in-one `kn` starts the edge and core together | all-in-one |
| `kn/platform/edge-lifecycle.sh`, PROXY group (`CASES=proxy`) | needs an edge with `KN_EDGE_PROXY_PROTOCOL=required` behind a trusted sender, the homelab front (§4); kn-edge's framing tests cover it | both |
| `kn/platform/settings-propagation.sh` | needs a replica's own edge (X1) | split |

An excluded case may still run (a Phase 2 `@contract` case skips itself on Kelta Next); its
outcome is recorded and does not count.

### The gate list (kn-acceptance `kn/gate/p1.yaml`)

Data, next to the tests it names, so a PR that renames a test fixes the list in the same commit:

```yaml
# The Phase 1 gate cases (kn-dev spec p1/12). Read by the gate runner and the verdict.
phase: 1
env: { KN_PHASE: "1" }                 # KN_SLICES must be unset
suites:                                # in run order (§The gate runner → Order)
  - { id: kn-api,      dir: kn/api }
  - { id: kn-edge,     dir: kn/edge }
  - { id: kn-identity, dir: kn/identity }
  - { id: contract-api,      dir: api,      grep: "@contract", env: { E2E_STACK: kelta-next } }
  - { id: contract-identity, dir: identity, grep: "@contract", env: { E2E_STACK: kelta-next } }
  - { id: contract-platform, dir: platform, grep: "@contract", env: { E2E_STACK: kelta-next } }
  - { id: kn-platform, dir: kn/platform }
  - { id: kn-ui,       dir: kn/ui }
  - id: kn-probes
    probes: { package-rows.sh: <n>, provisioning.sh: <n>, reconcile.sh: <n>, user-tables.sh: <n>,
              identity-bootstrap.sh: <n>, identity-startup.sh: <n>, identity-sessions.sh: <n> }
  - { id: settings-propagation, probes: { settings-propagation.sh: 3 }, topologies: [all-in-one] }
  - { id: edge-lifecycle, probes: { edge-lifecycle.sh: 3 }, env: { CASES: lifecycle }, topologies: [split] }
exclude:
  - { case: "api/tests/records/include.spec.ts › *", why: "core.query.includes is Phase 2 (spec p1/08 C33)" }
  - { case: "kn/ui/tests/shell/security.spec.ts › * › sign-in works with the issuer on its own origin",
      topologies: [all-in-one], why: "needs the issuer on its own origin" }
  # … one entry per row of the table above
timeouts: { … }                        # seconds, §The gate runner → Steps
```

`<n>` is the number of `PASS` lines the script prints when every case passes; the implementer
measures it. The list's JSON Schema is `kn/gate/schema/gate-list.schema.json` (§7).

## The split topology

### What exists and what is missing

| Piece | Today | Missing |
|---|---|---|
| Split binaries | `kn-core`, `kn-identity`, `kn-edge` (`crates/*/src/main.rs`), each with `serve`; core and identity with `migrate` | — |
| Images | `kn` builds from source in compose; kn-shell publishes `ghcr.io/kelta-io/kn-shell:<version>` on `v*` tags (ts-ci `image`) | no `Dockerfile` or image job in kn-core, kn-identity, kn-edge; `kn` is never published; the Rust CI template has no image job |
| Stack | `compose.yaml` (all-in-one) and `compose/overlays/test.yaml` | no split stack file |
| Internal URLs | the variables exist: edge `KN_CORE_URL`, `KN_IDENTITY_URL`, `KN_IDENTITY_INTERNAL_URL`, `KN_SHELL_URL` (spec p1/10 → Bootstrap config); identity `KN_CORE_URL`, `KN_IDENTITY_INTERNAL_PORT` (spec p1/09a) | values for a split stack |
| Internal token | `KN_INTERNAL_TOKEN`, one dev value | the same value in edge, core and identity |
| Assertion keys | the edge signs with `KN_EDGE_ASSERTION_SIGNING_KEY_FILE` (the test-only PEM of kn-dev#81); `kn serve` derives the public half | core and identity need `KN_ASSERTION_PUBLIC_KEYS` written out in split, and a check that it matches the PEM |
| Issuer on its own origin | the edge and identity support it (spec p1/10 → Matching 1); `kn/ui`'s split case waits for it | a stack that uses it |
| Bootstrap | `kn bootstrap` is "a Job from the `kn` image" in split (agent guide) | a stack that runs it so |

### The design

The split stack has the shape the homelab `kelta-next/` app will deploy (§4: the manifests are not
in this slice), with Compose standing in for Kubernetes:

| Service | Image | Replicas | Kubernetes equivalent |
|---|---|---|---|
| `postgres`, `nats` | `distribution.yaml` → `infrastructure` (today's compose digests) | 1 | CNPG cluster, the NATS release |
| `kn-core-migrate` | kn-core, `migrate` | one-shot | Job (hook) |
| `kn-identity-migrate` | kn-identity, `migrate`; after `kn-core-migrate` | one-shot | Job (hook) |
| `kn-bootstrap` | kn, `bootstrap`; after both migrations | one-shot | Job |
| `kn-core` | kn-core, `serve` | 2 (D3) | Deployment |
| `kn-identity` | kn-identity, `serve` | 1 | Deployment |
| `kn-edge` | kn-edge, `serve` | 1 | Deployment behind the ingress |
| `kn-shell` | kn-shell | 1 | Deployment |

- **Origins.** The app on `http://app.localhost:8080`, the issuer base on
  `http://auth.app.localhost:8080` (empty path: its own host). Two origins, one site, as in
  production (spec p1/11 A3; kn/ui README). Browsers and curl resolve `*.localhost` to loopback,
  `*.localhost` is a secure context without flags, and kn-identity treats it as a loopback host
  for its cookies; so no `UI_SECURE_ORIGINS` flag and no TLS (D2).
- **Values.** `KELTA_AUTH_ISSUER_URI=http://auth.app.localhost:8080` for edge, core, identity,
  bootstrap and shell. Edge: `KN_CORE_URL=http://kn-core:8080`,
  `KN_IDENTITY_URL=http://kn-identity:8080`, `KN_IDENTITY_INTERNAL_URL=http://kn-identity:8081`,
  `KN_SHELL_URL=http://kn-shell:8080`, `KN_EDGE_PUBLIC_SCHEME=http`, PROXY off. Identity:
  `KN_CORE_URL=http://kn-core:8080`, `KN_IDENTITY_INTERNAL_PORT=8081`. `KN_INTERNAL_TOKEN`: the
  dev value of `compose.yaml`, in all three.
- **Keys.** The edge reads the test-only PEM of kn-dev#81 as a Compose secret
  (`KN_EDGE_ASSERTION_SIGNING_KEY_FILE`). Core and identity get its public half as a literal
  `KN_ASSERTION_PUBLIC_KEYS` in `compose.split.yaml`; `kn/tests/compose.rs` checks that the two
  match, as it checks the test stack's today. Identity's `JWK_SET`, `KN_IDENTITY_HASH_KEY` and
  `KELTA_ENCRYPTION_KEY`: `compose.yaml`'s dev values.
- **Images only.** Every service names `image: ${KN_CORE_IMAGE:?…}` (and `KN_IDENTITY_IMAGE`,
  `KN_EDGE_IMAGE`, `KN_SHELL_IMAGE`, `KN_IMAGE` for bootstrap), set by
  `scripts/distribution.py env`. The split file has no `build:`.
- **Shared infrastructure.** `postgres` (with the role init script), `nats` and the volumes move
  to `compose/infra.yaml`, which `compose.yaml` and `compose.split.yaml` both `include`, so the
  two topologies run the same database and NATS definitions. `compose.yaml` keeps working as
  today (`docker compose up --build --wait`).

Files (kn-dev):

| File | What | Who uses it |
|---|---|---|
| `compose/infra.yaml` | `postgres`, `nats`, volumes | both stacks (`include`) |
| `compose.yaml` | all-in-one, as today | dev, small installs, the gate |
| `compose/overlays/test.yaml` | all-in-one test override, as today | kn-acceptance suites, the gate |
| `compose.split.yaml` | split, the table above; publishes `kn-edge` on `127.0.0.1:${KN_DEV_HTTP_PORT:-8080}` | split installs copy it; dev; the gate |
| `compose/overlays/split.test.yaml` | split test override: `KN_IDENTITY_DIRECT_LOGIN_ALLOWED=true` on `kn-identity`, first access by claim link on `kn-bootstrap` | the gate, local split runs |
| `compose/overlays/gate.yaml` | all-in-one gate override: `image: ${KN_IMAGE:?}` on `kn`, `kn-migrate`, `kn-bootstrap`; `image: ${KN_SHELL_IMAGE:?}`; `kn` replicas 2; `ports: !reset []` everywhere | the gate |
| `compose/overlays/split.gate.yaml` | split gate override: `ports: !reset []` everywhere | the gate |

## distribution.yaml

One releasable platform (ROADMAP → Repos): every deployable by digest, the libraries they are built
with, the third-party images and the gate's test inputs. Data only; a tool writes and checks it.

```yaml
# kn-dev/distribution.yaml — one releasable Kelta Next platform (ROADMAP → Repos; spec p1/12).
# Written by `scripts/distribution.py pin`; checked by `scripts/distribution.py check` in CI;
# read by the stacks through `scripts/distribution.py env`. Never edit a digest by hand.
schema: 1
name: phase-1
services:                          # deployables: tag, commit, image by digest
  kn:          { repo: kelta-io/kn-dev,      commit: <sha>, image: ghcr.io/kelta-io/kn@sha256:<digest> }
  kn-core:     { repo: kelta-io/kn-core,     tag: v0.19.1, commit: <sha>, image: ghcr.io/kelta-io/kn-core@sha256:<digest> }
  kn-identity: { repo: kelta-io/kn-identity, tag: v0.4.1,  commit: <sha>, image: ghcr.io/kelta-io/kn-identity@sha256:<digest> }
  kn-edge:     { repo: kelta-io/kn-edge,     tag: v0.1.3,  commit: <sha>, image: ghcr.io/kelta-io/kn-edge@sha256:<digest> }
  kn-shell:    { repo: kelta-io/kn-shell,    tag: v0.1.0,  commit: <sha>, image: ghcr.io/kelta-io/kn-shell@sha256:<digest> }
libraries:                         # every kelta-io git dependency of a service, discovered by `pin`
  kn-sdk-rust: { repo: kelta-io/kn-sdk-rust, tag: v0.11.5,    commit: <sha> }
  kn-sdk-web:  { repo: kelta-io/kn-sdk-web,  tag: v0.1.0,     commit: <sha> }
  pingora:     { repo: kelta-io/pingora,     tag: 0.9.0-kn.3, commit: <sha> }
infrastructure:                    # third-party images of the stacks
  postgres: postgres:15@sha256:<digest>
  nats:     nats:2.11.9-alpine@sha256:<digest>
gate:                              # what the gate runs the platform with
  kn-acceptance: { repo: kelta-io/kn-acceptance, commit: <sha> }
  playwright: mcr.microsoft.com/playwright:v1.64.1-noble@sha256:<digest>
```

(The tags above are illustrative: the first pin takes whatever is current.)

- **`kn`** is the all-in-one image, built by kn-dev from `kn/` at `commit`; its `kn/Cargo.toml`
  pins the crate tags of `services` and `libraries`, so both topologies run the same code.
- **Who writes it.** `scripts/distribution.py pin` (Python 3.12 + PyYAML, like `inventory/gen/`):
  takes the service tags (from `kn/Cargo.toml` and the shell's tag, or `--set kn-core=v0.19.2`),
  resolves each tag to its commit (`git ls-remote`), each image to its digest (the registry),
  and discovers `libraries` from each service's manifests at its tag (`Cargo.toml` git
  dependencies and `[patch]`, `package.json` git dependencies). A pin is a kn-dev PR, like
  today's pin bumps; its CI runs `check`.
- **`check`** (kn-dev CI job `distribution`, on every PR that changes `distribution.yaml`,
  `kn/Cargo.toml`, `kn/Cargo.lock` or a compose file; and in the gate's preflight) fails when:
  the file breaks its schema; a tag does not resolve to its commit; an image's
  `<name>:<commit>` does not resolve to its digest; `kn/Cargo.toml` at the `kn` commit names a
  tag other than the file's for any `kelta-io` dependency; two services' manifests name
  different tags of one library; a compose file's infrastructure image differs from
  `infrastructure`; the Playwright image's version differs from `@playwright/test` in any
  kn-acceptance `package.json` at the pinned commit.
- **How the stacks read it.** `eval "$(python3 scripts/distribution.py env)"` exports one
  variable per service image (`KN_IMAGE`, `KN_CORE_IMAGE`, …: the name upper-cased, `-` to
  `_`, plus `_IMAGE`; no hand-kept list). `compose.split.yaml` and the gate overrides read only
  these. The dev all-in-one stack keeps building from source unless `compose/overlays/gate.yaml` is added.
- **How the gate proves the pins it ran.** The preflight runs `check` and refuses a kn-acceptance
  checkout other than `gate.kn-acceptance.commit`. After `up`, before any fixture, the runner
  reads every container's image digest (`docker inspect`) and fails the run on any difference
  from the file. `gate.json` records the file's sha256, the kn-dev commit, the kn-acceptance
  commit, every container's image digest per run, and the workflow run; the parity report prints
  them.

## The gate runner

### Where it lives

- **kn-dev** owns the platform and the stacks: `.github/workflows/gate.yml` and
  `scripts/gate.sh <topology> <run>` (one run: stack, pins, fixtures, suites, verdict,
  teardown). `gate.sh` also runs on a developer's machine with Docker.
- **kn-acceptance** owns the tests: `kn/gate/` holds the gate list, its schemas, the runner
  image's `Dockerfile`, `loopback.mjs`, `fixtures.sh` and `verdict.mjs` (with its tests).

### The workflow (`gate.yml`)

- **Triggers:** `workflow_dispatch`, and a push to `main` that changes `distribution.yaml`. Not on
  pull requests: an attempt takes hours (D10).
- **Runs on** `kn-runner`; `concurrency: { group: kn-gate, cancel-in-progress: false }`;
  `permissions: { contents: read, packages: read }`; secret `KN_DEPLOY_KEYS` (it gains
  kn-acceptance's, kn-shell's and kn-sdk-web's read-only deploy keys for the checkout and
  `check`).
- **Jobs:** `all-in-one` and `split`, in parallel, each on its own runner pod: preflight, then
  run 1, then run 2 (`gate.sh`). Then `report` (`needs` both, `if: always()`): merges the four
  verdicts into `gate.json` and uploads the artifact `p1-gate-<run id>-<attempt>` (retention 90
  days). Every job has `timeout-minutes`; every step runs under `timeout -k 30`.
- **Project names** are fixed per topology (`kn-gate-all-in-one`, `kn-gate-split`), so a run
  first removes a stack a dead pod left (`down -v --remove-orphans`), as `contract.yml` does.

### The runner container

Every fixture, suite and probe runs in one container on the stack's network:

- **Image:** kn-acceptance `kn/gate/Dockerfile`, `FROM` `distribution.yaml` →
  `gate.playwright` (by digest), plus `npm ci` of every suite folder, `psql` 15, `jq`, and the
  Docker CLI with the Compose plugin (the probes stop and start services; the first-access
  script copies the claim link). Built by the job at the pinned kn-acceptance commit, never
  pushed.
- **Chromium** is the one in the pinned Playwright image, matching `@playwright/test` 1.64.1.
  Nothing downloads a browser at gate time; `npx playwright install` is never run.
- **Reaching the edge:** no gate stack publishes a host port, so parallel gate stacks and
  developers' stacks on the same daemon never collide. Inside the container, `loopback.mjs` (a
  Node TCP pipe, no extra package) listens on `127.0.0.1:8080` and forwards to the edge
  (`kn:8080` in all-in-one, `kn-edge:8080` in split); `--add-host` maps `app.localhost` and
  `auth.app.localhost` to `127.0.0.1` for Node's resolver (Chromium and curl resolve
  `*.localhost` themselves). The browser therefore sees exactly the origins the stack is
  configured with: `http://localhost:8080` (all-in-one) or `http://app.localhost:8080` and
  `http://auth.app.localhost:8080` (split).
- The Docker socket is mounted into the container: the same trust the `kn-runner` pod already
  has, no more.

### Fixtures (per run)

| Fixture | Made by | For |
|---|---|---|
| the platform admin with a password (claim link redeemed) | `kn/platform/identity-first-access.sh` | every suite |
| a second tenant whose admin is not the platform admin | the same script with `TENANT_SLUG` | `@contract` isolation, `kn/api`, `kn/ui` |
| the app origin in the SPA client's redirect URIs and in `identity.cors.allowed-origins` | kn-dev `scripts/stack-origin.sh` (kn-dev#81) with `STACK_ORIGIN` and `ISSUER` of the topology | `kn/ui`, browser cases of `kn/identity` |
| the body-refresh test client | `kn/platform/identity-refresh-client.sh` | `api/` `oidc-sessions`, `kn/identity` |
| direct login on (the platform setting; the deployment key is set by the `*.test.yaml` override) | `kn/gate/fixtures.sh` | `api/` `@contract`, `kn/api` |
| a member user and a user without `API_ACCESS` | `kn/gate/fixtures.sh` (core's users API and claim links) | `kn/ui` unauthorized and bootstrap cases |
| an expired access token of the suite admin | `kn/gate/fixtures.sh`: a test client with `accessTokenTtlSeconds: 60` and the API audience; the admin signs in with it during fixtures; the runner starts `contract-api` no sooner than 180 s later | `api/tests/edge/jwt.spec.ts › an expired token is 401` |
| the database superuser for the probes | the stack's dev values | `kn/platform` probes |

Passwords are random per run (`openssl rand`), held in a `0600` env file on a tmpfs in the runner
container, never printed and never in an artifact. `kn/gate/env.sh` maps the fixtures to each
suite's variables (their READMEs list them).

### Steps and timeouts

Defaults in the gate list's `timeouts:` (data); `gate.sh` wraps each step in `timeout -k 30`.

| Step | Timeout |
|---|---|
| Job (one topology: preflight and two runs) | 420 min |
| Preflight: `distribution.py check`, the kn-acceptance pin, that commit's `contract` check green | 5 min |
| Pull the images by digest | 15 min |
| Build the runner image | 20 min |
| Per run: remove a leftover stack | 5 min |
| `up --no-build --wait` | 10 min |
| Verify the running image digests | 2 min |
| Fixtures | 10 min |
| `kn-api` 30 · `kn-edge` 15 · `kn-identity` 30 · `contract-api` 30 · `contract-identity` 10 · `contract-platform` 10 · `kn-platform` 20 · `kn-ui` 55 (its `globalTimeout` is 50) | as listed |
| Each probe script | 10 min |
| Verdict | 2 min |
| Container logs, `down -v` (always) | 5 min |
| `report` job | 15 min |

### Order

`kn-api`, `kn-edge`, `kn-identity`, `contract-api`, `contract-identity`, `contract-platform`,
`kn-platform`, `kn-ui`, the probes, `settings-propagation` (all-in-one), `edge-lifecycle`
(split, last: it stops services). Every suite runs even when an earlier one failed, so a failed
run reports everything; the run still fails.

### Results

Each run writes `out/<topology>/run-<n>/`: per suite the Playwright JSON report and the HTML
report, per probe script its output, `cases.json` (the resolved gate cases: `playwright test
--list` per suite, the probe counts), `images.json` (the running digests), `logs/<container>.log`
and `verdict.json`. `verdict.mjs` writes the verdict and a Markdown summary for
`$GITHUB_STEP_SUMMARY` (the failed cases first). The `report` job merges the four verdicts into
`gate.json`; it marks the gate passed only when both topologies passed on one distribution hash
and one kn-acceptance commit. A topology passed in an earlier attempt counts when its
`gate.json` matches (the merge takes both files).

## Parity report v1

Generated, never hand-kept: `inventory/gen/parity.py` reads `inventory/features.yaml`,
`inventory/sources/acceptance-tests.json` (from `extract_acceptance.py` at the pinned
kn-acceptance commit), `reports/p1-gate.json` and the Phase 1 specs' §3 tables, and writes
`reports/p1-parity.md`. A kn-dev CI check regenerates it and fails on any difference, so neither
file can be edited by hand.

Contents:

1. **The run:** distribution name and sha256, every image digest, the kn-dev and kn-acceptance
   commits, the workflow runs, the dates, the four run verdicts.
2. **The cases:** per suite and topology, gate cases and passes in each run; the exclusions with
   their reasons.
3. **The Phase 1 rows**, one line each, with a state per topology:

   | State | When |
   |---|---|
   | green | at least one gate case maps to the row and every mapped gate case passed in both runs. A case maps to a row when an `## Inventory rows` entry of its suite README names the row and the case's file (all its cases) or its file and title path |
   | red | a mapped gate case failed |
   | untested | no gate case maps to the row, and it has no `untestable:` note |
   | untestable | a `notes` line `untestable: <why>` (the report quotes it: the evidence is the repo tests it names) |

   Deferred parts are listed under their row from `notes` lines `deferred: <what> — <phase or
   slice> (<spec ref>)`, a new convention `check.py` learns (report-only). The implementer seeds
   them from the Phase 1 specs' §4 and decisions, at least: `edge.jwt-auth` PATs (Phase 2, spec
   p1/10 Q1); `core.query.record-crud` and `list-query` includes (Phase 2, spec p1/08 C33);
   `shell.setup-hub` favorites and menu groups, `shell.end-user-shell` tenant branding (Phase 2,
   spec p1/11 §4 and Q3); the setup hub's filter case (Phase 2, a second setup group).
4. **Deliberate changes a client sees:** every row of a Phase 1 spec's §3 whose "Visible to a
   client?" cell starts with "yes" (the template: such a change "goes into the parity report").

The exit needs no Phase 1 row red or untested. Today 17 of the 42 rows map to no gate case (16 of
them without an `untestable:` note), because `kn/api`, `kn/edge` and `kn/identity` have no
`## Inventory rows` table yet (P5).

## Exit

Phase 1 ends when all of these hold:

1. **Gate passed:** `gate.json` shows both topologies passed (two consecutive clean runs each)
   on one `distribution.yaml` and one kn-acceptance commit.
2. **Report published:** a kn-dev PR commits `reports/p1-gate.json` and the generated
   `reports/p1-parity.md`, with no Phase 1 row red or untested; it is merged, and the merge
   commit is tagged `phase-1` (Q3).
3. **Status lines:** ROADMAP → Phase 1 says passed, with the date and the report; this spec is
   ✅ Built; the p1 README's row 12 and gate line (X3) are updated.
4. **Rule 10's Phase 1 exception lapses**, in the same change: `allow_auto_merge` off on
   kn-identity and kn-edge (`gh api -X PATCH repos/kelta-io/<repo> -F allow_auto_merge=false`);
   auto-merge disabled on every open PR that touches a security path in any repo (`gh pr merge
   --disable-auto`); the exception paragraph and step 7's "except during Phase 1" removed from
   the agent guide.

## Blockers and prerequisites

Known open findings that fail gate cases today (fixes in flight, 2026-11-01):

| # | Finding | Fails | Fix |
|---|---|---|---|
| F1 | core's own body limit answers a plain-text `413`, not the envelope | `kn/edge` limits cases, `kn/api` error cases | kelta-io/kn-sdk-rust#19 (open, `v0.11.5`), then kn-core and `kn` pins |
| F2 | Pingora's own early `400` comes without the edge's envelope | `kn/edge` errors cases | kelta-io/pingora#2 and kelta-io/kn-edge#5 merged (`v0.1.3`); kelta-io/kn-acceptance#26 (open); `kn` must pin kn-edge `v0.1.3` |
| F3 | core answers `500` for a user collection with no fields of its own | `kn/api` collections cases, `kn/ui` wizard cases | kelta-io/kn-core#30 (open, `v0.19.1`) |

Prerequisites (this slice's work, or other slices' open work):

| # | What | Where |
|---|---|---|
| P1 | The edge in `kn serve` and the test stack without `test-edge` | kn-dev#81 (open, needs a rebase) |
| P2 | Slices 09a (kelta-io/kn-identity#11 follow-ups), 10 and 11 ✅ Built | their specs |
| P3 | Images: a `Dockerfile` in kn-core, kn-identity and kn-edge (the shape of `kn/Dockerfile`: static musl on distroless, busybox `wget`); the Rust CI template's `image` input; the `kn` image from kn-dev; every package grants kn-dev's workflows read access | kn-dev, kn-core, kn-identity, kn-edge; built (§9 → P3; the read access granted 2026-11-01, §9 → kn-dev step 4) |
| P4 | `identity/` and `platform/` run their Phase 1 `@contract` cases on Kelta Next (`E2E_STACK=kelta-next`, as `api/` does) and join `CONTRACT_SUITES` after passing on today's Kelta twice (Q2, X4) | kn-acceptance |
| P5 | `## Inventory rows` tables in `kn/api`, `kn/edge` and `kn/identity`, and complete ones in `kn/platform` and `kn/ui`; then `extract_acceptance.py --sync-features` | kn-acceptance, kn-dev |
| P6 | `settings-propagation.sh` drops its split mode (X1); the stale "not yet run" headers of the `kn/platform` scripts | kn-acceptance |

### Work by repo, in order

1. Blockers F1–F3 merged and pinned; P1 merged; P2.
2. kn-dev: the Rust CI template's `image` inputs (`image`, `image-name`, `image-push`: `tags`
   by default as in ts-ci, or `main` for kn-dev's `kn`), with selftest cases; `kn.yml` publishes
   `ghcr.io/kelta-io/kn:<commit>` from `main`.
3. kn-core, kn-identity, kn-edge: `Dockerfile` and `image: true` in `ci.yml`; a release tag each
   (security repos: kn-identity, kn-edge, under rule 10 as it stands).
4. kn-dev: `distribution.yaml`, `scripts/distribution.py` and its tests, the `distribution` CI
   job; the first pin.
5. kn-dev: `compose/infra.yaml`, the split and gate compose files, `kn/tests/compose.rs` checks.
6. kn-acceptance: `kn/gate/` (P4, P5, P6 alongside).
7. kn-dev: `gate.yml`, `scripts/gate.sh`; the first attempt.
8. kn-dev: `inventory/gen/parity.py` and its tests, the `deferred:` notes, the report PR; Exit.

## 2. Behavior to keep

The gate's rules. Nothing here is behavior of today's Kelta.

| # | Rule | Source |
|---|---|---|
| R1 | A gate case is a case the gate list (`kn/gate/p1.yaml`) selects for a topology and does not exclude for it. Every exclusion names its reason, and its topologies when it applies to one only. | ROADMAP → Verification |
| R2 | A run passes only when every gate case ends `passed` on its first attempt. Skipped, failed, timed out, interrupted, expected-failure, flaky and missing gate cases fail it; so does a probe line other than `PASS`, or a `PASS` count other than the list's. | this spec |
| R3 | Every Playwright run of the gate has `--retries=0`; the verdict refuses a result with a retry. | this spec |
| R4 | The gate cases of a run are resolved before it starts (`playwright test --list`, the probe counts) and recorded; a resolved gate case absent from the results fails the run. | this spec |
| R5 | An excluded case's outcome is recorded and does not count. | this spec |
| R6 | A topology passes after two consecutive passing runs in one job, each from fresh volumes, on one `distribution.yaml` hash and one kn-acceptance commit. A failed run ends the job; nothing reruns a single case or suite. | ROADMAP → Verification ("twice in a row") |
| R7 | The gate passes when both topologies passed on the same `distribution.yaml` hash and kn-acceptance commit. Phase 5 has the narrow, independently source-proved split-only fixture binding in spec p5/23 R4a. | ROADMAP → Phase 1 ("both topologies") |
| R8 | Every suite runs with `KN_PHASE=1` and `KN_SLICES` unset; the runner refuses a set `KN_SLICES`. | this spec |
| R9 | *Retired 2026-11-02 (no `@contract` cases, spec ops/acceptance-in-kn-dev).* `@contract` gate cases come only from suites in `CONTRACT_SUITES`, and the preflight fails unless the pinned kn-acceptance commit's `contract` check is green. | kn-acceptance README (a `@contract` test passes on today's Kelta first) |
| R10 | The all-in-one gate stack is `compose.yaml` + `compose/overlays/test.yaml` + `compose/overlays/gate.yaml`: `kn` ×2 and kn-shell from the pinned images. | ROADMAP → Application architecture |
| R11 | The split gate stack is `compose.split.yaml` + `compose/overlays/split.test.yaml` + `compose/overlays/split.gate.yaml`: the services of §The split topology, every one from a pinned image, bootstrap from the `kn` image. | agent guide (`kn bootstrap` as a Job from the `kn` image) |
| R12 | The gate never builds a platform image: it pulls by digest, and a container whose image digest differs from `distribution.yaml` fails the run before the fixtures. | this spec |
| R13 | No gate stack publishes a host port. | this spec |
| R14 | Split: the app is on `http://app.localhost:8080` and the issuer base on `http://auth.app.localhost:8080`. All-in-one: `http://localhost:8080` and `http://localhost:8080/auth`. The browser sees these origins unchanged. | spec p1/11 A3; kn/ui README |
| R15 | Split: the edge signs with the test-only key file; core and identity trust only its public half, written in `compose.split.yaml`, which matches the key; `KN_INTERNAL_TOKEN` is the same in edge, core and identity. | spec p1/10 → Assertion; spec p1/04 Q6 |
| R16 | Only `compose/overlays/test.yaml` and `compose/overlays/split.test.yaml` set `KN_IDENTITY_DIRECT_LOGIN_ALLOWED`. | spec p1/09a Q8 |
| R17 | `distribution.yaml` lists every service (tag, commit, image digest), every `kelta-io` library the services build with (tag, commit), the stacks' third-party images and the gate's test inputs (kn-acceptance commit, Playwright image digest). | ROADMAP → Repos |
| R18 | `distribution.py check` fails on each condition of §distribution.yaml → check, and runs on every kn-dev PR that changes `distribution.yaml`, `kn/Cargo.toml`, `kn/Cargo.lock` or a compose file. | this spec |
| R19 | The stacks get platform images only from `distribution.py env`; only `distribution.py pin` writes `distribution.yaml`. | agent guide rule 1 |
| R20 | `gate.json` records the `distribution.yaml` sha256, the kn-dev and kn-acceptance commits, every container's image digest per run, each run's verdict and the workflow runs. | this spec |
| R21 | Every gate job has `timeout-minutes` and every step a `timeout` (§Steps and timeouts). | agent guide rule 8; CI timeout rule |
| R22 | Chromium comes only from the pinned Playwright image; nothing downloads a browser during a gate run. | this spec |
| R23 | One attempt at a time (`concurrency: kn-gate`); a run removes its project's leftover stack first and tears down whatever happened. | kn-acceptance `contract.yml` |
| R24 | A run's passwords and tokens are random per run, never printed, and never in an artifact or a log the gate keeps. | agent guide rule 5 |
| R25 | `reports/p1-parity.md` is generated by `parity.py` from `features.yaml`, `acceptance-tests.json`, `gate.json` and the Phase 1 specs; a CI check regenerates it and fails on a difference. | inventory README ("the parity report counts green inventory rows") |
| R26 | Each Phase 1 row gets one state per topology: green, red, untested or untestable (§Parity report v1); deferred parts are listed from `deferred:` notes. | this spec |
| R27 | The Exit holds only with the gate passed (R7) and no Phase 1 row red or untested. | this spec |
| R28 | When the gate passes, `allow_auto_merge` is off on kn-identity and kn-edge, open security-path PRs lose auto-merge, and the agent guide's Phase 1 exception is removed. | agent guide rule 10 |

## 3. Deliberate changes

Against today's gate practice (kn-acceptance `contract.yml`, `make contract`):

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | A skipped case fails the gate (today `make contract` passes a skipped `@contract` test). | no | a skip at the gate means a missing fixture or an unbuilt slice |
| C2 | No retries (today kn/api retries once under `CI`; kelta CI's `ui/` config retries once). | no | "twice in a row" means two clean runs, not two runs with retries |
| C3 | The stack runs published images by digest; nothing is built (today `make up` pulls tags, compose builds `kn`). | no | the gate must test what a split install runs |
| C4 | Two topologies. | no | ROADMAP → Phase 1 |
| C5 | The gate is `@contract` plus every Phase 1 Kelta Next suite, not only the UI cases and the router goldens of the p1 README's gate line. | no | ROADMAP → Phases ("each gate = `@contract` + that phase's Kelta Next suites green"); X3 |
| C6 | The parity report is generated from the inventory and the results. | no | the inventory README's definition of done |

## 4. Not in this slice

| What | Why |
|---|---|
| The homelab `kelta-next/` manifests (ArgoCD app, CNPG database, sealed secrets, the ingress with PROXY and TLS, NetworkPolicies) | deploy work; this slice fixes the shape they mirror (§The split topology) |
| The edge's PROXY group and `KN_EDGE_PUBLIC_SCHEME=https` | need the homelab front; kn-edge's own tests cover the framing (spec p1/10 C20) |
| OIDF conformance | kn-identity's `conformance.yml` (spike e); slice 09a's ✅ needs it, the gate does not run it |
| The nightly progress report (ROADMAP → Acceptance) | later; parity report v1 is per gate |
| Load, latency and soak | not a Phase 1 gate criterion |
| Reference suites (untagged `ui/`, `api/`, …) on Kelta Next | reference tests describe today's Kelta only (ROADMAP → Acceptance) |
| A platform module registry and `distribution.yaml` seeding a fresh install | ROADMAP → "`distribution.yaml` only seeds a fresh install"; Phase 4 and later |

## 5. Open questions

### Product decisions for Craig

- **Q1. The exclusions.** *Recommendation:* accept §The gate cases → Not gate cases as listed: the
  later-phase `@contract` cases (17), the setup-hub filter case, the topology-only cases, the
  PROXY group. Any later exclusion needs your OK and shows in the parity report. **Decided (2026-11-01): as recommended.**
  **Amended (Craig, 2026-11-02): later-phase cases by rule.** A case tagged for a later phase's
  slice (`@p2-05`) is out of an earlier phase's gate by rule, with no per-case OK and no list
  entry; it is reported as "later phase" and counted apart from the exclusions. An exclusion for
  any other reason still needs Craig's OK (§9 → Later-phase cases by rule).
- **Q2. The 11 `@contract` cases of `identity/` and `platform/`.** They are tagged but not in
  `CONTRACT_SUITES`, so no check has proven them on today's Kelta, and those suites cannot target
  Kelta Next yet. *Recommendation:* they gate Phase 1. P4 adds Kelta Next support and
  `CONTRACT_SUITES += identity platform` (proven twice on today's Kelta); a case that cannot pass
  on today's Kelta loses its tag and moves to a `kn/` suite. **Decided (2026-11-01): as recommended. A case that loses its tag is listed in the parity report.**
- **Q3. Where the report lives.** *Recommendation:* committed in kn-dev (`reports/p1-parity.md`,
  `reports/p1-gate.json`) with the merge commit tagged `phase-1`; the gate artifacts expire
  after 90 days, the commit does not. **Decided (2026-11-01): as recommended.**
- **Q4. Flakes.** *Recommendation:* no flake allowance and no quarantine at the gate: a flaky
  case fails its attempt. It is fixed, or excluded with your OK (Q1). **Decided (2026-11-01): as recommended.**

### Design calls (recommended; the reviewer may overturn)

- **D1. Stack files.** One compose file per topology plus a test and a gate override each, with
  the infrastructure in one included file. A single parameterized file would need conditional
  services; Compose cannot drop a service an override does not know.
- **D2. Loopback names, not service names.** `*.localhost` gives two origins on one site,
  secure contexts without flags, working cookies and the production shape. The alternative
  (`http://kn-edge:8080` with `--unsafely-treat-insecure-origin-as-secure`) needs full Chromium,
  a flag per origin, and cannot put the issuer on another origin of the same site.
- **D3. Two serving replicas.** `kn` ×2 (all-in-one) and `kn-core` ×2 (split), so every gate case
  runs against more than one process holding the registries: the stale-registry pitfall (agent
  guide rule 3) fails the gate, not production. The edge, identity and the shell stay at one; a
  probe that needs one process names its replica in the list.
- **D4. Each service publishes its own image** from its repo, on its `v*` tag (`<version>` and
  `<commit>`), like kn-shell. The image is the release a split install pulls. kn-dev building
  every image would rebuild from git at the gate and make kn-dev a build farm.
- **D5. Libraries discovered, not listed.** `pin` reads them from the services' manifests at
  their tags; `check` fails when two services disagree. No hand-kept list (rule 1).
- **D6. Split responsibilities.** The workflow and the stacks in kn-dev (it owns
  `distribution.yaml` and the compose files); the list, fixtures, runner image and verdict in
  kn-acceptance (they change with the tests).
- **D7. Pairs per topology.** A gate pass needs both topologies' pairs on one distribution, not
  all four runs in one attempt: a split-only failure then reruns only split.
- **D8. Schemas with their writer.** `distribution.schema.json` in kn-dev `schemas/`; the gate
  list's and `gate.json`'s in kn-acceptance `kn/gate/schema/`. These are tool files with one
  writer and one reader, not interfaces between services; rule 9's kn-protocol home would add a
  release step with no service consumer. If rule 9 is meant literally here, they move to
  kn-protocol `schemas/tooling/` unchanged.
- **D9. A Node forwarder in the runner container** instead of publishing ports or sharing the
  edge's network namespace (`--network container:` cannot take `--add-host`).
- **D10. Triggers.** Manual and on a `distribution.yaml` change on `main`; never per pull
  request. Each repo's own CI keeps gating its PRs.

### Contradictions with other docs

- **X1. `settings-propagation.sh`'s split mode.** Its header says the split URLs "name `kn-core`
  replicas", but kn-core accepts only the edge's signed `Kn-Assertion`: a bearer token sent
  straight to a core replica is refused. *Resolution:* the script runs on the all-in-one gate
  stack, where each `kn` replica runs its own edge (D3: two replicas); its split mode is
  removed (P6). On split, every gate case runs against two core replicas instead.
- **X2. `kn/api/playwright.config.ts` retries once under `CI`.** *Resolution:* the gate passes
  `--retries=0`; the config stays for developer runs.
- **X3. The p1 README's gate line** names the ~35 UI cases and the router goldens; ROADMAP's
  "each gate = `@contract` + that phase's Kelta Next suites" names more. *Resolution:* ROADMAP
  wins; the README line becomes "`@contract` and every Phase 1 Kelta Next suite (spec p1/12),
  green twice in a row on both topologies" when this spec is accepted.
- **X4. kn-acceptance's README** says `@contract` runs on both stacks, but `identity/` and
  `platform/` have no `E2E_STACK` support and are not in `CONTRACT_SUITES`. *Resolution:* P4
  (Q2).
- **X5. `kn/ui/README.md` → Running** installs Chromium with `npx playwright install`.
  *Resolution:* the gate uses the image's browser; the README gains a "At the gate" note.

## 6. Test map

| Rule | Test or check | Where |
|---|---|---|
| R1, R5 | `verdict.test.mjs › an excluded case's failure does not count`, `› an exclusion without a reason is refused`; the list's schema check | kn-acceptance `kn/gate/` unit tests (`node --test`), in its CI |
| R2 | `verdict.test.mjs › a skipped / failed / timed-out / interrupted / expected-failure / flaky gate case fails the run`, `› a probe SKIP fails the run`, `› a probe PASS count other than the list's fails the run` | kn-acceptance `kn/gate/` unit tests |
| R3 | `verdict.test.mjs › a result with a retry fails the run`; `gate.sh` passes `--retries=0` (`gate.sh --dry-run` output test) | kn-acceptance unit test; kn-dev `scripts/gate_test.sh` |
| R4 | `verdict.test.mjs › a resolved case missing from the results fails the run` | kn-acceptance unit test |
| R6, R7 | `verdict.test.mjs › merge: one failed run fails the topology`, `› merge: different distribution hashes never pass`, `› merge: pairs from two attempts on one hash pass` | kn-acceptance unit test |
| R8 | `gate.sh` refuses a set `KN_SLICES` (`scripts/gate_test.sh`) | kn-dev script test, in CI |
| R9 | *Retired 2026-11-02.* preflight refuses a kn-acceptance commit whose `contract` check is not green (`scripts/gate_test.sh` with a stubbed `curl`: the newest `contract.yml` run's `contract` job, through the Actions API, §9 → step 7, difference 3) | kn-dev script test |
| R10, R11, R13 | `kn/tests/compose.rs › gate_overrides_publish_no_port`, `› split_services_use_pinned_images_only`, `› split_has_no_build`, `› gate_all_in_one_runs_two_kn_replicas` | kn-dev `kn` tests (read the compose files, `kn.yml`) |
| R12, R20 | the gate's "verify the running image digests" step; `verdict.test.mjs › gate.json carries the hashes and digests` | gate run; kn-acceptance unit test |
| R14 | `kn/tests/compose.rs › split_origins_are_loopback_names`; in the gate, `kn/ui` `security.spec.ts › sign-in works with the issuer on its own origin` (split) | kn-dev `kn` tests; gate run |
| R15 | `kn/tests/compose.rs › split_assertion_public_key_matches_the_edge_key`, `› split_internal_token_is_shared` | kn-dev `kn` tests |
| R16 | `kn/tests/compose.rs › only_test_overrides_allow_direct_login` (extends today's check to the split files) | kn-dev `kn` tests |
| R17, R18 | `scripts/test_distribution.py` (fixtures for each `check` failure: wrong commit, wrong digest, `kn/Cargo.toml` mismatch, two library tags, infrastructure drift, Playwright version drift); the `distribution` CI job | kn-dev Python tests (`unittest`), in CI |
| R19 | `test_distribution.py › env names every service image`; `kn/tests/compose.rs › split_services_use_pinned_images_only` | kn-dev tests |
| R21 | `ci-template-selftest.yml`'s timeout rule over `gate.yml`; `gate.sh` wraps every step (`scripts/gate_test.sh`) | kn-dev CI |
| R22 | `kn/gate` test: the runner `Dockerfile` starts `FROM` the pinned digest and never runs `playwright install`; `gate.sh` never runs it either (`scripts/gate_test.sh --dry-run`) | kn-acceptance unit test; kn-dev script test |
| R23 | `gate.yml` `concurrency`; `gate.sh`'s leftover removal and `always()` teardown (`scripts/gate_test.sh --dry-run`) | kn-dev |
| R24 | `fixtures.sh` writes secrets only to its `0600` env file (`kn/gate` test); at the end of each run `gate.sh` searches the run's output for that run's secrets and fails the run on a hit, before anything is uploaded | kn-acceptance unit test; gate run |
| R25 | `inventory/gen/test_parity.py` (fixture `gate.json` and rows); the CI job `parity` regenerates `reports/p1-parity.md` and diffs | kn-dev Python tests, CI |
| R26 | `test_parity.py › green / red / untested / untestable`, `› deferred lines listed`, `› visible changes collected from §3` | kn-dev Python tests |
| R27 | `test_parity.py › exit fails with a red or untested row`; the report PR's CI | kn-dev |
| R28 | the Exit PR's checklist; `gh api repos/kelta-io/kn-identity --jq .allow_auto_merge` and the same for kn-edge answer `false` | Exit, by hand (recorded in the PR) |
| C1–C6 | covered by R2, R3, R12, R7, R1 and R25 | as above |
| all | the gate itself: two passing runs per topology, `gate.json` | `gate.yml` on `kn-runner` |

## 7. Contracts touched

None in `kn-protocol` (D8): no service API, event or schema changes. New tool formats, each with a
JSON Schema next to its writer:

- `distribution.yaml` — kn-dev `schemas/distribution.schema.json`.
- the gate list — kn-acceptance `kn/gate/schema/gate-list.schema.json`.
- `gate.json` — kn-acceptance `kn/gate/schema/gate-result.schema.json`; read by kn-dev
  `parity.py`.

## 8. Docs to update

- kn-dev `CLAUDE.md`: a "Split stack (`compose.split.yaml`)" section, a "`distribution.yaml`"
  section, a "Gate run (`gate.yml`)" section; the Rust CI template's `image` inputs; at Exit,
  rule 10's Phase 1 exception and step 7's wording removed.
- kn-dev `README.md`: the split stack and the gate in the quick start.
- kn-dev `ROADMAP.md` → Phase 1: passed, with the date and `reports/p1-parity.md` (Exit).
- kn-dev `specs/p1/README.md`: row 12's status; the gate line (X3).
- kn-dev `inventory/README.md`: `parity.py`, `reports/`, the `deferred:` notes convention.
- This spec's status line.
- kn-acceptance `README.md`: `kn/gate/`, `CONTRACT_SUITES` with `identity` and `platform`;
  `kn/gate/README.md` (new); the `## Inventory rows` tables of `kn/api`, `kn/edge`,
  `kn/identity` (P5); `kn/ui/README.md` (X5); `kn/platform/README.md` (X1, the stale headers).
- kn-core, kn-identity, kn-edge `CLAUDE.md`: the image and how it is released.
- Inventory: no row turns green in `features.yaml` itself (it has no Kelta Next status field);
  the parity report is where rows turn green.

## 9. As built

### P3: published service images (build 2026-11-01)

What was built (design call D4; Work by repo steps 2–3):

- **kn-dev#86, the Rust CI template's image inputs.** `rust-ci.yml` gains `image`, `image-name`
  (default: the repo's name) and `image-push`:
  - `tags`, the default as in ts-ci: on a `v*` tag push, `:<version>` and `:<commit sha>`.
  - `main`: on a push to `main`, `:<commit sha>`.
  - The `Image` job builds the `Dockerfile` in `working-directory` on every run that changes the
    Rust paths. It adds the `org.opencontainers.image.source` and `.revision` labels and writes
    the pushed digest to the job summary.
  - The template dropped its top-level `permissions`. Every other job sets `contents: read`, and
    `Image` inherits the caller's grant, so a caller grants `packages: write` on its `uses` job.
  - `ci-template-selftest.yml` gained the job `Image job` (`selftest-image.sh`): 12 cases for the
    tags each event pushes, and 5 BuildKit cases for how the deploy keys reach a `Dockerfile`.
- **kn-core#32** (tag `v0.19.3`, the coordinator's), **kn-identity#15** (`v0.4.2`) and
  **kn-edge#7** (`v0.1.5`): a `Dockerfile` and a `.dockerignore` in each, in `kn/Dockerfile`'s
  shape:
  - The split binary as static musl on `distroless/static:nonroot` (uid 65532), plus busybox's
    `wget`. The base images are pinned by the same digests as `kn/Dockerfile`'s.
  - `ENTRYPOINT` is the binary and `CMD serve`. Exposed ports: kn-core 8080, kn-identity 8080
    and 8081, kn-edge 8080.
  - `ci.yml` sets `image: true`, grants `packages: write`, and adds `tags: ["v*"]` to the push
    trigger.
  - Each repo's `CLAUDE.md` gained "Image and releases".
  - kn-identity moved its kn-core pins to `v0.19.3`, so the kn-core image and the kn-core
    library kn-identity links are one release (D5's check).
  - Locally, each image built and ran: `--help`, and `serve` without config exits `78`.
- **kn-dev#88, the `kn` image.** `kn.yml` sets `image: true`, `image-name: kn` and
  `image-push: main`. `kn/Dockerfile` takes the same three credential paths as the services; the
  `github_token` secret is now optional, so compose keeps building with it.

Published (from each Image job's log):

| Image | Tags | Digest |
|---|---|---|
| `ghcr.io/kelta-io/kn-core` | `0.19.3`, `87e829a2bf900325a1acd0395edc96bdc8b2c5d9` | `sha256:c4b98c2b9ff78b5c5f0fb73cf2e77762be666955c7d1a2942d5aa06534431036` |
| `ghcr.io/kelta-io/kn-identity` | `0.4.2`, `ce53ab95baf0ec3e796098c453a8d94c75649a0a` | `sha256:555a3b00429bce3a04e149feeed78c70cd067f411afc94faac7d384b8eef8dd3` |
| `ghcr.io/kelta-io/kn-edge` | `0.1.5`, `6b8a6b7f0eb9d365ed58024a3cc15677acf433fb` | `sha256:afbcab87c835d8979c0c02691fa37a1f28bdca0724b5c23ff1d83bb5bfa39df4` |
| `ghcr.io/kelta-io/kn` | `403570862bddfed85d57965dad8396d99be3f23a` (kn-dev#88) | `sha256:e1014867963e826c1ae7e99819fb92dd80c51f434f10e4b5544b5264abf31cd3` |

Differences from the spec, and what later steps need to know:

1. **One SSH id per private repo.** A deploy key reads one repo, and GitHub takes the first key
   an agent offers. So `--ssh default` alone cannot serve a build that reads two private repos.
   - The Image job forwards each key of `KN_DEPLOY_KEYS` alone under its repo's name
     (`--ssh <repo>=<key>`), plus all of them as `default`.
   - Each `Dockerfile` mounts `type=ssh,id=<repo>,target=/run/kn-ssh/<repo>` for each private
     repo it builds with, and routes `https://github.com/kelta-io/<repo>` through that socket.
   - Without per-repo sockets, it falls back to the default agent, then to the BuildKit secret
     `github_token`. The git and SSH settings live on a tmpfs, and GitHub's host key is pinned.
   - The mount lines are a short list next to `Cargo.toml`'s git dependencies. A missing one
     fails the PR's Image job, so a new private dependency cannot drift unnoticed.
2. **The `kn` image exists only for some commits.** `kn.yml` builds it only on `main` commits
   that change `kn`'s paths (its `paths` input). So `distribution.py pin` takes the latest such
   commit, not `main`'s head; `check` resolves `kn:<commit>` as before.
3. **Tag and commit forms.** The tag images are `:<version>` without the `v`, and
   `:<full commit sha>` (`github.sha`). The `kn-*` repos mix lightweight and annotated tags
   (kn-identity `v0.4.0` and kn-edge `v0.1.5` are annotated). `distribution.py` must peel a tag
   (`<tag>^{}` in `git ls-remote`) before it compares the commit.
4. **A service is also a library.** kn-identity, kn-dev's `kn` and the split stack all link or
   run kn-core. D5's "two services' manifests name different tags of one library" check must
   also compare kn-identity's kn-core pin with the kn-core service tag.
5. **Build cost and cache.** Every PR that changes the Rust paths now also runs a release build,
   in parallel with the Rust job: 4–5 min per service on the runner pool. The cargo registry,
   git and per-repo target caches are BuildKit cache mounts on the node's shared Docker daemon,
   so a tag build reuses `main`'s layers: kn-core `v0.19.3` pushed within seconds. A PR build
   writes the same target cache a release build reads. Since only trusted branches build there,
   this is accepted for Phase 1.
6. **GHCR read access for kn-dev** (P3's last item) needs the package settings page: there is
   no REST endpoint for a package's Actions access. Every package stays private. Each package
   (`kn-core`, `kn-identity`, `kn-edge`, `kn-shell`) needs kn-dev added with the Read role
   under Manage Actions access. `kn` is kn-dev's own package.

### kn-acceptance: the gate list, fixtures and verdict (build 2026-11-01)

The kn-acceptance half of the slice ("Work by repo" step 6, P4, P5, P6), by an implementer
subagent of the kn-dev orchestrator session. The kn-dev half (`gate.yml`, `scripts/gate.sh`, the
split stack, `distribution.yaml`, the parity report) is not built yet.

| PR | What |
|---|---|
| kelta-io/kn-acceptance#28 | P6: `settings-propagation.sh` without its split mode (X1); the probes' "not yet run" headers point at the gate |
| kelta-io/kn-acceptance#29 | P5: `## Inventory rows` tables in `kn/api`, `kn/edge`, `kn/identity`; `kn/platform` and `kn/ui` complete |
| kelta-io/kn-dev#89 | P5: the inventory regenerated from them (`extract_acceptance.py --sync-features`) |
| kelta-io/kn-acceptance#30 | P4: `identity/` and `platform/` run their Phase 1 `@contract` cases on Kelta Next (`E2E_STACK=kelta-next`) and join `CONTRACT_SUITES` |
| kelta-io/kn-acceptance#31 | step 6: `kn/gate/` list (`p1.yaml`), schemas, `verdict.mjs`, `loopback.mjs`, the runner image |
| kelta-io/kn-acceptance#36 | step 6: `kn/gate/fixtures.sh`, `env.sh`, `scan-secrets.sh`; `kn/edge`'s revoked-token case joins the gate |

**P4.** No `@contract` case lost its tag. The `contract` check passed on today's Kelta on the PR
run and on main after the merge (`5982bc1`), and a `gh run rerun` of the PR run (run
41365321993, attempt 5) passed too.

#### The gate cases, counted

Counted at kn-acceptance `4cb9ee1` (after #32–#35) with `KN_PHASE=1`, `KN_SLICES` unset and
every fixture set (`playwright test --list` per suite; the probes' `PASS` lines from their
`CASES`). `p1.yaml` records the listed counts, and `verdict.mjs resolve` refuses a run whose
listing differs. #36 made `kn/edge`'s revoked case a gate case; no listed count changed.

| Suite | Listed | Gate cases, all-in-one | Gate cases, split |
|---|---:|---:|---:|
| `kn-api` | 158 | 158 | 158 |
| `kn-edge` | 53 | 53 | 53 |
| `kn-identity` | 112 | 112 | 112 |
| `contract-api` | 109 | 99 | 99 |
| `contract-identity` | 14 | 8 | 8 |
| `contract-platform` | 5 | 4 | 4 |
| `kn-platform` | 63 | 51 | 51 |
| `kn-ui` (2 setup tests included) | 110 | 108 | 109 |
| `kn-probes` (`PASS` lines: package-rows 12, provisioning 7, reconcile 5, user-tables 10, identity-bootstrap 13, identity-startup 11, identity-sessions 1) | 59 | 59 | 59 |
| `settings-propagation` | 3 | 3 | — |
| `edge-lifecycle` (lifecycle group) | 3 | — | 3 |
| In all | | **655** | **656** |

`contract-api` is 68 records + 7 edge + 7 `/api/me` + 17 OIDC; `contract-identity` is the 7
sign-in cases plus the suite's tenant setup test.

**Later-phase exclusions (Q1).** Counting found 12 more cases (6 entries) that skip at Phase 1
by design or cannot run yet. They were proposed (`status: proposed`, which the gate cannot pass
with), and Craig accepted all six on 2026-11-01 (kelta-io/kn-acceptance#37): each tests a feature
of a later phase, and the entries no longer carry `status: proposed`. Since 2026-11-02 five of
them are later-phase cases by rule and have no entry; only the streams case is still listed
(§Later-phase cases by rule, below):

| Case | Why |
|---|---|
| `kn/platform/tests/tier-precedence.spec.ts › *` (7) | governor limits and tiers are Phase 2: every case skips below `KN_PHASE=2` (spec p1/04) |
| `kn/platform/tests/streams.spec.ts › the other kept streams keep their names, subjects and retention` | no stream besides `KELTA_RECORDS` and `KN_CONFIG` is kept by Phase 1 (spec p1/05 R14) |
| `kn/platform/tests/settings-api.spec.ts › settings API › map settings are client settings` | `ui.map.*` is seeded from Phase 2 (spec p1/04 C18, R12) |
| `› member edits own user value` | profile and user setting values are not in Phase 1 (spec p1/04 Q29) |
| `› portal user cannot read admin settings` | needs a portal user's token; portal sign-in is Phase 5 |
| `kn/platform/tests/lost-event.spec.ts › the search index sees every committed create` | search is Phase 2 (spec p1/05 Q18) |

#### `verdict.mjs`

`node kn/gate/verdict.mjs <command>` with `--list <file>` (default `p1.yaml`) and `--root <kn-acceptance checkout>`:

| Command | Reads | Writes |
|---|---|---|
| `validate` | the list | — (prints the counts) |
| `plan --topology <t>` | the list | the topology's steps as JSON on stdout: `id`, `kind`, `dir`, merged `env`; Playwright `args` (`--retries=0`, `--grep=…`), `cases`, `timeout`; probes `scripts` with `pass` and `timeout` |
| `resolve --run-dir <d>` | `meta.json`, each `<suite>/list.json` | `cases.json` (every listed case, gate or excluded, and the problems found at list time) |
| `verdict --run-dir <d>` | `meta.json`, `images.json`, `cases.json`, `<suite>/results.json`, `<suite>/<script>.out` and `.rc` | `verdict.json` (`gate-result.schema.json#/$defs/run`), `summary.md` |
| `merge --out <gate.json> <file>…` | run verdicts and earlier `gate.json` files | `gate.json` |

Exit codes: `0` valid or passed, `1` not passed, `2` an unusable input or bad usage, `3` an
internal error. Case ids are `<dir>/<file> › <title path>` (` [<project>]` only on a collision);
probe ids `<dir>/<script> › <case>`. An exclusion pattern matches the whole id; `*` is the only
wildcard.

#### Fixtures

`fixtures.sh` makes the fixtures of §Fixtures in one step, and `env.sh <suite id> [<script>] --
<command>` maps them to each suite's variables and mints the suite's access tokens when the step
starts. Beyond §Fixtures' table, built because the suites need it:

- **A token client.** The CLI client's access tokens last 15 minutes and a suite runs up to 55, so
  the fixtures add `kn-gate-tokens` (the CLI client with 2 h tokens) to `identity.clients`, and
  `env.sh` mints every suite token with it.
- **Expired tokens.** Two, not one: `api/` reads the suite admin's (the platform admin's) and
  `kn/edge` tenant A's. `env.sh` holds `contract-api` and `kn-edge` until both are two minutes
  past their `exp`, so gate.sh needs no 180 s rule.
- **More accounts.** Tenant A's admin gets the username `gate-a-admin` (`kn/identity`'s sign-in by
  username), a second tenant A admin (`kn/platform`'s `SECOND_TOKEN`), and the forced-change
  accounts (`identity-sessions.sh`); a confidential client `kn-gate-confidential`
  (`identity-bootstrap.sh`'s client-secret cases); the edge CORS origin
  `https://cors.example.test` (`kn/edge`). `kn/edge`'s revoked case gets `REVOCABLE_TOKEN` from
  a sign-in of its own, since it ends that grant.
- **The secret scan (R24).** The secrets live only in the runner container, so the scan is
  kn-acceptance's `scan-secrets.sh <path>…`: the fixtures file's passwords and tokens and every
  token `env.sh` minted, searched as fixed strings; it names a file, never a secret.

#### Left for kn-dev (`gate.yml`, `scripts/gate.sh`)

- Build the runner image from the pinned kn-acceptance commit (`docker build -f
  kn/gate/Dockerfile --build-arg PLAYWRIGHT_IMAGE=<gate.playwright> .`).
- Start one runner container per run on the stack's network with the Docker socket, `--add-host
  app.localhost:127.0.0.1 --add-host auth.app.localhost:127.0.0.1`, a tmpfs for the fixtures
  file, the kn-dev checkout at the path the compose command names, and every `*_IMAGE` variable
  of `distribution.py env` (Compose interpolates every file of the command, so `compose run` and
  `compose cp` in the probes and fixtures need them). Start `node kn/gate/loopback.mjs --target
  <kn|kn-edge>:8080` in it and wait for its `loopback: listening` line.
- Write `meta.json` and, after the digest check, `images.json`; run `fixtures.sh` (inputs
  `KN_GATE_TOPOLOGY`, `KN_GATE_COMPOSE`, `KN_GATE_SECRETS`, `KN_GATE_STACK_ORIGIN`,
  `KN_GATE_PG_PASSWORD`).
- Per step of `verdict.mjs plan`: export the step's `env`, then through `env.sh`: `playwright
  test --list --reporter=json <args>` to `<suite>/list.json`; after every listing `verdict.mjs
  resolve`; then each suite with `--reporter=json` (`PLAYWRIGHT_JSON_OUTPUT_NAME=<suite>/results.json`)
  and its `args`, and each probe script's stdout and exit code to `<suite>/<script>.out` and
  `.rc`, each under its `timeout`. Every suite runs even after a failure.
- `verdict.mjs verdict`, then `scan-secrets.sh` over everything the run wrote, then upload; the
  `report` job runs `verdict.mjs merge`.
- The split stack files (`compose.split*.yaml`, `compose/overlays/gate.yaml`, `compose/infra.yaml`) do not
  exist yet; `env.sh` assumes their service names (`kn-core`, `kn-identity`, `kn-edge`,
  `kn-core-migrate`, `kn-bootstrap`, `nats`) and `http://kn-identity:8080/actuator/info`.

#### Corrections to this spec

- **Counts** (§The gate cases): `kn/edge` lists 53, not 50; `kn/platform` Playwright lists 63, of
  which 12 are the later-phase exclusions above (51 gate cases); `kn/ui` lists 110 with its 2 setup
  tests; the probes print 59 `PASS` lines. Per run 655 (all-in-one) and 656 (split), not about
  667.
- **Not gate cases**: 12 more cases in 6 entries, accepted by Craig (above); since 2026-11-02, 1
  entry (§Later-phase cases by rule).
- **Timeouts**: the gate list's `timeouts:` are seconds (as §The gate list says); §Steps and
  timeouts gives minutes. `p1.yaml` holds seconds.
- **The runner image** also needs `htpasswd` (apache2-utils, installed) and `script`
  (util-linux, in the base image) for `identity-bootstrap.sh`. The Playwright noble image's
  `psql` is 16, not 15; the probes need 15 or later.
- **Fixtures**: the token client and the second expired token (above). The fixtures run Compose
  inside the runner container (`compose cp` for the claim link, `compose run` for bootstrap and
  migrate), so the container needs the compose files and the image variables.
- **`contract` scheduling**: kn-acceptance's `contract` workflow (`concurrency: kn-ref`) keeps one
  pending run, and any newer request (a push to main included) cancels it. Q2's "one PR run plus
  one `gh run rerun`" needs a quiet moment: other pushes cancelled the rerun several times.

### kn-dev step 4: `distribution.yaml` (build 2026-11-01)

- **The file, its schema and its tool**: `distribution.yaml`, `schemas/distribution.schema.json`,
  `scripts/distribution.py` (`pin`, `check`, `env`, and `get <dotted.key>` for gate.sh) with
  `scripts/test_distribution.py` (31 `unittest` cases on a fake of the repos and registries: one
  per `check` failure, the pin rules, `env`, peeled tags).
- **CI**: the workflow `distribution` (job `distribution`) on every PR and `main` push that
  touches the file, `kn/Cargo.toml`, `kn/Cargo.lock`, a compose file or the tool: the tests, then
  `check` with the job's token (`packages: read`). Python 3.12 comes from uv 0.13.1 (release asset
  by sha256), the packages from `scripts/requirements-distribution.txt` (hashed): `kn-runner` has
  Python 3.8 and no PyYAML.
- **The first pin** (kn-dev `bf9af96`, the newest `main` commit with a `kn` image):

  | Service | Tag | Commit | Digest |
  |---|---|---|---|
  | `kn` | — | `bf9af9693a43` | `sha256:0278b254bc18…` |
  | `kn-core` | `v0.19.3` | `87e829a2bf90` | `sha256:c4b98c2b9ff7…` |
  | `kn-edge` | `v0.1.5` | `6b8a6b7f0eb9` | `sha256:afbcab87c835…` |
  | `kn-identity` | `v0.4.2` | `ce53ab95baf0` | `sha256:555a3b00429b…` |
  | `kn-shell` | `v0.1.0` | `ad4b224d66af` | `sha256:27c1d0c644af…` |

  Libraries: kn-sdk-rust `v0.11.5`, kn-sdk-web `v0.1.0`, pingora `0.9.0-kn.3`. The gate's
  kn-acceptance commit is its `main` at the pin; the first gate attempt re-pins it to a commit
  with `kn/gate/` and a green `contract` check.

Differences from the spec:

1. **`get`**, a fourth command: gate.sh reads `gate.playwright` and `gate.kn-acceptance.commit`
   with it instead of parsing YAML.
2. **`path`** on a service (`kn: { …, path: kn }`): the folder its build reads, so discovery and
   the `kn/Cargo.toml` check read `kn/` and not kn-dev's spikes.
3. **Which repos are services.** A first pin (no file yet) takes `kn`, every repo `kn/Cargo.toml`
   pins that has an image `ghcr.io/kelta-io/<repo>:<commit>` at that tag (pingora has a
   `Dockerfile` but no image, so it is a library), and every compose git build context
   (kn-shell). Later pins keep the file's services.
4. **`check` also reads `kn/Cargo.lock`** at the `kn` commit (each kelta-io source's tag and
   commit), and refuses a compose image variable that `env` does not export.
5. **Discovery recurses** into the libraries' manifests (none pin another kelta-io repo today).
6. **Playwright**: `check` compares the version each kn-acceptance folder installs (its
   `package-lock.json`, else its `package.json`): `ui/` names `^1.64.1`.
7. **Digests without registry access.** No local token has `read:packages`; on a 403 the tool
   reads the digest from the log of the Image job that pushed `<image>:<commit>` (`gh api`) and
   says so. The first pin was made that way; every digest equals §P3's table.
8. **Deploy keys**: the spec's "`KN_DEPLOY_KEYS` gains three keys" is a second secret,
   `KN_GATE_DEPLOY_KEYS` (kn-shell, kn-sdk-web, kn-acceptance; read-only deploy keys titled
   `kn-dev-ci-gate`), since a secret cannot be read back to append to it.

**P3 item 6 done**: Craig gave kn-dev's workflows Read access to the GHCR packages `kn-core`,
`kn-identity`, `kn-edge` and `kn-shell` (2026-11-01); they stay private. The `distribution` job
resolves them with its own token (`packages: read`). Confirmed by the first run that pulled
(kn-dev#97, workflow run 41373452190): `check` resolved all five digests on ghcr.io with the job's
`GITHUB_TOKEN`, none from a CI log. **P3: GHCR access done.**

**Re-pin (2026-11-02)** on triage's fixes, by `distribution.py pin`: `kn` at kn-dev `7ed8eb7`
(kn-dev#100: kn-core v0.19.4, kn-identity v0.4.3), kn-core v0.19.4, kn-identity v0.4.3,
kn-shell v0.1.1; kn-edge v0.1.5 and the libraries unchanged; kn-acceptance `89bfaa1` (the
secret scan fix, kn-acceptance#40). The digests came from the Image jobs' logs, as in difference
7; this PR's `distribution` job checks them on ghcr.io.

### kn-dev step 5: the split and gate stacks (build 2026-11-01)

- **Files**: `compose/infra.yaml` (postgres, nats, volumes; `include`d by `compose.yaml` and
  `compose.split.yaml`), `compose.split.yaml`, `compose/overlays/split.test.yaml`,
  `compose/overlays/split.gate.yaml`, `compose/overlays/gate.yaml`, as in → The split topology. `compose.yaml`
  works as before (`up --build --wait`).
- **`kn/tests/compose.rs`** gains: only the two test overrides allow direct login (all seven
  files); the split public half equals the test-only PEM's, and only core and identity trust it;
  one internal token and `compose.yaml`'s `JWK_SET`, hash key and encryption key; the split
  issuer on `auth.app.localhost` for every service that names it, only `kn-edge` published; the
  split and gate stacks name only `distribution.yaml`'s image variables and build nothing; the
  gate overrides publish no port, bind-mount nothing and source the init script and the key by
  content; `kn` ×2 and `kn-core` ×2; no `container_name`. `kn.yml` now runs on every compose file
  and `compose/`.
- **Local run** (2026-11-01; project `kngate`, `compose.split.yaml` + `compose/overlays/split.test.yaml`
  with `kn-edge` on a free host port; images built locally from the pinned tags, since no local
  token reads GHCR): `up --wait` healthy, `kn-core` ×2. In a runner container built from
  kn-acceptance `abf92e8` (`kn/gate/Dockerfile`), on the stack's network with
  `kn/gate/loopback.mjs --target kn-edge:8080`: `fixtures.sh` (first access, the stack origin,
  tenants, clients, the refresh client, users) done in 11 s; `kn/edge` 53 listed, **53 passed**;
  `kn/identity` 112 listed, **111 passed, 1 skipped**. Then `down -v`.

Differences from the spec:

1. **No bind mount or file source in a gate stack.** On `kn-runner` the Docker daemon is the
   node's; the runner's checkout is an `emptyDir` it cannot see, so a bind mount from it is an
   empty directory. `compose/infra.yaml` mounts the role init script as the config
   `kn-postgres-init` (a file) and both gate overrides re-source it and the edge's secret from
   the variables `KN_GATE_POSTGRES_INIT` and `KN_GATE_EDGE_SIGNING_KEY` (Compose copies such
   content into the container). gate.sh copies the compose files into the runner container
   (`docker cp`), not by mount.
2. **The issuer base follows `KN_DEV_HTTP_PORT`** (`http://auth.app.localhost:${KN_DEV_HTTP_PORT:-8080}`),
   as `compose.yaml`'s does; the gate never sets it, so the gate sees `:8080`.
3. **`kn-core-migrate` gets the issuer base** (the reserved slug, as `kn-migrate`), and
   `compose/overlays/gate.yaml` also drops the build secrets, so the gate needs no `GH_TOKEN`.

Findings for kn-acceptance (from the local run):

- **Fixture passwords** (fixed, kn-acceptance#38): `fixtures.sh` prefixed every password with
  `Gate-`, which holds `gate`, a segment of every tenant account's email; kn-identity's
  personal-data rule refused each claim (`400 "Password must not contain your name or email"`),
  so no gate run got past tenant A's first access. Now `Pw-` and hex, with a test.
- **`kn/identity` `direct-login.spec.ts › off answers 404` skips on every gate stack**: it runs
  only with direct login off, and the gate stacks have it on. A run-time skip of a gate case
  fails the verdict, and `p1.yaml` neither excludes it nor gives it a stack with direct login
  off. Fixed by kn-acceptance#39: the case is tagged `@direct-login-off`, `p1.yaml` runs it in a
  suite entry of its own (`kn-identity-direct-login-off`, `grep`; `kn-identity` takes `grepInvert`,
  111 cases), and `env.sh` turns the platform setting `identity.direct-login.enabled` off for that
  pass and back on after it (on a signal too), waiting until `POST /auth/direct-login` answers 404
  (then non-404) ten times in a row. Forced change needs no pass of its own: its accounts come
  from `fixtures.sh`, and its cases passed in the run above.

### kn-dev step 7: the gate runner (build 2026-11-02)

- **Files**: `scripts/gate.sh`, its tests `scripts/gate_test.sh` (stub `docker`, `curl`, `npm`,
  `node` and `timeout` on `PATH`; 36 checks of the commands gate.sh issues; run by
  `distribution.yml`'s new step "Gate runner tests"), `.github/workflows/gate.yml`, `.gitignore`
  (`out/`), `CLAUDE.md` → Gate runner.
- **A run** (`gate.sh run <topology> <n>`): `distribution.py env` exports the pinned images;
  `compose up --no-build --wait` of the topology's gate stack (project `kn-gate-<topology>`);
  `docker inspect` of every container: its image must be the pinned `name@sha256:…` and that
  digest one of its `RepoDigests` (R12), written to `images.json` beside `meta.json`; the runner
  container (`kn-gate-runner:<kn-acceptance commit>`, built from kn-acceptance's
  `kn/gate/Dockerfile` at the pinned commit) on the stack's network, with the Docker socket,
  `--add-host` for `app.localhost` and `auth.app.localhost`, a `0700` tmpfs at `/run/kn-gate`, and
  `loopback.mjs --target <edge>:8080` (gate.sh waits for its ready line); the stack files copied
  in with `docker cp`; `fixtures.sh`; `verdict.mjs plan`; for each Playwright step `env.sh <suite>
  -- npx playwright test --list`, then `resolve`, then the step; each probe's `.out`, `.err` and
  `.rc`; `verdict`; the container logs; `scan-secrets.sh` over everything the run wrote; the run
  directory copied out; `down -v`. A failed `up`, fixtures, verdict or scan fails the run; a scan
  hit deletes the flagged files first. Every command runs under `timeout -k 30` (R21), each step
  under the gate list's limit plus 60 s.
- **`gate.yml`**: `workflow_dispatch`, and a push to `main` that changes `distribution.yaml`
  (D10); concurrency group `kn-gate`, never cancelled. Job `topology`, a matrix of `all-in-one`
  and `split` (`fail-fast: false`) on `kn-runner`, 420 min: checkout, the deploy keys, Python 3.12
  (uv), GHCR login with the job token, preflight (5 min), prepare (40), run 1 (185), run 2 (185),
  upload `p1-gate-<run id>-<attempt>-<topology>` (90 days), logout. Job `report` merges the
  verdicts of every attempt of the workflow run (artifact pattern `p1-gate-<run id>-*`, D7) with
  `verdict.mjs merge` and uploads `p1-gate-<run id>-<attempt>` (90 days); it fails unless the gate
  passed.

Differences from the spec:

1. **Subcommands.** `gate.sh pair <topology>` is the one command (prepare, run 1, run 2; the pair
   ends at the first failed run, R6). The workflow calls `preflight`, `prepare`, `run <t> 1` and
   `run <t> 2` as steps, so each has its own timeout, and runs one job per topology: the two
   topologies run in parallel, and "re-run failed jobs" reruns only the failed one (D7).
2. **JSON and line reports, no HTML.** Playwright's HTML report and traces are compressed, so
   `scan-secrets.sh` cannot see a token in them (R24). Each step writes `results.json` (the
   verdict's input) and `run.log`.
3. **R9 needs a token.** The job's `GITHUB_TOKEN` cannot read another repository's runs. The
   preflight reads kn-acceptance's `contract` result with the secret `KN_GATE_GH_TOKEN`, handed to
   curl on stdin, never on the command line. (2026-11-02) Fine-grained tokens have no Checks
   permission, so the preflight reads the Actions API instead of the check runs: the pinned
   commit's `contract.yml` runs (`GET /repos/kelta-io/kn-acceptance/actions/workflows/contract.yml/runs?head_sha=<commit>`),
   the newest (highest id), and that run's latest jobs (`/actions/runs/<id>/jobs?filter=latest`);
   its `contract` job must be `completed success` ("missing none" when there is no run or job).
   The token needs only Actions: read on kn-acceptance (Craig set the secret on 2026-11-02).
4. **Local runs.** `KN_GATE_LOCAL_IMAGES=1` keeps image variables already set (local tags) and
   pulls nothing; the digest check then compares image ids. A local run's id is `local-<time>`,
   which `merge` accepts.
5. **Earlier attempts' artifacts** (D7). (2026-11-02) Without a token, `download-artifact` lists
   artifacts through the runtime's internal API, scoped to the current attempt
   (actions/upload-artifact#526: a rerun's merge saw only the rerun jobs' artifacts), so a rerun
   of split alone would have reported "all-in-one: no run". With `github-token` (the job token,
   `actions: read` on the report job) and `run-id: ${{ github.run_id }}`, the action lists through
   `GET /repos/{repo}/actions/runs/{run_id}/artifacts`, which names every attempt's artifacts:
   kelta-io/kelta's workflow run 41238490043 ("Re-run failed jobs", attempt 2) lists attempt 1's
   artifacts of the jobs that did not rerun beside attempt 2's. The artifact names carry the
   attempt, so the action's newest-per-name filter drops nothing, and `verdict.mjs merge` already
   keys each job by topology, workflow run and attempt (its pairs may come from two attempts).
   `gate_test.sh` checks the report job's `run-id`, token and `actions: read`; `distribution.yml`
   now runs it on a `gate.yml` change too.
6. **Stub tests instead of `--dry-run`.** `gate_test.sh` runs gate.sh against stubs and checks
   the commands it issues (timeouts, socket, hosts, order, digests, the verdict and scan exit
   codes, the token never on argv, the preflight's two Actions API calls).

**First CI runs** (kn-dev#101 merged with its `distribution` check red; fixed by kn-dev#104):
`gate_test.sh` hung on `kn-runner`, where `KN_GATE_TEST_PYTHON=python` named its own `python` stub
(first on `PATH`), which exec'd itself; it now resolves the interpreter to an absolute path
first. The first `gate.yml` attempt (workflow run 41379299004, on kn-dev#102's re-pin) stopped in
the preflight: `distribution.py check` fetches kn's commit from the checkout, and the job's
checkout was shallow (no deploy key reads kn-dev itself); the topology job now checks out with
`fetch-depth: 0`, as `distribution.yml` does.

**Local attempt** (2026-11-02, all-in-one, `gate.sh pair all-in-one` with
`KN_GATE_LOCAL_IMAGES=1`; images built locally from the pins of the time: `kn` at `bf9af96`
(kn-core v0.19.3, kn-identity v0.4.2), kn-edge v0.1.5, kn-shell v0.1.0; kn-acceptance `540a273`).
`up`, the digests, the runner, `fixtures.sh` and the lists worked (593 gate cases, 62 probe PASS
lines, 31 excluded). Run 1 **failed**: 626 of 655 gate cases passed, no problem; it took 13 min,
and the pair stopped (R6).

| Suite | Gate | Passed | Not passed |
|---|---:|---:|---|
| kn-api | 158 | 151 | 6 `router-golden.spec.ts` list cases (list links), `tenants.spec.ts` (405 instead of 403): known, kn-core v0.19.4 |
| kn-edge | 53 | 53 | |
| kn-identity | 111 | 111 | |
| kn-identity-direct-login-off | 1 | 1 | |
| contract-api | 99 | 92 | `endpoints/apps-me.spec.ts`: 1 failed, 6 skipped (below) |
| contract-identity | 8 | 8 | |
| contract-platform | 4 | 4 | |
| kn-platform | 51 | 50 | `tenant-settings.spec.ts › member cannot write tenant settings` (405 instead of 403): known, kn-core v0.19.4 |
| kn-ui | 108 | 94 | 14, each a `500` from `POST /api/collections/_define` under parallel workers (DDL deadlocks), the two a11y cases included: known, kn-core v0.19.4 |
| kn-probes | 59 | 59 | |
| settings-propagation | 3 | 3 | |

Findings:

- **`api/tests/endpoints/apps-me.spec.ts` (`@contract`, `/api/me`) cannot arrange its member on
  Kelta Next**: it invites one with `POST /api/admin/users/{id}/invite`, which Kelta Next does
  not have (`404` "No handler"); the first case fails and the six after it skip (serial). It
  passes on today's Kelta and had not run on Kelta Next before. Open, for kn-acceptance: the
  member needs Kelta Next's way (spec p1/11 C19's one-time sign-in link) or a fixture account.
- **The secret scan flagged five files** (`images.json`, `verdict.json`, three container logs):
  it searched for `GATE_PG_PASSWORD`, the stack's public dev value `postgres`, which is also the
  database service's, image's and containers' name. Fixed by kn-acceptance#40.

### kn-dev step 8: the parity report tool (build 2026-11-02)

- **Files**: `inventory/gen/parity.py`, its tests `inventory/gen/test_parity.py` (13), the CI
  workflow `.github/workflows/parity.yml` (job `parity`), `check.py`'s `deferred:` notes,
  `inventory/README.md` → Notes lines, Parity report. No report yet: `reports/p1-gate.json` and
  `reports/p1-parity.md` come with the report PR after the gate passes (Exit 2).
- **`parity.py`** reads `features.yaml` (the 42 rows with `target.phase: 1`),
  `sources/acceptance-tests.json` and its `_meta_acceptance.json`, `reports/p1-gate.json` and
  the §3 tables of `specs/p1/*.md`, and writes the four sections of → Parity report v1. For each
  topology it reads the runs `gate.json` rests on (`topologies.<t>.runs`). `--check` compares
  with the committed file instead of writing; `--exit` fails unless the gate passed, the row
  mapping is from the gate's kn-acceptance commit, and no row is red or untested. Exit `0`, `1`
  (check or exit failed), `2` (bad input, a malformed `deferred:` line or §3 row included).
- **CI** (`parity`, on `kn-runner`, Python 3.12 by uv as in `distribution.yml`): the tests, then
  `parity.py --check --exit` once `reports/p1-gate.json` exists; without it, a
  `reports/p1-parity.md` fails the job.
- **`deferred:` notes**, seeded on 5 rows (7 lines): `edge.jwt-auth` PATs (Phase 2, p1/10 Q1);
  `core.query.record-crud` and `core.query.list-query` `include` (Phase 2, p1/08 C33);
  `shell.setup-hub` menus and menu groups (Phase 2, p1/11 §4) and the filter tab's case (Phase
  2, p1/12 Q1); `shell.end-user-shell` favorites on the home page (Phase 2, p1/11 §4) and
  tenant branding (Phase 2, p1/11 Q3). `check.py` warns on another form; `parity.py` refuses it.
- **A dry run** on the local attempt's run 1 (merged alone; not committed): all 42 rows map to
  gate cases on all-in-one (27 green, 15 red on the v0.19.3 failures), split has no run (38
  untested, 4 untestable); §4 lists 175 rows from 12 specs.

Differences from the spec:

1. **Gate cases outrank an `untestable:` note.** A row with mapped gate cases is green or red
   even when it has such a note: `core.events.config-broadcast`, `core.events.subscription-infra`,
   `sdk.components` and `platform-ops.health-shutdown` have one, and kn-acceptance's tables map
   gate cases to all four. Untestable is only for a row no gate case maps to.
2. **Red includes a mapped case missing from a run**, not only a failed one; any outcome but
   `passed` is red.
3. **`--exit` also checks the mapping's commit.** `acceptance-tests.json` must be extracted at
   the gate's kn-acceptance commit, so the mapping describes the cases that ran; otherwise the
   report says to rerun `extract_acceptance.py` and `--exit` fails.
4. **§3 rows**: the "Visible…" column is found by its header (spec p1/10's is "Visible?"); cells
   split outside code spans and `\|`. "Operators: yes" does not start with "yes", so operator-only
   changes are not listed.
5. **Favorites are deferred on `shell.end-user-shell`**, where spec p1/11 §4 puts them (the home
   page), not on `shell.setup-hub`; the setup hub's deferred parts are menus and menu groups and
   the filter tab's case.
6. **"Today 17 of the 42 rows map to no gate case"** no longer holds: kn-acceptance's P5 tables
   (`kn/api`, `kn/edge`, `kn/identity`) are in `acceptance-tests.json`, and every Phase 1 row maps
   to a gate case.
7. **Q2's moved cases are not a section.** No `@contract` case lost its tag (P4), and no input
   records a move; if one moves, the report needs that input.

### Gate attempts (2026-11-02)

**CI.** `gate.yml` ran twice on `main`: on kn-dev#102's re-pin (workflow run 41379299004; the
preflight's `distribution.py check` failed on a shallow checkout, fixed by kn-dev#104) and by
dispatch after #104 (run 41380422609): `check` passed on ghcr.io with the job token, and the
preflight stopped at R9, since `KN_GATE_GH_TOKEN` does not exist. No CI run has reached a suite.

**Local attempt 2** on the re-pinned `distribution.yaml` (sha256 `eac1aeae…`: `kn` `7ed8eb7`,
kn-core v0.19.4, kn-identity v0.4.3, kn-edge v0.1.5, kn-shell v0.1.1; kn-acceptance `89bfaa1`),
images built locally from those tags (`KN_GATE_LOCAL_IMAGES=1`), `gate.sh pair` on both
topologies at once on the loaded dev machine. Both runs 1 **failed**, so neither pair reached
run 2 (R6). Each run took 12 to 14 min. Triage's fixes hold: every kn/api, kn/platform and kn/ui
failure of attempt 1 passed, and the secret scan was clean.

| Suite | all-in-one run 1 | split run 1 |
|---|---:|---:|
| kn-api | 158 of 158 | 157 of 158 |
| kn-edge | 53 of 53 | 53 of 53 |
| kn-identity | 111 of 111 | 111 of 111 |
| kn-identity-direct-login-off | 1 of 1 | 1 of 1 |
| contract-api | 92 of 99 | 92 of 99 |
| contract-identity | 8 of 8 | 8 of 8 |
| contract-platform | 4 of 4 | 4 of 4 |
| kn-platform | 51 of 51 | 51 of 51 |
| kn-ui | 108 of 108 | 109 of 109 |
| kn-probes | 59 of 59 | 59 of 59 |
| settings-propagation (all-in-one) / edge-lifecycle (split) | 3 of 3 | 3 of 3 |
| **Total** | **648 of 655** | **648 of 656** |

Open findings, both for kn-acceptance:

- **`api/tests/endpoints/apps-me.spec.ts` (`@contract`)**, both topologies: as in attempt 1, its
  member is invited with `POST /api/admin/users/{id}/invite`, which Kelta Next does not have; 1
  failed, 6 skipped.
- **`kn/api/tests/tenants.spec.ts › the platform tenant API › create refuses a reserved slug`**,
  split only: the case expects `auth` refused on every kn-dev stack, as "the issuer base's first
  path segment". The split issuer is the host `auth.app.localhost` with no path, so kn-core
  reserves no `auth` there and creates the tenant (`201`). kn-core follows spec p1/10's mechanism;
  the case should take the reserved segment from the stack's issuer base, and check `auth` only
  where the issuer has that path.

Both closed by kelta-io/kn-acceptance#41 (merged as `80171bb`; its `contract` check on main green,
workflow run 41383830853), pinned by kn-dev#107:

- **apps-me**: only the setup changed. `claimMember` (`api/support/errors-support.ts`) keeps the
  invite mail on today's Kelta; on Kelta Next (`E2E_STACK=kelta-next`) the tenant admin mints the
  member's claim link, the one-time sign-in link of spec p1/11 C19 (p1/09a "Claim links"), and its
  page sets the password (`claimWithLink`, `api/support/tenants.ts`, shared with the first-admin
  claim of `provisionTenant`). The seven `@contract` assertions are unchanged and pass on today's
  Kelta (`contract`) and on both Kelta Next topologies (below). A gate fixture account was not
  used: the member must belong to the suite's own second tenant (`otherTenant`).
- **The reserved slug**: the case takes the issuer segment from `OIDC_ISSUER_BASE`
  (`issuerPathSegment()`, `kn/api/support/tenancy.ts`). `actuator`, `api`, `internal` and `ui`
  are refused on both topologies; the issuer's first path segment (`auth` on all-in-one) is
  refused where there is one; where the issuer has no path (split) the case checks that `auth`
  is not refused as `reserved` (`201`, or `400 unique` on a stack where an earlier run made it),
  so no hand-kept list holds it (spec p1/06 C6, p1/10 → Reserved top-level segments). No case was
  added or removed: `kn/gate/p1.yaml`'s counts stand.

**Gate runner fixes** (kn-dev#106): the preflight reads the `contract` job through the Actions
API, and `gate.yml`'s report reads every attempt's artifacts (step 7, differences 3 and 5).
`KN_GATE_GH_TOKEN` (Actions: read on kn-acceptance) was set on 2026-11-02.

**Local attempt 3** (2026-11-02): kn-acceptance at kn-acceptance#41's head `18338fa` (the same
tree as `80171bb`), the other pins of the `distribution.yaml` above (`kn` `7ed8eb7`, kn-core
v0.19.4, kn-identity v0.4.3, kn-edge v0.1.5, kn-shell v0.1.1), images built locally from those tags
(`KN_GATE_LOCAL_IMAGES=1`), `gate.sh pair` on both topologies at once. All four runs **passed**,
each in 12 to 14 min, with no problem, no failed case and a clean secret scan:

| Suite | all-in-one run 1 | all-in-one run 2 | split run 1 | split run 2 |
|---|---:|---:|---:|---:|
| kn-api | 158 of 158 | 158 of 158 | 158 of 158 | 158 of 158 |
| kn-edge | 53 of 53 | 53 of 53 | 53 of 53 | 53 of 53 |
| kn-identity | 111 of 111 | 111 of 111 | 111 of 111 | 111 of 111 |
| kn-identity-direct-login-off | 1 of 1 | 1 of 1 | 1 of 1 | 1 of 1 |
| contract-api | 99 of 99 | 99 of 99 | 99 of 99 | 99 of 99 |
| contract-identity | 8 of 8 | 8 of 8 | 8 of 8 | 8 of 8 |
| contract-platform | 4 of 4 | 4 of 4 | 4 of 4 | 4 of 4 |
| kn-platform | 51 of 51 | 51 of 51 | 51 of 51 | 51 of 51 |
| kn-ui | 108 of 108 | 108 of 108 | 109 of 109 | 109 of 109 |
| kn-probes | 59 of 59 | 59 of 59 | 59 of 59 | 59 of 59 |
| settings-propagation (all-in-one) / edge-lifecycle (split) | 3 of 3 | 3 of 3 | 3 of 3 | 3 of 3 |
| **Total** | **655 of 655** | **655 of 655** | **656 of 656** | **656 of 656** |

Excluded and recorded, not counted: 31 cases on all-in-one, 32 on split (the list's exclusions;
in contract-api the Phase 2 `pat` and `include` cases skip, and the Phase 5/6 `config-webhooks`
and `availability-event` cases fail, as listed). The run is evidence, not the gate: its images
are local builds, not the pinned digests.

`gate.sh merge` of the four verdicts answered "job … has no first run" for both topologies: each
local run took its own `local-<time>` id, so a local pair was two jobs. Fixed in the same kn-dev
PR as this record: `pair` gives both its runs one `KN_GATE_LOCAL_RUN_ID` (`gate_test.sh`, with a
`date` stub that moves on every call). The same four verdicts with one id per pair merge to
"gate passed".

**CI attempt 3** (workflow run 41384448047, started by kn-dev#107's merge): the preflight passed
on both topologies (the Actions API with `KN_GATE_GH_TOKEN`), then `up` failed on both: the
published `ghcr.io/kelta-io/kn-shell` v0.1.1 image exits with "/etc/kn-shell/version is missing"
(the local build of the same tag works). Another builder fixes kn-shell (v0.1.2) and re-pins it.

**kn-shell 0.1.2** (the cause of CI attempt 3's `up` failure): v0.1.1's `Dockerfile` wrote the
version file with `COPY --chmod=0444 --from=build /src/version /etc/kn-shell/version`, which
creates `/etc/kn-shell`. BuildKit v0.21.0, the builder in the runners' node Docker 28.1.1 (the
Image job builds with `DOCKER_BUILDKIT=1 docker build` on the node's daemon), gives that new
directory the file's mode, `dr--r--r--`: the runtime user (uid 101) cannot enter it, so the
entrypoint's `[ -r /etc/kn-shell/version ]` fails with "missing". BuildKit v0.15.2 (Docker 27.2,
where the local images were built) creates it `0755`. Reproduced with the same
`docker/dockerfile:1` frontend on a `moby/buildkit:v0.21.0` builder, with a two-line Dockerfile
and with v0.1.1's own (`/etc/kn-shell` at `0444`, the same exit). kelta-io/kn-shell#7 (v0.1.2):
the build stage lays out `/out/etc/kn-shell` (`0755`) and `version` (`0444`), copied to `/etc/`
with no `--chmod`; a last build step, run as the image's user and never as root, fails the build
when a path the image adds cannot be read or a directory entered, or the entrypoint refuses the
version file. With the old COPY on v0.21.0 that step fails ("uid 101 cannot read
/etc/kn-shell"); the CI Image job now runs it on the runners' daemon for every PR and tag.
`ghcr.io/kelta-io/kn-shell:0.1.2` is `sha256:1e9f738a…`. This PR moves the dev stack's
`KN_DEV_SHELL_REF` default to `v0.1.2` and re-pins `distribution.yaml` with only kn-shell changed
(`pin --set kn=7ed8eb7… --set kn-acceptance=80171bb…`); its merge starts CI attempt 4.

**kn-shell 0.1.3** (the cause of CI attempt 4's one failure): attempt 4 (workflow run
41386560636) passed all-in-one twice (655/655 each); split run 1 got 655/656. kn-acceptance
`kn/ui/tests/shell/resource-browser.spec.ts › Resource Browser › can search for collections`
defines one collection (`acc_p111_c_<8 hex>`), fills the search with its name and found two
cards for the whole 15 s. Not a second matching collection (the name is unique and only its own
display name `Acc <name>` contains it) and not a leftover; the same collection twice. The shell's
`useCollections` read every collection with `fetchAllPages`: `sort=name`, then the
`page[number]` links, 20 rows a page. Offset paging is no snapshot: the gate's 24 workers define
and delete collections all the time (core's logs show a `_define` or a delete every ~50 ms around
the case), and a collection defined before the page boundary between two page reads shifts the
offsets, so the last row of page N comes back as the first row of page N+1 (a delete skips a row
instead). `ResourceBrowser` renders both copies. The split topology's extra hop (edge to its own
core containers) only widens the window; the local runs and the all-in-one runs never hit it.
kelta-io/kn-sdk-web#5 (v0.1.1) adds `fetchAllByKey`: keyset paging on a unique key (`sort=<key>`,
each next page `filter[<key>][gt]=<last key>`; `links.next` only says more rows follow), so each
row is read at most once and every row that exists for the whole read is read; `useFieldTypes`
uses it. kelta-io/kn-shell#8 bumps `@kn/*` to it; kelta-io/kn-shell#9 (v0.1.3) reads both
collection lists by `name` (the app scope sorts by display name in the client) and adds
`ResourceBrowser.test.tsx`, whose list gains a row before the boundary and loses one between
pages (a duplicate and a skipped row on 0.1.2). The test is right and unchanged: the page must
show exactly the matching collections, each once. Still on `page[number]` paging, with no
concurrent writer in practice: CollectionDetail's fields of one collection and boot's
`ui-routes` load. `ghcr.io/kelta-io/kn-shell:0.1.3` is `sha256:45fdb8c6…`. This PR moves
`KN_DEV_SHELL_REF` to `v0.1.3` and re-pins `distribution.yaml` with only kn-shell and its library
kn-sdk-web changed (`pin --set kn=7ed8eb7… --set kn-acceptance=80171bb…`); its merge starts CI
attempt 5.

**CI attempt 5: the gate passed** (2026-11-02). `gate.yml` workflow run
[41391314036](https://github.com/kelta-io/kn-dev/actions/runs/41391314036) (attempt 1), started by
kn-dev#110's merge, concluded `success`: each topology passed two runs in a row in one job (R6),
and `report` merged the four verdicts into `p1-gate-41391314036-1` (R7).

- Distribution `phase-1`, `distribution.yaml` sha256
  `967ba02991e2aaf64474eb89eb043c03fbd916afb2ec62dc9af29bdd5143a28a` (kn-dev `659d8eb`).
- kn-acceptance `80171bb69861b099dc72500233a577bc961c3d82`; gate list `kn/gate/p1.yaml` sha256
  `0a990fe2…`.
- Pins: `kn` kn-dev `7ed8eb7b` (`ghcr.io/kelta-io/kn@sha256:7230b0e1…`, also `kn-migrate` and
  `kn-bootstrap`); kn-core `v0.19.4` (`sha256:2b5772a3…`); kn-identity `v0.4.3`
  (`sha256:2b2770e5…`); kn-edge `v0.1.5` (`sha256:afbcab87…`); kn-shell `v0.1.3`
  (`sha256:45fdb8c6…`); libraries kn-sdk-rust `v0.11.5`, kn-sdk-web `v0.1.1`, pingora
  `0.9.0-kn.3`; Postgres 15 and NATS 2.11.9 by digest; Playwright `v1.64.1-noble` by digest.
- Every running container's digest matched its pin in each run (`images.json`), and every run's
  secret scan was clean.

| Topology | Run 1 | Run 2 | Excluded (recorded, not counted) |
|---|---:|---:|---:|
| all-in-one | 655 of 655 | 655 of 655 | 31 |
| split | 656 of 656 | 656 of 656 | 32 |

**Exit.** kn-dev's report PR commits the merged result as `reports/p1-gate.json` and the generated
`reports/p1-parity.md` (`extract_acceptance.py` rerun at kn-acceptance `80171bb`, so the row
mapping is the gate's): all 42 Phase 1 rows green on both topologies, none red, untested or
untestable; `parity.py --check --exit` passes. Its merge commit is tagged `phase-1`, the name
`distribution.yaml` carries. Rule 10's Phase 1 exception lapses in a separate kn-dev docs PR
(Exit 4), so this report's merge is the last auto-merge the exception covers.

### Later-phase cases by rule (Craig, 2026-11-02)

Q1 amended: a case tagged for a later phase's slice leaves an earlier phase's gate by rule, with
no per-case OK. An exclusion for any other reason still needs Craig's OK. Built in
kelta-io/kn-acceptance#49:

- **One source for the tag and the skip.** Each suite's `support/slices.ts` exports
  `forSlice('p2/05')`, the details of a `test.describe` or a `test`: the Playwright tag `@p2-05`
  and, until the stack has built the slice, a list-time skip "runs when p2/05 lands (KN_PHASE=…,
  KN_SLICES=…)". A case cannot be gated one way and tagged another. Built: a slice of a phase
  before `KN_PHASE`; a slice of `KN_PHASE` when `KN_SLICES` is unset (a gate run) or lists it;
  any slice `KN_SLICES` lists. The `kn/` suites share one file; `api/` and `platform/` share a
  variant that never skips on today's Kelta, so a `@contract` case still passes there first.
- **One canonical tag, one way to declare.** The tag is always `@p<phase>-<nn>` (`@p2-09a`);
  `forSlice` and `KN_SLICES` accept `p2/05` (the spec form) or `p2-05` and normalize both. A test
  of a Phase 2+ slice declares it only with `forSlice` on each top-level describe (or one test),
  is defined at every phase (no `if (KN_PHASE >= 2)`), and is counted in the list's `cases:` with
  no exclusion (kn-acceptance `kn/gate/README.md` → Later-phase cases). kn/gate's
  `slices.test.mjs` checks the copies and fails on any other file that names a Phase 2+ slice.
  Slices p2/01, p2/03 and p2/04 had their own helpers (`knSliceBuilt`, `patsBuilt`,
  `gateOnP204`, a describe defined only from `KN_PHASE` 2); they take `forSlice` now.
- **The verdict reads the tag.** `resolve` takes each case's tags from the list report
  (`spec.tags`); the latest phase among its `p<n>-<nn>` tags decides. A case of a phase after
  the gate's is recorded with `later: { phase, slices }`, not counted, and needs no list entry.
  The rule applies before the exclusions. `counts.later` and each suite's `later` count these
  cases apart from `excluded`; `summary.md` has a "Later phase" column.
- **Agreement is checked.** A later-phase case that ran (passed, failed, timed out, retried)
  fails the run: its tag and its skip disagree. A malformed tag (`p2-5`) is a problem. A gate
  case that skips at list time is a problem whose message suggests `forSlice` when its reason
  names a slice.
- **`p1.yaml`**: 19 entries removed. 11 were proposed (p2/01 ×4, realtime ×3, p2/05 ×3, the setup
  MFE's p2/09a). 3 are Q1's Phase 2 `@contract` exclusions, now tagged: `include` (`@p2-03`), PAT
  (`@p2-01`), presence (`@p2-02`). 5 of the 6 accepted on 2026-11-01 are now tagged:
  `tier-precedence.spec.ts` (`@p2-06`), "map settings are client settings" (`@p2-05`), "member
  edits own user value" (`@p2-23`), "portal user cannot read admin settings" (`@p2-25`), "the
  search index sees every committed create" (`@p2-32`). The streams case stays listed: it waits
  for no single slice (Phase 2's slice 39 splits it by owner). So do Q1's Phase 5 and 6
  `@contract` cases, until those phases have slices.
- **Counts**: gate cases unchanged, 655 per run on all-in-one and 656 on split. At `KN_PHASE=1`
  the later-phase cases are 44 of kn-api's 202, 25 of kn-edge's 78, 24 of kn-platform's 76, 27
  of kn-ui's 137, 21 of contract-api's 122 and 5 of contract-platform's 9. contract-api and kn-ui
  list more cases than before: p2/04's "/api/me grants" and profile pages are now defined at
  every phase.
- **Probes** carry no tags: a probe case of a later phase still needs an exclusion.
- **The pin**: `distribution.yaml`'s kn-acceptance commit predates the proposed entries, so the
  Phase 1 gate passes without a repin. The next repin takes #49.

The Phase 2 gate uses the same rule for Phase 3+ cases (`specs/p2/README.md` → The gate).

### Docs after the exit (2026-11-02)

§8 checked against the shipped platform (`distribution.yaml` `phase-1`, the tag runs' Image jobs,
the gate run). Fixed:

- kn-dev `specs/p1/README.md` rows 09a, 10 and 11, and those specs' status lines: ✅ Built with
  the gate pass; spec 01's status line no longer holds `platform-ops.health-shutdown` open. Spec
  09a also waited for the OIDF job, which had not run since the claim decision: dispatched on
  kn-identity `v0.4.3`, it passed (workflow run 41395358288).
- kn-acceptance `README.md` (the `kn/` and `kn/gate/` rows), `kn/gate/README.md` (the Phase 1
  result; every file of a run directory; the artifacts; a local pair as one job) and the dated
  status notes of the `kn/` area READMEs (kelta-io/kn-acceptance#42).
- kn-core, kn-identity and kn-edge `CLAUDE.md` → Image and releases: the image tag is the version
  without its `v`, the GHCR package is private, and a tag reaches the platform through the
  pin-only `kn/Cargo.toml` bump and `distribution.py pin` (kelta-io/kn-core#39; kelta-io/kn-identity#17
  and kelta-io/kn-edge#8, Craig's review).

Doc follow-ups, not done here:

- The header comments of kn-acceptance's `kn/` spec files and probe scripts (54 files) still say
  "Status: not yet run" or give a pre-gate status. They are test files, so a test PR updates them.
- kn-acceptance `README.md` names the reference registry's host. Rule 0 keeps hostnames out of
  every repo; the fix is a variable the README names instead.
- kn-identity's `conformance.yml` has a nightly `schedule`, but no scheduled run exists: its two
  runs are dispatches. The schedule needs a look (a workflow on a default branch with a cron
  trigger should have run at 03:17 UTC on 2026-11-02).
