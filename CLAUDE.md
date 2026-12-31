# Kelta Next — Agent Guide

Kelta Next rebuilds today's Kelta (`kelta-io/kelta`, "the reference") as a Rust core plus
modules and a micro-frontend shell. The platform is one repository, `kelta-io/kn-dev` (Repository
layout, below). Each top-level directory's own `CLAUDE.md` adds its package map, idioms and test
commands. Out-of-tree module repos (`kn-billing` and later ones) link here too. The plan is
[`ROADMAP.md`](ROADMAP.md). If this guide and the code disagree, trust the code and fix this guide
in the same PR.

---

## Operating procedure (every slice)

1. **Find the slice spec** in `specs/<phase>/<slice>.md`. No spec, no code: the spec
   comes first (see Spec workflow).
2. **Read the inventory rows** it covers (`inventory/rows/<id>.yaml` where present, otherwise
   `inventory/features.yaml`) and the contracts in `kn-protocol/`.
3. **Build from the spec, the contracts and the tests.** Open the reference code only to answer
   a question the spec leaves open; then fix the spec in the same PR.
4. **Test.** Every rule in the spec's test map has a passing test: black-box rules in
   `acceptance/`, internal rules as unit tests beside the code.
5. **Update docs in the same PR**: the directory's `CLAUDE.md` / `.claude/docs/`, the spec's
   status line, the inventory rows the slice turns green. Follow [documentation ownership](docs/documentation-workflow.md): do not duplicate status across phase indexes, roadmap and website. Generate the revision catalog after merge.
6. **Verify** until fully green: the directory's `/verify` where it has one, and the tests of the
   affected set (`python3 scripts/affected.py --base origin/main`). Before every push of a kn-core
   change, run `kn-core/scripts/precheck.sh` (`.claude/docs/ci.md` → Before every push): CI
   reports a stale generated file or allow-list only after a 30-minute run.
7. **Commit + PR** (conventional commits), one PR in `kelta-io/kn-dev` per change. A PR that
   touches a security path waits for Craig's review (rule 10).

## Spec workflow

- An **extractor** agent reads the inventory rows, the reference code, its docs and existing
  specs, and writes the slice spec from [`specs/_template.md`](specs/_template.md) plus the new
  acceptance tests.
- Kelta Next is not compatible with today's Kelta (ROADMAP → Guiding rule 1). Every slice test
  runs on Kelta Next only. The extractor still reads today's Kelta (its code, its docs, and
  kn-acceptance's reference suites in that repo's history) to learn what users need done, then
  records in the spec how Kelta Next does each job.
- **Same jobs, best design** (ROADMAP → Guiding rules). A spec keeps every job today's Kelta
  does for its users and recommends the simplest sound design for each. The reference shows
  what users need done, not how to build it: never keep a reference shape only because it
  exists. Prefer data, configuration and dynamic metadata to code (rule 1). Recommend design
  calls; ask Craig only for product decisions.
- Craig reviews the **spec**, not the Rust. Security slices also get the reviewer bot on the
  spec.
- An **implementer** agent, in a different session, builds the slice. The extractor and the
  implementer are never the same session: reading Java and writing Rust in one head produces
  Java in Rust syntax.

---

## Repository layout

One repository, `kelta-io/kn-dev` (spec [ops/monorepo](specs/ops/monorepo.md)). Each former
platform repo is a top-level directory named as the repo, with its own `CLAUDE.md`,
`.claude/docs/` and `Dockerfile`:

| Directory | What |
|---|---|
| `kn-core/`, `kn-identity/`, `kn-edge/`, `kn-notify/`, `kn-observability/`, `kn-mcp/`, `kn-files/` | the Rust services (`crates/*`) |
| `kn-sdk-rust/` | the module SDK crates, released to the mirror `kelta-io/kn-sdk-rust` |
| `kn-protocol/` | the contracts: OpenAPI, JSON Schema, AsyncAPI, WIT, module packages |
| `kn-sdk-web/` | the `@kn/*` packages, released to the mirror `kelta-io/kn-sdk-web` |
| `kn-shell/`, `kn-cli/` | the micro-frontend shell and the CLI |
| `kn-ui-core/` | the shared UI core: metadata and data in, a render tree out, for the web (WASM) and native apps (uniffi) (spec p2/46) |
| `kn-apple/` | the apple renderer: one SwiftUI app for iPhone, iPad and Mac (spec p8/02) |
| `kn/` | the all-in-one binary that links every service ([`kn-binary.md`](.claude/docs/kn-binary.md)) |
| `acceptance/`, `specs/`, `inventory/`, `reports/` | the black-box suites, the specs, the inventory, the gate evidence |
| `compose.yaml`, `compose.split.yaml`, `compose/`, `github-stand-in/`, `clock-provider/` | the two base stacks, their overlays (`compose/overlays/`) and fragments, and their test services |
| `scripts/`, `monorepo/`, `schemas/` | the tooling, the affected-set map and symlink list, the distribution schema |

- **One Cargo workspace** at the root: one `Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml`,
  `deny.toml` and `.config/nextest.toml`. Platform crates depend on each other by path. The only
  git source is `kelta-io/pingora` in `[patch.crates-io]`. Build and test with `-p <crate>` from
  the root; a whole-workspace `target/` is too big for a local disk.
- **One pnpm workspace** at the root (`pnpm-workspace.yaml`, one `pnpm-lock.yaml`, one
  `biome.json`): `@kn/*` packages depend on each other as `workspace:*`. The acceptance suites stay
  npm packages with their own lockfiles.
- **No vendored copies.** Code reads `kn-protocol/` in place, mostly through symlinks. Every
  symlink is listed in `monorepo/symlinks.txt` (spec ops/monorepo D6). A generated contract is
  written straight into `kn-protocol/` and checked by diff in the same PR.
- `git log -- <dir>/` is a former repo's history. Its old tags are `<dir>/vX`;
  `monorepo/import.json` maps each old commit.
- Out of the monorepo: `kn-billing` and every future module (they build on released SDK tags of
  the mirrors), and `kelta-io/pingora`, a fork. `kelta-io/pingora` has no required check, so its
  PRs are merged by hand once their checks pass.

## Critical rules (do not violate)

0. **Generic only.** Nothing tenant-, customer- or brand-specific in any repo: no special-cased
   slugs, tables, flags, flows or prompts. Tenant needs are met by metadata; missing capability
   = a generic feature. No tenant ids, hostnames, emails or account ids in any repo, even
   private ones: kn-dev is public, and redaction never cleans git history.
1. **Nothing hardcoded: code is mechanism, everything else is data.** Litmus test for every PR:
   *could two tenants want this different, or an operator want it changed without a deploy?*
   If yes, it is metadata, a catalog entry or a setting with a seeded default.
2. **Standards, not Java compatibility** (ROADMAP → Guiding rule 1; Craig, 2026-11-02). Every
   HTTP API under `/api/**` and `/{slug}/api/**`, and kn-identity's JSON:API routes on the issuer base
   (`claim-links`, `auth/password/change`), follows JSON:API 1.1 exactly: media type
   `application/vnd.api+json`, document structure, resource objects, relationships, `include`,
   sparse fieldsets, sorting, pagination links, error objects. A shape another standard mandates
   follows that standard instead: OIDC/OAuth 2.0 endpoints, JWKS, health probes, the realtime
   socket (AsyncAPI); static UI files (the shell's HTML, scripts, styles and
   `config.json`) are files, not an API. Kelta Next's contract is kn-protocol's OpenAPI/AsyncAPI/JSON Schema
   (rule 9); nothing is kept because today's Kelta has it. Each tenant's client apps, pollers
   and webhook senders are ported during that tenant's Phase 7 move; data migration
   (`kn-migrate-from-kelta`: metadata, records, users, password hashes, PATs) imports data and
   is not API compatibility.
3. **Config changes broadcast.** A registry or cache of configuration mutates **only** inside a
   `ConfigChanged` handler fed by NATS, so a one-pod refresh cannot compile. Same-pod
   read-after-write is allowed only in addition to the broadcast.
4. **Tenant isolation by type.** Tenant DB access takes a `TenantTx` (a transaction that ran
   `SET LOCAL app.current_tenant_id` and `app.current_org_node` in one message). There is no
   `TenantTx` without a node, and no sentinel tenant or node. Platform paths take a distinct
   `PlatformTx`. Cross-tenant work loops tenants, one `TenantTx` each; only platform
   infrastructure (`migrate`, the outbox relay, the job queue's claim) runs across tenants in one
   labelled `PlatformTx`, and a claimed job runs in its tenant's `TenantTx` (spec p3/01). A path
   with no verified caller binds the tenant's root with a labelled `NodeBinding::root`, listed
   with its reason in its service's scan test (spec p9/03 R38). Two scoped elevations set a role,
   both in kn-db and nowhere else: the DDL session (`TenantTx::ddl`, spec p1/07 Q4), and the root
   binding's `kn_org_root` (spec p9/03 R3), which kn-db picks from the bound node alone and which
   keeps its write checks.
5. **Secrets are `Secret<T>`.** Server-only values (ciphertext, credential hashes, tokens) use a
   type with no `Serialize` impl. Secrets are credentials in the vault, never settings.
6. **No runtime magic.** No reflection, no conditional wiring, no native-image hints. Wiring is
   explicit in `main()`. One typed bootstrap config struct is validated at startup; a missing
   required value refuses to start. It holds only values needed before the settings service is
   reachable, values that cannot change while running, and secrets needed to reach the vault
   (spec p1/04 Q14). Every other knob is a runtime setting.
7. **One explicit router per service** with a route-table snapshot test. Edge routes come from
   the registry, and which binding may call an operation from its `x-kn-tree` tag (spec p9/04),
   never a hand-kept list.
8. **Every remote call has an enforced timeout**, and every event goes through the
   transactional outbox. A crash between commit and publish must not lose an event.
9. **Contracts first.** An interface between services, modules or clients is OpenAPI / JSON
   Schema in `kn-protocol/` before code; Rust and TS types are generated from it.
10. **Security paths need Craig's review.** The one list is
    [`.github/security-paths.yaml`](.github/security-paths.yaml): each path with its spec and
    reason. It holds `kn-identity/`, `kn-edge/` and `kn-notify/` whole (kn-notify's unsubscribe
    token and SNS verifier also by name, spec p5/13), kn-observability's query port, tenant
    scope, backend credential and UI bundle, kn-mcp's crates whole (spec p5/14: it acts as every
    caller), kn-files whole and its kn-protocol package (spec p6/04: presigned links, the store
    credential, the parent checks), kn-core's authz, vault, internal routes,
    module-host, webhook, wasm, OIDC federation (spec p5/06) and report (specs p11/01, p11/02) paths, kn-sdk-rust's signing, routing and egress crates and
    `kn-telemetry`'s tenant context, the
    `kn-apple/` whole (spec p8/02: the token origins, the tokens, the WebView), kn-ui-core's two
    boundary crates and its `egress` module, and `@kn/ui-core`'s `src/host/` (spec p2/46 R60), the
    listed kn-shell, kn-cli and kn-sdk-web files and their dependency manifests, and kn-dev's own
    (`kn/src/serve.rs`, the test CAs and Keycloak's, …). `scripts/codeowners.py` generates `.github/CODEOWNERS`
    from it and always adds `/.github/` and `/monorepo/`. Never edit CODEOWNERS by hand; a new
    security path is a new entry in the list, in the PR that adds the code.
    - **Enforced by the ruleset.** kn-dev's `protect-main` ruleset requires a code owner's review
      on a PR that touches a listed path, dismisses it on a later push, and has no bypass actors.
      Every other PR needs no review. Agents open PRs as the GitHub App `kelta-agents`
      (`scripts/agent-gh-token.sh`), so Craig's approval counts.
    - `security-paths.yml` labels such a PR `security` and turns its auto-merge off. Auto-merge
      stays enabled repo-wide: on a security PR it waits for the approval anyway.
    - Every security PR gets Craig's review and never merges on its own. The per-phase exceptions
      that let security PRs auto-merge (Phases 1–4) and the pin-only exception have all ended;
      their history is in [`docs/history.md`](docs/history.md).
    - kn-billing keeps its own security paths and CODEOWNERS in its repo (spec p4/12).

## Pitfalls carried over from the reference

Each of these cost a real incident or outage in today's Kelta. Most are impossible by
construction here (rules 3–8); keep them that way.

- A registry refreshed on one pod only → other pods serve stale config (rule 3).
- A sentinel tenant id (or org node) that matches no RLS policy → queries silently return zero
  rows (rule 4: every `TenantTx` binds a real node, the root when there is no caller).
- A secret stored in a plain field → served by every generic read path (rule 5).
- A bean gated on a property supplied only as an env var → silently missing in native builds
  (rule 6; there are no gated beans here).
- A catch-all route registered under `/api` → shadows every more specific GET (rule 7).
- A flow input read as `$.<key>` instead of `$.input.<key>` → one boundary shape only (spec p3/03
  C2: every trigger starts the run state `{input, trigger, run}`, kn-core
  `core_flows::state::tests::one_shape_per_trigger`).
- A flow `TimeoutSeconds` that is parsed but never enforced (rule 8; spec p3/03 C8 enforces the
  task's and the run's, kn-core `records_it::flow_runs::task_timeout_raises_states_timeout` and
  `run_timeout_is_not_catchable`).
- An authenticated API call during UI bootstrap → a 401 there loops login on every tenant.
- `switchIfEmpty` / "empty means not found" logic after a call that always completes empty on
  success → decide on the lookup itself, and test the negative path.
- "Ready" signals that lie (check counts before all checks register, rollout status with an old
  pod still draining) → require zero pending and zero old-version instances, and re-verify.

## Code conventions (Rust)

Edition 2024, pinned `rust-toolchain.toml`, `[workspace.lints]` with `unsafe_code = "forbid"`.
Hexagonal crates: domain traits, Postgres/NATS adapters. axum + tower-http on tokio; sqlx
(offline-checked) for static SQL, sea-query for dynamic collection SQL. `thiserror` errors map
to the JSON:API error envelope. `jiff` for time, `rust_decimal` for money, UUIDv7 for new ids.
`tokio` `JoinSet` + `CancellationToken` for graceful shutdown. `tracing` + OTLP for traces, logs
and metrics. Full library list: `ROADMAP.md` → Library picks.

## CI

One workflow, [`.github/workflows/ci.yml`](.github/workflows/ci.yml), on every PR and every push to
`main` ([`ci.md`](.claude/docs/ci.md)):

- **Affected set.** The `Changes` job runs `scripts/affected.py`: the packages that own a changed
  file plus their reverse dependencies, mapped through `monorepo/affects.toml`. Only the affected
  jobs run: Rust lint, build and test shards, TypeScript, Browser, protocol, acceptance, and the
  others. Prose and specs run `Guards` only; a root build input runs everything.
- **One required check: `Quality Gate`.** A skipped job passes it; a failed or cancelled job
  fails it.
- **Main.** A push to `main` runs the affected set against the previous main commit, skips units
  that already passed at the same inputs (pass markers), and builds and pushes the images
  (`ghcr.io/kelta-io/<image>:<commit>`). There is no merge queue and the check is not strict, so
  two green PRs can still make `main` red. **A red main is fixed first:** the session whose PR
  turned it red reverts or fixes forward before anything else merges.
- **Nightly.** `nightly.yml` runs the whole workspace, `#[ignore]`d tests included. Its
  `nightly / Quality Gate` is not required.
- The org templates `rust-ci.yml`, `ts-ci.yml` and `module-conformance.yml` stay for out-of-tree
  module repos.

## Releases

- **A platform version is one kn-dev commit plus its image digests**: `distribution.yaml`
  ([`distribution.md`](.claude/docs/distribution.md)). Services have no versions or tags of their
  own, and nothing is pinned between platform parts.
- **Platform release:** `release.yml` (dispatch on `main`) takes a commit whose
  `distribution.yaml` gate passed, tags it `platform/v<YYYY>.<M>.<n>`, adds
  `:platform-v<version>` to every pinned image and opens the PR that writes `platform.version`.
  The `phase-N` tags stay as they are.
- **Module SDK release:** `sdk-release.yml` (dispatch on `main`, `sdk: rust` or `web`, twice
  with the same version: first it opens the version PR, then after that merges it releases). It
  tags kn-dev `sdk-rust/v<version>` or `sdk-web/v<version>`, exports the SDK with
  `scripts/monorepo/export.sh`, and pushes a `mirror: kn-dev@<sha>` commit and tag `v<version>`
  to the mirror `kelta-io/kn-sdk-rust` or `kelta-io/kn-sdk-web`. The mirrors are read-only: they
  take no issues or PRs. A release is needed only for out-of-tree modules; the platform uses SDK
  changes in the same commit. If `main` moves during the run, it fails: dispatch it again.

## Git rules

- Never commit to `main`. Cut every branch from a freshly fetched `main`.
- Branches `feature/…`, `fix/…`, `chore/…`, `docs/…`; conventional commits
  (`<type>(<scope>): <description>`). The scope is usually the directory or area.
- One change is one PR, across every directory it touches: a contract, its generated types and
  their consumers land together.
- Before pushing a follow-up commit, check the PR is still open: a push after a squash-merge
  never reaches `main`.
- The repo is large: `git clone --filter=blob:none` keeps a fresh clone fast.
- **Run the platform natively on a laptop**: `scripts/dev-native.sh` runs `kn` on the host with
  only Postgres and NATS in Docker, one stack per worktree ([`stacks.md`](.claude/docs/stacks.md) →
  Native dev loop). Do not build a `kn` image for day-to-day work: it is a full release build in
  Docker's VM.
- **Clean up once your PR merges or closes.** A worktree's Cargo `target/` grows to 10–150 GB,
  and a dozen stale ones fill the disk. As soon as the PR is merged or closed, and `git status`
  shows nothing uncommitted:
  - delete the `target/` of every worktree the PR used;
  - run `scripts/dev-native.sh down` in a worktree that ran the native stack;
  - remove every extra worktree you added for the PR, including scratch checkouts outside the
    repo, with `git worktree remove`.

  The session's own worktree goes when the session is archived. Until then, its `target/` is
  deleted like any other.

## Reference docs (`.claude/docs/`)

This file holds what every slice needs. The topics below are in their own files: read the one
for the area you work in before you change it, and update it in the same PR. Each directory's
own `CLAUDE.md` and `.claude/docs/` cover that directory.

| File | Read it when you touch |
|---|---|
| [`ci.md`](.claude/docs/ci.md) | `ci.yml`, `nightly.yml`, `scripts/affected.py`, `monorepo/affects.toml`, the pass markers, the org templates `rust-ci.yml` / `ts-ci.yml` and their inputs |
| [`kn-binary.md`](.claude/docs/kn-binary.md) | `kn/`: `kn serve`, `kn migrate`, the operator commands (`outbox`, `streams`, `events`, `bootstrap`, `rate-admission`), `kn config …`, `config.yml` |
| [`stacks.md`](.claude/docs/stacks.md) | a compose file or `compose/`: the dev, test, split, Phase 3 and 4 test, and gate stacks |
| [`gate.md`](.claude/docs/gate.md) | `scripts/gate.sh`, `gate.yml`, the gate lists, the parity report |
| [`distribution.md`](.claude/docs/distribution.md) | `distribution.yaml`, `scripts/distribution.py`, a pin, `release.yml`, `sdk-release.yml` |
| [`acceptance.md`](.claude/docs/acceptance.md) | `acceptance/`: a suite, its inventory table, the gate list's case counts |
| [`phase-2-notes.md`](.claude/docs/phase-2-notes.md) | Notify in `kn` and the Phase 2 overlays |
