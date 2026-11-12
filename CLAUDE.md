# Kelta Next — Agent Guide (all `kn-*` repos)

Kelta Next rebuilds today's Kelta (`kelta-io/kelta`, "the reference") as a Rust core plus
modules and a micro-frontend shell. Every `kn-*` repo links here; each repo's own `CLAUDE.md`
adds its package map, idioms and test commands. The plan is [`ROADMAP.md`](ROADMAP.md). If this
guide and the code disagree, trust the code and fix this guide in the same PR.

---

## Operating procedure (every slice)

1. **Find the slice spec** in `kn-dev/specs/<phase>/<slice>.md`. No spec, no code: the spec
   comes first (see Spec workflow).
2. **Read the inventory rows** it covers (`kn-dev/inventory/features.yaml`) and the contracts in
   `kn-protocol`.
3. **Build from the spec, the contracts and the tests.** Open the reference code only to answer
   a question the spec leaves open; then fix the spec in the same PR.
4. **Test.** Every rule in the spec's test map has a passing test: black-box rules in
   kn-dev `acceptance/`, internal rules as unit tests in the repo.
5. **Update docs in the same PR**: the repo's `CLAUDE.md` / `.claude/docs/`, the spec's status
   line, the inventory rows the slice turns green.
6. **Verify** with the repo's `/verify` until fully green.
7. **Commit + PR** (conventional commits). Security repos: never auto-merge, except during
   Phase 2 (rule 10).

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

## Critical rules (do not violate)

0. **Generic only.** Nothing tenant-, customer- or brand-specific in any repo: no special-cased
   slugs, tables, flags, flows or prompts. Tenant needs are met by metadata; missing capability
   = a generic feature. No tenant ids, hostnames, emails or account ids in any repo, even
   private ones: these repos may go public, and redaction never cleans git history.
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
   `SET LOCAL app.current_tenant_id`). Platform paths take a distinct `PlatformTx`. There is no
   sentinel tenant and no "run as platform" helper. Cross-tenant work loops tenants, one
   `TenantTx` each; only platform infrastructure (`migrate`, the outbox relay, the job queue's
   claim) runs across tenants in one labelled `PlatformTx`, and a claimed job runs in its tenant's
   `TenantTx` (spec p3/01). The one scoped elevation is kn-db's DDL session
   (`TenantTx::ddl`, spec p1/07 Q4): a closed set of DDL operations on the transaction's own
   data schema, as `kn_platform`, under the tenant's DDL lock; nothing else sets a role.
5. **Secrets are `Secret<T>`.** Server-only values (ciphertext, credential hashes, tokens) use a
   type with no `Serialize` impl. Secrets are credentials in the vault, never settings.
6. **No runtime magic.** No reflection, no conditional wiring, no native-image hints. Wiring is
   explicit in `main()`. One typed bootstrap config struct is validated at startup; a missing
   required value refuses to start. It holds only values needed before the settings service is
   reachable, values that cannot change while running, and secrets needed to reach the vault
   (spec p1/04 Q14). Every other knob is a runtime setting.
7. **One explicit router per service** with a route-table snapshot test. Edge routes come from
   the registry, never a hand-kept list.
8. **Every remote call has an enforced timeout**, and every event goes through the
   transactional outbox. A crash between commit and publish must not lose an event.
9. **Contracts first.** A cross-repo interface is OpenAPI / JSON Schema in `kn-protocol` before
   code; Rust and TS types are generated from it.
10. **Security repos** (`kn-identity`, `kn-edge`, `kn-core` authz and module-host paths
    (`crates/core-authz/`, and `crates/core-modules/` for spec p4/01 and p4/02), among them a run's identity `RecordGate::run_identity` and the `WORKFLOW` change source
    `Request::workflow` (`crates/core-metadata/src/pipeline.rs`), spec p3/06, and the record tools
    that use them, `crates/kn-core/src/record_tools.rs` and `record_tools/`;
    `kn-files` presign; kn-shell `src/auth/**`, `src/boot/**`, `src/realtime/**`, `index.html`,
    `docker/entrypoint.sh`, `nginx.conf` and its runtime dependency manifests (`package.json`,
    `pnpm-lock.yaml`); kn-sdk-web `packages/sdk/src/http/**` and its dependency manifests, spec
    p1/11; kn-dev `kn/src/identity_commands.rs`, spec p1/09a, and `kn/src/serve.rs`, the edge's
    trust in `kn serve`, spec p1/10; the credentials vault, spec p3/05: kn-core's sealing, store
    and read capabilities (`crates/core-vault/`, `crates/core-protection/src/vault.rs`,
    `crates/kn-core/src/vault/`), kn-sdk-rust's outbound guard `crates/kn-egress`, and kn-notify's
    SMTP authentication; the git connector, spec p3/15: the `config.git` capability and the GitHub
    client (kn-core `crates/kn-core/src/vault/config_git.rs`, `crates/core-config-git/`), and
    kn-dev's `github-stand-in/certs/`, the CA the Phase 3 test stacks trust; inbound webhooks,
    spec p3/14: the receiver (kn-core `crates/kn-core/src/webhooks.rs`,
    `crates/core-flows/src/webhooks.rs` and its `signature.rs`) and the verify-only `flows.webhook`
    capability (`crates/kn-core/src/vault/webhook.rs`, `crates/core-vault/src/capabilities.rs`);
    the module host, spec p4/02: kn-core `crates/core-modules/` (the signing rings, the module
    call client, service principals and their token client), the module signing keys' routes,
    rotation and `kn modules keys` runner `crates/kn-core/src/module_signing.rs` and
    `module_signing/`, their protection commands `crates/kn-core/src/protection/module_keys.rs`,
    `crates/core-identity-data/src/signin.rs`, `users.rs` and `pats.rs` (`SERVICE` rows, the
    sign-in lookup, PAT issuance) and `crates/core-wasm/` (spec p4/11), module routes (spec p4/06:
    kn-core `crates/kn-core/src/module_routes.rs`, `module_routes/` and
    `crates/kn-core/src/edge/internal.rs`, kn-sdk-rust `crates/kn-routes/`), kn-sdk-rust `crates/kn-jose/`, `crates/kn-service/src/assertion.rs` and `crates/kn-module/`
    (spec p4/10)):
    CODEOWNERS +
    required human review, never auto-merge,
    although other kn-dev PRs are. Auto-merge has appeared on security PRs unasked before:
    check the PR ~10 minutes after creating it.
    **Exception (Craig, 2026-11-01): pin-only bumps.** A PR whose only change is the `tag` of
    `kelta-io/kn-*` git dependencies in `Cargo.toml` (plus the package `version` and comments)
    and the matching `Cargo.lock`, with every check green, is merged without Craig's review:
    `scripts/pin-only.sh <owner/repo> <pr> && gh pr merge <pr> --repo <owner/repo> --squash`.
    Security repos keep auto-merge disabled; whoever merges runs the script first. A code
    change needed to build on the new pin is not pin-only: it goes in its own reviewed PR.
    **The Phase 1 exception has ended.** It let security PRs merge by squash auto-merge without
    human review until slice p1/12's gate passed. The gate passed on 2026-11-02 (kn-dev
    `gate.yml` run 41391314036; `reports/p1-parity.md`), so the exception lapsed.
    **The Phase 2 exception has ended.** It (Craig, 2026-11-02) let security PRs merge by
    squash auto-merge once every required check was green, without human review, until Phase
    2's gate passed. The gate passed on 2026-11-11 (kn-dev `gate.yml` run 42879191033;
    `reports/p2-parity.md`). The Phase 3 exception below took over without a gap, so
    `allow_auto_merge` stays on for kn-identity and kn-edge. `kelta-io/pingora` has no required
    check, so its PRs are merged by hand once their checks pass.
    **The Phase 3 exception has ended.** It (Craig, 2026-11-09: "keep going until phase 3 is
    complete. auto approve everything") approved Phase 3 specs without Craig's review and let
    security PRs merge as under the Phase 2 exception until Phase 3 was complete. Craig closed
    Phase 3 on 2026-11-12 without a passing gate run ("just pass phase 3 gate as complete. we
    will catch anything in phase 4"; spec p3/16 §9). The Phase 4 exception below took over
    without a gap, so `allow_auto_merge` stays on for kn-identity and kn-edge.
    **Exception (Craig, 2026-11-11): Phase 4.** Asked how Phase 4 specs and security PRs are
    approved, Craig chose "Auto-approve everything". Until Phase 4's gate run passes (spec p4/15,
    `specs/p4/README.md`), the ended Phase 3 exception's terms apply to Phase 4:
    - Phase 4 slice specs are approved without Craig's review, marked `🟡 Spec reviewed` with this
      quote.
    - Security PRs merge by squash auto-merge once every required check is green.
    - Each PR body names the security paths it touches, and CODEOWNERS stays.
    - Security slice specs are still reviewed by the reviewer bot.

    `allow_auto_merge` stays on for kn-identity and kn-edge until the Phase 4 gate passes. Then
    turn it off, and the rule above applies again.

## Pitfalls carried over from the reference

Each of these cost a real incident or outage in today's Kelta. Most are impossible by
construction here (rules 3–8); keep them that way.

- A registry refreshed on one pod only → other pods serve stale config (rule 3).
- A sentinel tenant id that matches no RLS policy → queries silently return zero rows (rule 4).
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

## Phase 2 delivery and releases

User instruction (2026-11-02): continue Phase 2 implementation, validation and green-CI merges.
**The hold on tags and releases ended 2026-11-06 (Craig):** tag and release after a merge, as each
repo's guide says; kn-sdk-rust v0.18.0 is the first. Use exact source commits only for
unreleased cross-repo integration.

## Git rules

- Never commit to `main`. Cut every branch from a freshly fetched `main`.
- Branches `feature/…`, `fix/…`, `chore/…`, `docs/…`; conventional commits
  (`<type>(<scope>): <description>`).
- Before pushing a follow-up commit, check the PR is still open: a push after a squash-merge
  never reaches `main`.

## CI

Every Rust repo calls the org template [`.github/workflows/rust-ci.yml`](.github/workflows/rust-ci.yml)
(spec p1/01): its `Rust` job on `kn-rust-runner` (homelab-argo `arc/values/kn-rust.yaml`), every
other job on `kn-runner`:

```yaml
jobs:
  ci:
    uses: kelta-io/kn-dev/.github/workflows/rust-ci.yml@main
    secrets: inherit
```

- **One required check:** `ci / Quality Gate`. A skipped job passes it; a failed or cancelled job
  fails it, change detection included.
- **Inputs:** `working-directory` (cargo workspace root, default `.`), `paths` (regex of changed
  paths that run the Rust jobs, default every path), `semver-checks` (libraries: compare with the
  latest `v*` tag), `test-timeout-minutes` (the Tests step's budget, compilation included: 1–45,
  default 20; the Rust job's ceiling is 60), `run-ignored` (nextest's `--run-ignored` for the Tests step: `default`, or
  `only` for a nightly caller, below), `postgres` (database tests, below), `nats` (tests that
  need NATS with JetStream, below), `sql-guard-allow` (the one crate directory that may hold raw
  SQL and the tenant binding: `crates/kn-db` in kn-sdk-rust, empty everywhere else), `image`,
  `image-name` and `image-push` (the service image, below), `tag-tests` (tag runs, below).
- **Jobs:** `Changes`; `Rust` (fmt, clippy `-D warnings`, nextest, doc tests, `cargo deny check`,
  semver, and first the wiring checks: no `#[ctor]`, `linkme`, `inventory::submit!`,
  `distributed_slice`; no `AssertSqlSafe`, `set_config`, `app.current_tenant_id` or `SET ROLE` in
  Rust outside `sql-guard-allow`, spec p1/02 C6); `Image`; `Quality Gate`. Every job and run step
  has a timeout.
- **Tag runs:** a `v*` tag push of a commit already on `origin/main` skips `Rust` (its main push
  ran it) and runs only `Changes`, `Image` and `Quality Gate`. A tag off `main` still runs `Rust`;
  `tag-tests: true` always does.
- **Test failure evidence:** nextest uses `--no-fail-fast` to report all failing cases in one
  run. Every failure fails the check; existing timeouts and ignored-test policy still apply.
- **Image cache integrity:** `kn/Dockerfile` locks the shared target cache for its entire
  build-and-copy RUN and refreshes build-context inputs before Cargo (excluding the target
  cache). This prevents cross-branch timestamps or concurrent cache writes from selecting a
  stale local binary. Candidate source labels rely on this build integrity (p2/39).
- **`image: true`** (spec p1/12, D4): the `Image` job builds the `Dockerfile` in
  `working-directory` on every run that changes the Rust paths, and pushes it to
  `ghcr.io/kelta-io/<image-name>` (default: the repo's name) per `image-push`: `tags` (default,
  as ts-ci) pushes `:<version>` and `:<commit sha>` on a `v*` tag; `main` pushes `:<commit sha>` on
  a push to `main` (kn-dev's `kn`). The caller adds `tags: ["v*"]` to its `push` trigger and
  grants the job `permissions: { contents: read, packages: write }`: the template has no
  top-level `permissions`, every other job narrows its token to `contents: read`, and `Image`
  inherits the caller's. The images carry `org.opencontainers.image.source` and `.revision`
  labels; the push step writes the digest to the job summary. Private crates reach the build
  over SSH (below): the job loads every deploy key into an ssh-agent (`--ssh default`) and
  forwards each one alone under its repo's name (`--ssh <repo>=<key>`), because a deploy key
  reads one repo and GitHub takes the first key an agent offers. A service `Dockerfile` mounts
  `type=ssh,id=<repo>,target=/run/kn-ssh/<repo>` for each private `kn-*` repo it builds with and
  routes `https://github.com/kelta-io/<repo>` through that socket; locally it takes `--ssh
  default` or the BuildKit secret `github_token` (kn-core's `Dockerfile` is the model).
- **`postgres: true`** starts PostgreSQL 15 and PgBouncer (transaction mode, any database, any
  role) on the node's Docker for the Tests step, creates `kn_platform` and the database
  `kn_test`, and exports `DATABASE_URL` (the superuser on `kn_test`: the `sqlx::test` master),
  `PGBOUNCER_URL` (host and port) and `SQLX_OFFLINE=true`. `kn_db::testing` gives each test
  database the rest of the role contract (spec p1/02 §6). The containers end after 2 h even if
  the job dies. Locally, `eval "$(scripts/test-db.sh up)"` runs the same step on your Docker;
  `scripts/test-db.sh down` removes it. Each checkout or worktree you run it from has its own
  cluster, and `up` replaces only that one; two sessions in one checkout each set their own
  `KN_TEST_DB_KEY`.
- **`nats: true`** starts NATS 2.11 with JetStream on the node's Docker for the Tests step and
  exports `NATS_URL` (`nats://host:port`, no credentials). The container ends after 2 h even if
  the job dies.
- **Nightly suites:** a slow or Docker-heavy suite is `#[ignore]`d, so pull requests skip it, and
  a second caller, `.github/workflows/nightly.yml` (`schedule` and `workflow_dispatch`, job
  `nightly`, `run-ignored: only`), runs every ignored test of the workspace on `main`. Its
  `nightly / Quality Gate` is not a required check. kn-sdk-rust's runs the kn-outbox crash suite
  (spec p1/05 C1–C3).
- **Private crates:** the job token cannot read other private repos. A repo that depends on
  another `kn-*` repo holds the secret `KN_DEPLOY_KEYS`: for each dependency, a line with the
  repo name, then a read-only deploy key of that repo (OpenSSH private key). The template maps
  each key to its repo with `url.insteadOf`. New dependency: add a read-only deploy key to the
  dependency's repo and append the pair to the consumer's secret. With `image: true`, the
  service's `Dockerfile` also mounts the new repo's id (above).
- `ci-template-selftest.yml` checks the gate logic of both templates, the SQL guard, the Postgres
  steps, the NATS steps, the route-literal check, the `Image` job (each event's tags, the
  deploy keys reaching a `Dockerfile` by repo name), actionlint and the timeout rule on every
  change under `.github/`.

Every TypeScript repo (kn-sdk-web, kn-shell) calls [`.github/workflows/ts-ci.yml`](.github/workflows/ts-ci.yml)
(spec p1/11 Q15) the same way, `uses: kelta-io/kn-dev/.github/workflows/ts-ci.yml@main` with
`secrets: inherit`, and has the same one required check, `ci / Quality Gate`:

- **The repo has** (in `working-directory`): `.node-version` (Node 24), `package.json` with
  `packageManager` (pnpm 10: corepack enables it in the TypeScript job; the Browser job installs it with npm, since the Playwright image has no corepack) and the root scripts `typecheck`, `test`
  (`vitest run --coverage`), `build`, and `test:browser` with `browser: true`; `pnpm-lock.yaml`;
  `biome.json`.
- **Inputs:** `working-directory` (pnpm workspace root, default `.`), `paths` (regex of changed
  paths that run the jobs), `browser` (run `test:browser` in `browser-image`, the pinned Playwright
  image), `image` (build `Dockerfile` on every run; on a `v*` tag push
  `ghcr.io/kelta-io/<repo>:<version>` and `:<sha>`: the caller grants `packages: write`),
  `route-literal-dirs` (page-code directories where a path literal passed to `navigate(`, `to=` or
  `href=` fails the build: pages link by route name).
- **Jobs:** `Changes`; `TypeScript` (`pnpm install --frozen-lockfile`, `biome ci`, `typecheck`,
  `test`, `build`, the route-literal check, `pnpm audit --prod --audit-level high`); `Browser`
  (the checkout streamed into the Playwright container on the node's Docker; results uploaded on
  failure); `Image`; `Quality Gate`. Every job and run step has a timeout.
- **Private packages:** pnpm git dependencies on `kn-*` repos come through `KN_DEPLOY_KEYS`, as
  for Rust: each key is mapped for the `https://github.com/`, `ssh://git@github.com/` and
  `git@github.com:` forms of its repo. `Image` loads the keys into an ssh-agent and builds with
  `--ssh default` and `--ssh <repo>=<key>`, so the `Dockerfile` fetches with
  `RUN --mount=type=ssh`.

## All-in-one binary (`kn/`)

`kn/` is the cargo package of the all-in-one `kn` binary (spec p1/01): every service in one
process for dev, CI and small installs. It wires the same `service()` values as the split
binaries; `kn::services()` is the only list, and a test asserts it equals the union of
`kn::SPLIT_BINARIES`. A new service crate joins both lists in the same PR. Dependencies are
pinned git tags of the `kn-*` repos (the versions `distribution.yaml` will list); CI reads them
with the deploy keys in `KN_DEPLOY_KEYS` (kn-sdk-rust, kn-core, kn-identity and kn-edge; Phase 2 adds a separate read-only Notify key). The
Pingora fork `kelta-io/pingora` is public: `kn/Cargo.toml` carries kn-edge's `[patch.crates-io]`
table (`[patch]` applies only in a workspace root), and `kn/tests/pingora_fork.rs` fails unless
`Cargo.lock` takes every Pingora crate from the fork (spec p1/10 → Pingora), under the one
required check.

**The `kn` image** (spec p1/12, D4): `kn.yml` calls `rust-ci.yml` with `image: true`,
`image-name: kn` and `image-push: main`, so every push to `main` that changes `kn`'s paths
pushes `ghcr.io/kelta-io/kn:<commit sha>` (the digest is in the job summary); pull requests only
build it. `kn/Dockerfile` reads the private repos through the deploy keys forwarded under their
names (one `type=ssh` mount each: kn-sdk-rust, kn-core, kn-identity, kn-edge), a default agent,
or the BuildKit secret `github_token` (the dev stack). A new private dependency adds its mount
line with its deploy key.

**`kn serve`** (`kn/src/serve.rs`, a security path: it builds the edge's trust; spec p1/01 Q10,
spec p1/10) runs the edge in front of core and identity:

- The edge (`kn_edge::service`) holds the public listener on `SERVER_PORT`, and the health-only
  listener on `KN_EDGE_HEALTH_PORT` when set (an intake serving kn-service's health router alone:
  every axum listener of a process serves every service's routes).
- Core and identity serve one loopback listener on an ephemeral port (`kn::serve::LOOPBACK`),
  which only the edge calls. `main()` hands its bound address to the edge as the `kn-core` and
  `kn-identity` upstreams (routes, `/internal/**`, `GET /internal/jwks`) and to identity as core's
  address (unless `KN_CORE_URL` is set). `KN_IDENTITY_URL` and `KN_IDENTITY_INTERNAL_URL` are
  refused (`78`): they would be ignored. Identity runs in `Topology::AllInOne`, so its
  `GET /internal/jwks` joins core's `/internal/**` there.
- The realtime socket (spec p2/02): the edge upgrades `/{slug}/ws/realtime` (route
  `realtime.socket`, kind `ws`) after the bearer check and tunnels it to core on the loopback
  listener, which selects `kn.realtime.v1`. Core's `realtime revocation view` reads
  `KN_REVOCATIONS` like the edge's, so readiness waits for the bucket there too
  (`kn/tests/edge.rs › a_socket_through_the_edge_reaches_core_as_the_user`).
- Trust: the edge's signing key (`KN_EDGE_ASSERTION_SIGNING_KEY_FILE` or
  `KN_EDGE_ASSERTION_SIGNING_KEY`) is the key core's and identity's `Kn-Assertion` verifiers
  trust. Unset, `KN_ASSERTION_PUBLIC_KEYS` becomes its public half; set, it must list it (`78`).
- `kn::read_config()` reads three configs from the same variables into one `kn::ServeConfig`:
  kn-edge's `EdgeConfig` (all-in-one: no upstream addresses), `kn_config::Bootstrap` with the
  declared names `kn::DECLARED_VARS` (kn-config `ServiceVars`: `kn_core::config::VARS`,
  `kn_identity::config::VARS`, `kn_notify::config::VARS` and `kn_edge_core::bootstrap::VARS`; a
  name two services declare is one name; any other unknown `KN_*` name is still refused), and
  kn-identity's `IdentityConfig` (`KELTA_AUTH_ISSUER_URI`, `JWK_SET`, `KN_IDENTITY_HASH_KEY`,
  …); any problem exits `78`. `KN_EDGE_THREADS` sets the process's worker threads.
- The credentials vault (spec p3/05): `kn_core::service` takes `kn_core::config::Outbound
  { egress_roots, notify_internal_url }`. `egress_roots` is read once in `config_from` from
  `KN_TLS_EXTRA_CA_FILE` (optional PEM of CA certificates trusted besides the webpki roots, test
  stacks only; kn-egress's `EXTRA_CA_VAR`, which kn-notify's relay TLS reads too; a bad file
  exits `78`, reported once). `notify_internal_url` is the loopback listener, so core's
  `smtp-login` credential test reaches kn-notify's `POST /internal/notify/credential-tests` there;
  an explicit `KN_NOTIFY_INTERNAL_URL` (kn-core and kn-identity both declare it, for split) is
  refused (`78`). Core's capability route `POST /internal/vault/capabilities/notify.smtp/reads`
  (C14), which kn-notify calls per delivery attempt, is on the same loopback listener behind
  `KN_INTERNAL_TOKEN`; the edge never forwards `/internal/**`
  (`kn/tests/notify.rs › notify_reads_its_smtp_credential_through_the_loopback_listener`: a
  STARTTLS relay with the test-only CA in `kn/tests/fixtures/`). `kn protection clear` takes
  `--credential <id>` with `--tenant` or `--platform` (`kn::tests::protection_commands_are_declared`).
- Module principal tokens (spec p4/02 C22): `Outbound.principal_tokens` is the loopback listener
  and the issuer base, so core's token client sends its `principal-grant` assertions to
  identity's `POST /internal/oauth2/token` there, beside `GET /internal/jwks`; an explicit
  `KN_IDENTITY_INTERNAL_URL` is refused (`78`), as the edge's list already does
  (`kn/tests/modules.rs › core_mints_a_principal_token_through_the_loopback_listener`: the test
  builds the client from `ServeConfig::core_outbound`, the values `services` hands core). A
  suspended principal's token is refused at the edge once kn-identity's marker lands (C24,
  `› a_suspended_principals_token_is_refused_at_the_edge`), and a resume revives none: a second
  replica that never saw the marker refuses it by the `statusChangedAt` rule
  (`› resume_revives_no_token`).
- `migrate`, `outbox` and `streams` accept the same declared names (kn-core's `run_with`,
  `outbox_with`, `streams_with`), so they run in the `kn` container. Core reserves the first
  segment of the issuer base's path as a tenant slug (`CoreSegments`, spec p1/10 Q7), in `serve`
  and in `migrate`.
- The edge has no schema and no migrate step: core's steps write its routes, route policies and
  settings (kn-core vendors the kn-edge package) and provision `KN_REVOCATIONS`.
- Readiness waits for every startup task: core's, identity's and the edge's eight (settings,
  NATS subscriptions, tenants, route table, JWKS, revocation view, route policies, PROXY
  settings). Core's include `module registry seed` (spec p4/01 C23): not done until every version
  of the distribution's module seed is in the platform registry with equal digests, and it names
  `kn migrate` until then (`kn/tests/process.rs › serve_waits_for_the_module_seed`). `kn::serve`'s tests check the edge's internal calls are served on the loopback
  listener and its tasks are registered; `kn/tests/listeners.rs` checks all three listeners
  report the process's readiness and that the health listener serves nothing else.

`kn migrate` is the all-in-one schema and stream writer (spec p1/02, p1/05): it applies
`kn::migrations()` (core first, then each module in dependency order) and runs
`kn::steps(nats)` in the same order (core's `provision-streams`, then
`load-core-metadata-package`, `seed-module-registry` (spec p4/01 C22: the distribution's module
seed, kn-core `metadata/modules/`, as `origin: distribution` platform registry versions, then their
packages' platform content; it replaced `load-system-module-packages`), `edge-routes`,
`edge-route-policies`, `reconcile-collection-tables`,
`warn-tenants-on-edge-segments` and `enqueue-search-reindex`, then identity's
`provision-identity-buckets`), reading only the
`DATABASE_*` and `NATS_*` values through `kn_core::migrate::run`. A service with a schema joins
both lists, and its `service()` gets `kn::MIGRATE_COMMAND`, so a schema that is behind logs "run
`kn migrate`". `provision-streams` also creates the revocation bucket `KN_REVOCATIONS` (spec p1/10,
p1/09b), the search consumer's durable `kn-core-search-indexer` on `KELTA_RECORDS` (spec
p2/32) and the record flows' durable `kn-core-flow-records` there, at the stream's end (spec
p3/07); `enqueue-search-reindex` enqueues one all-collections search job per tenant that has user
collections and never finished one. `serve` runs the consumer as the critical task `search
indexer`, the record flows' consumer as the critical task `flow record triggers` (each record
event starts the active record flows it matches, spec p3/07), and retries, reindex jobs and
coverage walks as the task `search reindex`; its startup
task `search database settings` warns, without gating readiness, when PostgreSQL's
`log_parameter_max_length` is not `0` (`compose/infra.yaml` sets it) or `ts_match_vq` /
`ts_match_qv` is LEAKPROOF. It also creates the stream `KELTA_EVENTS` (`kelta.event.<tenantId>.<eventType>`,
24 h) and the flow events consumer's durable `kn-core-flow-events` at "new" (spec p3/09 C4;
`KELTA_TRIGGERS` is never provisioned): the audit writer copies each stored event of a
triggerable `event-types` entry there through core's outbox, and `serve` runs the consumer as the
critical task `flow event triggers`, which starts the tenant's active event flows. Identity's step creates its four buckets `KN_IDENTITY_PENDING`, `KN_IDENTITY_CODES`,
`KN_IDENTITY_SESSIONS` and `KN_IDENTITY_TICKETS` and, idempotently, `KN_REVOCATIONS` too.

kn-identity has its own transactional outbox in schema `identity` (its migration
`0002_identity_outbox.sql`, spec p1/09b C18): a revocation enqueues the access tokens' markers in
the revoking `TenantTx`, and kn-identity's own relay (the background task `identity outbox
relay` of its `service()`, on `kn-outbox`) publishes them to `$KV.KN_REVOCATIONS.j.<jti>`, beside
core's relay. Serve is not ready without `KN_REVOCATIONS` (the startup task `revocations bucket
check`); a bucket failure stalls only identity's relay. `kn/tests/process.rs` checks both in the
all-in-one binary (`missing_revocations_bucket_is_not_ready`, `identity_markers_are_relayed`; the
latter also sees the edge refuse the revoked token).

**Jobs** (spec p3/01, runbook kn-core `docs/runbooks/jobs.md`): kn-core's `service()` runs the
background tasks `job scheduler` (every `jobs.scheduler.tick-seconds`, one `TenantTx` per tenant,
due `scheduled-jobs` rows to `job-runs` and queue jobs) and `job workers` (kn-sdk-rust `kn-jobs` on
`public.job_queue`: `jobs.workers`, `jobs.lease-seconds`, `jobs.queue.poll-ms`,
`jobs.max-concurrent-per-tenant`), so `kn serve` and every split `kn-core` replica run both; a slot
runs once across replicas (`FOR UPDATE SKIP LOCKED`). `kn migrate` creates the queue tables with
core's migrations.

`kn events dead list|replay <id>|discard <id>` is kn-core's dead-letter command for the work consumers
(spec p2/11; `kn` embeds it like the commands below, runbook kn-core `docs/runbooks/outbox.md`).

`kn outbox dead list|replay <id>|discard <id>` (`DATABASE_*` only) and `kn streams sync`
(`NATS_*`, and `DATABASE_*` for the stream settings) are kn-core's operator commands (spec p1/05,
runbook kn-core `docs/runbooks/outbox.md`): `kn::cli::Command` embeds kn-core's clap types
(`kn_core::cli::OutboxCommand`, `StreamsCommand`) and runs kn-core's runners
(`kn_core::cli::outbox`, `kn_core::cli::streams(BUILD.name, …)`), so they take the same
arguments, read the same config, exit the same way (`0`, `1`, `78`) and connect to NATS as `kn`.
A service's command joins `kn` the same way: its crate makes the types and runner public, and
`kn` embeds them; never copy one. `kn outbox dead` covers core's queue (`public.outbox_dead`), the audit queues (`audit_queue`,
`identity_audit_queue`) and kn-identity's own (`identity.outbox_dead`): `kn` runs
`kn_core::cli::outbox_with` with `kn_identity::store::outbox_schema()` and `audit_queue_schema()`, and
`list` prints each row's `schema` (spec p1/09b X3, p2/11).

`kn rate-admission check|install|clear <key> [--tenant <id> | --tier <code>]` is kn-core's operator
command for the rate admission authority (spec p2/18, runbook kn-core
`docs/runbooks/rate-admission.md`): `DATABASE_*` only, exit `0`, `1` or `2`. `check` is read-only.

`kn modules keys rotate [--purpose module-call|principal-grant] [--emergency] [--reason <text>]` is
kn-core's rotation of the module signing rings (spec p4/02 C3, runbook kn-core
`docs/runbooks/module-signing.md`), embedded as `kn_core::module_signing::cli::modules_with`
(`kn::tests::modules_keys_rotate_is_declared`): `DATABASE_*` and the field-key ring, exit `0`, `1`
(too soon, without `--emergency`), `2` usage or `78`. `kn migrate` writes no key: core's startup
task `module signing keys` fills each ring under its lock, and readiness waits for it.

`kn bootstrap [--claim-link-out <path> [--reset-admin-credential]]` and `kn identity-client-secret
<client-id> --out <path>` are kn-identity's one-shot commands (spec p1/09a → Bootstrap, Clients).
`kn/src/identity_commands.rs` (a security path, `.github/CODEOWNERS`) only parses the arguments
with `kn-identity-admin`'s clap types and calls its runners, which own the config, the database
work and the exit codes (`0`, `1`, `2`, `78`). Bootstrap provisions the first tenant, grants its
admin the platform-admin role when no one holds an effective grant, and gives the admin a first
credential: `KELTA_BOOTSTRAP_ADMIN_PASSWORD` (stored with `force_change`) or a claim link written
only to the new `0600` file `--claim-link-out`. Neither command prints a password, a link or a
secret. A split install runs `kn bootstrap` from the `kn` image as a Job. Both read the
environment with kn-identity's declared names only (kn-identity v0.4.3), so they refuse the
edge's `KN_EDGE_*` and `KN_SHELL_URL` (`78`): run them without the edge's values (the dev stack's
`kn-bootstrap` service), not in `kn serve`'s container.

`kn`'s tests run on `postgres: true` databases (`kn_db::testing::TestDatabase`) and a NATS server
in Docker (`kn_nats::testing::NatsServer`), like kn-core's. Test builds compile kn-identity's
password hashing (`argon2`, `bcrypt`, …) at `opt-level = 3`, as kn-identity's workspace does.
The tests that run `kn serve` (`kn/tests/common`) reach every service through the edge, as a
browser or API client does: first access by claim link, the code flow, then the access token
(`kn/tests/edge.rs › a_request_through_the_edge_reaches_core_as_the_user`, spec p1/10 C7, M1).
None signs a `Kn-Assertion`: the edge strips a client's.

`kn config export --base-url <origin>/<slug> --output <new-directory>` (spec p2/20,
`kn/src/config_export.rs`) writes the tenant's configuration tree through the public API alone: no
`DATABASE_*`, `NATS_*` or service value. The token is `KN_API_TOKEN` or a `0600` `--token-file`,
never an argument. `core_config_tree::verify` checks the whole answer before a byte is written. A
private sibling stage and one `renameat_with(NOREPLACE)` publish it: an existing name is refused,
never replaced, and every step is relative to a held directory handle. Windows refuses: no safe
handle-relative exclusive move exists yet (annex → Windows). Exit `0`, `2` usage, `1` the rest.

`kn config plan`, `apply` and `approve` (spec p2/31 R46, R47, `kn/src/config_export/plan.rs`) are
API clients too: no database or NATS value, a finite deadline and a response cap. `plan` sends the
directory's base files and the selected overlay, refuses a symlink or a path outside the directory,
and with `--out` writes a private plan file; `apply` repeats its digest and consent, and its optional
`--environment` must match the plan. `approve` signs a person in with the browser code flow
(`--issuer`, `--client-id`, default `kelta-cli`) and approves one digest, so a PAT can apply it
once. Output is counts, actions and keys; `--show-values` adds the changes. Exit `0`, `2` usage,
`1` the rest, and `plan --detailed-exitcode` exits `3` on a non-empty plan.

`kn config bundle pack` and `--bundle` (spec p2/36, `kn/src/config_export/bundle.rs`): `pack`
writes a sealed export and its `seed/` folder as a deterministic `*.kn-bundle.tgz` (ustar as
kn-protocol's `scripts/bundle.mjs`, gzip with mtime `0`), and refuses an existing name. `plan` and
`apply --bundle <file>` read it with the bundle limits (32 MiB unpacked, 40000 files, regular files
only, `bundle.json`, `tree/` and `seed/` only) and send its tree, manifest and seed records: the
server never receives an archive. A bundle plan is always a merge; `--no-seed` leaves the records
out, and an apply whose seeds fail exits `1`. `kn config pull --checkout <git work tree>
--environment <env>` (spec p2/37 R1–R3, `kn/src/config_export/pull.rs`) makes the checkout's item,
sidecar and selected-overlay files equal the export, keeps every other file and overlay, refuses a
dirty path or a symlink, writes relative to a held directory handle and never commits.

`.github/workflows/config.yml` (spec p2/37 R5–R11, runbook `docs/config-repo.md`) is the reusable
workflow a tenant's configuration repository calls per environment: `plan` (`workflow_run`, fork
stop, PR comment, commit status `config plan / <env>`), `apply` (plan job, then the protected
Environment's job sends that digest) and `drift` (schedule). It takes `kn` out of `kn-image` by
digest, and callers pass `secrets: inherit` so each Environment's `KN_API_TOKEN` reaches only its
job. `.github/scripts/selftest-config.sh` checks it under `ci-template-selftest.yml`.
`config-staging.yml` applies `samples/staging-tree/` to staging's sample tenant on each pin and
then checks drift (spec `specs/ops/homelab-staging.md` §6 V11).

## Dev stack (`compose.yaml`)

`docker compose up --build --wait` (with `GH_TOKEN=$(gh auth token)` for the build, which reads
the private `kn-*` repos through the BuildKit secret `github_token`) runs `kn` on Postgres 15
and NATS. `kn/Dockerfile` builds the image: a static musl binary on distroless, plus busybox's
`wget` for the healthcheck (`docker build --ssh default -t kn kn/` works too, with your own key
in the agent).

- **Infrastructure** (`compose/infra.yaml`): `postgres`, `nats` and their volumes, which
  `compose.yaml` and the split stack (below) both `include`, so the two topologies run one
  definition. Its images are `distribution.yaml`'s `infrastructure` (`distribution.py check`).
- **Role init script** (`compose/postgres/10-kelta-next.sh`, the config `kn-postgres-init` of
  `compose/infra.yaml`): on an empty data volume the postgres image runs it once as the superuser. It creates the database and role contract of
  spec p1/02 (kn-core `docs/schema.md`): `kn_platform` (NOLOGIN, BYPASSRLS), the app role
  `kn_app` (LOGIN, NOINHERIT, member of `kn_platform`) and the database `kelta_next` owned by
  `kn_platform`, with collation and ctype `C` (spec p1/08 X10: text sorts byte-wise, as in
  production). A change to it needs `docker compose down -v`. Never create roles in a migration.
- **`nats`**: NATS 2.11 (identity's KV buckets need it, spec p1/09a) with JetStream on the
  `nats-data` volume, healthy once JetStream answers (`/healthz?js-enabled-only=true` on the
  monitor port 8222, not published).
- **`kn-migrate`**: a one-shot service running `kn migrate` with only `DATABASE_URL`,
  `DATABASE_PASSWORD`, `NATS_URL` and the issuer base `KELTA_AUTH_ISSUER_URI` (for the reserved
  tenant slugs): it applies the schema, then provisions the streams (spec
  p1/05, C15), the revocation bucket `KN_REVOCATIONS` and identity's KV buckets
  (`KN_IDENTITY_PENDING`, `_CODES`, `_SESSIONS`, `_TICKETS`). `kn` (serve) depends on it with `condition:
  service_completed_successfully`, so serve never starts against a schema migrate refused, and
  serve itself never migrates or creates a stream. Rerun it with `docker compose run --rm
  kn-migrate`; a second run applies nothing. The operator commands run in a one-off container
  of this service, which has only the database, NATS and issuer values: `docker compose run
  --rm kn-migrate outbox dead list`, `docker compose run --rm kn-migrate streams sync`. They also
  run in the `kn` container (`docker compose exec kn /usr/local/bin/kn outbox dead list`), since its
  kn-identity and kn-edge values are declared variables (`kn::DECLARED_VARS`). `kn bootstrap`
  and `kn identity-client-secret` accept this same declaration set through admin `main_with`
  entry points, so they also run in the `kn` container. Their parsed-Config `run` functions
  retain their existing signatures. Unknown `KN_*` names still exit `78` without logging values.
- **`kn-bootstrap`**: a one-shot `kn bootstrap` after `kn-migrate` (spec p1/09a): the tenant
  `KN_DEV_TENANT_SLUG` (default `dev`), its admin `KN_DEV_ADMIN_EMAIL` with the platform-admin
  grant, and the dev password `KN_DEV_ADMIN_PASSWORD` (at least 15 characters). It is stored
  with `force_change`: the first sign-in shows the change form, and the new password continues
  the sign-in (spec p1/09b → Forced change at sign-in); direct login with it answers `403
  credentials_expired`. `kn` depends on it like on `kn-migrate`. A rerun changes nothing, and
  keeps the credential the admin has. A claim link instead of a password: `kn bootstrap
  --claim-link-out <path>` with `KELTA_BOOTSTRAP_ADMIN_PASSWORD` empty (with a password,
  bootstrap writes no link), for an admin without a credential; the link is written only to that
  file in the container (copy it out with `docker compose cp`), never printed. The test stack
  does this (below).
- **`kn`** runs the edge (spec p1/10) on its one published port, `KN_DEV_HTTP_PORT`: clients use
  the shell `http://localhost:8080/<slug>/…`, the issuer `http://localhost:8080/auth/<slug>` and
  the API `http://localhost:8080/<slug>/api/…`. The issuer base has the path `/auth` (an issuer
  base without a path takes its whole host, and no core route would answer there), so a tenant
  slugged `auth` is unreachable. It is healthy once `/actuator/health/readiness` answers 200,
  which needs the schema at head, core's and identity's outbox partitions loaded, the streams,
  `KN_REVOCATIONS` and identity's buckets present, identity's settings loaded from core over the
  loopback listener, and the edge's startup tasks done (its settings, tenants, route table,
  policies, JWKS and revocation view). `stop_grace_period` covers the 30 s shutdown deadline.
- **`kn-shell`** (spec p1/11): the shell's nginx image, built from the private git context
  `https://github.com/kelta-io/kn-shell.git#${KN_DEV_SHELL_REF:-v0.9.4}` with the same
  `GH_TOKEN` (BuildKit secret `GIT_AUTH_TOKEN` for the context, `github_token` for its `@kn/*`
  git dependencies). Its entrypoint writes `/ui/shell/config.json` from the stack's
  `KELTA_AUTH_ISSUER_URI`; it holds no secret and is not published: the edge in `kn` routes `/`,
  `/ui/shell/**` and the `/{slug}/…` pages to it at `KN_SHELL_URL` with the `shell` header
  profile (kn-core's `kn-shell` routes), and answers 502 `UPSTREAM_UNAVAILABLE` while it is down.
- **The stack origin** (spec p1/11 X4): the shipped seed lists only `http://localhost:5173` (Vite)
  in the SPA client `kelta-platform`'s redirect URIs and in `identity.cors.allowed-origins`.
  `scripts/stack-origin.sh` adds the stack's origin to both and sets `platform.public-base-url`
  (the claim-link fallback when `platform.ui-base-url` is blank) through core's settings API, signed in
  as the platform admin with the CLI client: run it once per stack after the admin has a password
  it may keep (`NEW_PASSWORD` changes the dev password at that first sign-in; on the test stack,
  after `acceptance/platform/identity-first-access.sh`). A rerun changes nothing.
- Dev values only (passwords, encryption key, internal token, identity's RSA signing key
  `JWK_SET` and `KN_IDENTITY_HASH_KEY`, the edge's P-256 signing key
  `compose/kn/edge-assertion-signing-key.test-only.pem`, mounted as the compose secret
  `kn_edge_assertion_signing_key` for `KN_EDGE_ASSERTION_SIGNING_KEY_FILE`). No stack file sets
  `KN_ASSERTION_PUBLIC_KEYS`: `kn serve` derives it, so core and identity trust the edge alone.
  `compose.yaml` never sets `KN_IDENTITY_DIRECT_LOGIN_ALLOWED`; only the test stack's override
  does. Ports bind to 127.0.0.1 and move with `KN_DEV_HTTP_PORT`, `KN_DEV_POSTGRES_PORT` and
  `KN_DEV_NATS_PORT`. These are compose variables, never read by a kn binary. The
  `acceptance/platform/` suite reads the streams through the published NATS port. Later slices add their
  services here.

## Test stack (`compose.test.yaml`)

`GH_TOKEN=$(gh auth token) docker compose -f compose.yaml -f compose.test.yaml up --build --wait`
runs the dev stack as the `acceptance/` suites need it: the real edge in `kn serve` (spec
p1/10; the test edge of spec p1/09a §6 is retired).

- Clients use the dev stack's one port, `KN_DEV_HTTP_PORT` (default 8080): shell
  `http://localhost:8080/<slug>/…`, issuer `http://localhost:8080/auth/<slug>`, API
  `http://localhost:8080/<slug>/api/…`. A second stack
  next to the dev stack needs its own project name (`-p`) and its own three `KN_DEV_*_PORT`s.
- The override sets `KN_IDENTITY_DIRECT_LOGIN_ALLOWED=true` on `kn` and gives the admin first
  access by claim link on `kn-bootstrap` (below). It signs nothing and trusts no other key: core
  and identity trust the edge alone, as on the dev stack.
- **First access by claim link** (spec p1/09b Q9, X10): a bootstrap password must be changed at
  the first sign-in, so the suites cannot use one. The override runs `kn bootstrap
  --claim-link-out /tmp/kn-claim-link` with `KELTA_BOOTSTRAP_ADMIN_PASSWORD` empty: the admin
  gets a link, never a password. `acceptance/platform/identity-first-access.sh` copies
  the link out of the exited `kn-bootstrap` container (`docker compose … cp
  kn-bootstrap:/tmp/kn-claim-link -`), redeems it with `OIDC_PASSWORD` and prints `OIDC_ISSUER`
  and `OIDC_USERNAME`; with `TENANT_SLUG` it bootstraps a second tenant whose admin is not the
  platform admin. Run it once after `up`: an `up` before the link is redeemed fails at
  `kn-bootstrap` (the file exists) until `down`.
- **The suites' refresh client** (spec p1/09b):
  `acceptance/platform/identity-refresh-client.sh` signs the stack admin in and adds a body-refresh copy
  of the SPA client to `identity.clients` through core's settings API, then prints
  `OIDC_REFRESH_CLIENT_ID` and `OIDC_REFRESH_REDIRECT_URI`. No stack file seeds a test client.
- **The shell's origin** (spec p1/11 X4): after first access, `ADMIN_PASSWORD=<the admin's new
  password> scripts/stack-origin.sh` (with the stack's `KN_DEV_HTTP_PORT`) adds the stack origin
  to the SPA client and `identity.cors.allowed-origins`, as on the dev stack (above).
- Only this override and the split one (`compose.split.test.yaml`) set
  `KN_IDENTITY_DIRECT_LOGIN_ALLOWED`; `compose.yaml` and `compose.split.yaml`, which installs
  copy, never do (spec p1/09a Q8). `kn/tests/compose.rs` checks it, that the edge signs with the
  dev key file and neither file sets `KN_ASSERTION_PUBLIC_KEYS` or another key, that the issuer
  base is under `/auth` on the one published port, that `kn-shell` is in the default stack behind
  the edge, and that each test stack's bootstrap writes a claim link with the password variable
  empty; it checks the split and gate stacks too (below). `kn.yml` runs on changes to any compose
  file or `compose/`.

## Split stack (`compose.split.yaml`)

```bash
eval "$(python3 scripts/distribution.py env)"
docker compose -f compose.split.yaml up --wait                            # dev
docker compose -f compose.split.yaml -f compose.split.test.yaml up --wait # for the suites
```

Phase 3 adds `compose.split.p3.yaml` (`x-kn-phase: 3`) after the Phase 2 overlays: `kn-core`'s
`KN_NOTIFY_INTERNAL_URL=http://kn-notify:8081` for `smtp-login` credential tests (spec p3/05
C17). It is not in `compose.split.p2.yaml`, since a released Phase 2 kn-core refuses the name.
Phase 4 adds `compose.split.p4.yaml` (`x-kn-phase: 4`) after it: `kn-core`'s
`KN_IDENTITY_INTERNAL_URL=http://kn-identity:8081`, the edge's JWKS address, for principal-token
grants (spec p4/02 C22). A Phase 4 split `kn-core serve` exits `78` without it, and a released
Phase 3 kn-core refuses it.

One service per binary, the shape a split install runs (spec p1/12 → The split topology). The
homelab staging app (homelab-argo `kelta-next-staging/`, spec `specs/ops/homelab-staging.md`) runs
the same shape in Kubernetes, with fresh sealed secrets, TLS and its own CNPG cluster and NATS;
the images reach it through `staging-mirror.yml`, which copies `distribution.yaml`'s images by
digest into the homelab registry (secrets `KN_STAGING_REGISTRY*`). It builds nothing: every platform image is
`distribution.yaml`'s, by digest, through the `*_IMAGE` variables (`up` refuses an unset one).
Project name `kelta-next-split`; Postgres and NATS are `compose/infra.yaml`'s.

- **Services**: `kn-core-migrate` (kn-core `migrate`) → `kn-identity-migrate` (kn-identity
  `migrate`) → `kn-bootstrap` (`kn bootstrap` from the all-in-one image, a Job in Kubernetes) →
  `kn-core` ×2 (spec p1/12 D3) → `kn-identity` (internal listener 8081: the JWKS for the edge) →
  `kn-edge` (the one published port, `127.0.0.1:${KN_DEV_HTTP_PORT:-8080}`), plus `kn-shell`.
- **Origins** (spec p1/12 D2): the app on `http://app.localhost:8080`, the issuer base on its own
  origin `http://auth.app.localhost:8080` (empty path): two origins of one site, as in
  production. Browsers and curl resolve `*.localhost` to loopback; Node needs `--add-host` (the
  gate runner) or `/etc/hosts`. The shell signs in after `scripts/stack-origin.sh` with
  `STACK_ORIGIN=http://app.localhost:8080` and `ISSUER=http://auth.app.localhost:8080/<slug>`.
- **Keys and tokens**: `compose.yaml`'s dev values. The edge signs with the test-only PEM (a
  Compose secret); core and identity get its public half written out as
  `KN_ASSERTION_PUBLIC_KEYS` (no `kn serve` derives it here). One `KN_INTERNAL_TOKEN` in edge,
  core and identity; identity's `JWK_SET` and `KN_IDENTITY_HASH_KEY` (also in `kn-bootstrap`, for
  `kn identity-client-secret`) and `KELTA_ENCRYPTION_KEY` are the dev stack's.
- **`compose.split.test.yaml`**: `KN_IDENTITY_DIRECT_LOGIN_ALLOWED=true` on `kn-identity`, and
  first access by claim link on `kn-bootstrap`, as `compose.test.yaml` does. The
  `acceptance/platform/` scripts take the split service names (`kn-core`, `kn-identity`, `kn-edge`, `kn-core-migrate`,
  `kn-bootstrap`, `nats`).
- `kn/tests/compose.rs` checks the public half matches the PEM, the shared token and dev values,
  the origins, that only the edge is published, and that the stack names only
  `distribution.yaml`'s image variables.

## Phase 3 test stacks (`compose.p3.test.yaml`, `compose.split.p3.test.yaml`)

Spec p3/15 C17, C18: the git connector's cases push to a GitHub stand-in, never to github.com.

```bash
# all-in-one
GH_TOKEN=$(gh auth token) docker compose -f compose.yaml -f compose.test.yaml -f compose.p2.yaml \
  -f compose.p3.test.yaml up --build --wait
# split: Phase 3 images in the *_IMAGE variables (a candidate file's `env`)
docker compose -f compose.split.yaml -f compose.split.test.yaml -f compose.p2.yaml \
  -f compose.split.p2.yaml -f compose.split.p3.yaml -f compose.split.p3.test.yaml up --wait
```

- **`github-stand-in/`** (its `README.md` is the manual): `server.mjs`, one Node 24 file with no
  dependency and its state in memory, serves spec p3/15 §7's GitHub paths over HTTPS on 443 for
  the host `github-stand-in`, and the test-only admin API (Annex A) over HTTP on 8080. Its CA,
  `certs/ca.test-only.pem`, permits only `DNS:github-stand-in` (`nameConstraints`), and its key
  was never written under the repo; `certs/` is a security path (rule 10, CODEOWNERS). The
  `github-stand-in` workflow runs its `node --test` and `smoke.sh` on each pull request that
  touches it and pushes `ghcr.io/kelta-io/kn-github-stand-in:<commit>` from `main` (the digest is
  in the job summary). `github-conformance.yml`, manual and outside the gate, runs
  `conformance.mjs` against two scratch github.com repositories with the repository secret
  `KN_GITHUB_CONFORMANCE_TOKEN` and fails unless the transcript equals `conformance/expected.json`.
- **`compose/github-stand-in.yaml`** (`x-kn-phase: 3`, so released Phase 1 and 2 distributions
  leave it out): the one stand-in definition, pinned by digest, `sysctls` so `node` binds 443,
  healthy once `/_admin/health` answers. Only the admin API is published, on
  `127.0.0.1:${KN_DEV_GITHUB_PORT:-8027}`; port 443 is reached on the stack's network.
- **The overlays** (`x-kn-phase: 3`): `compose.p3.test.yaml` follows `compose.test.yaml` and
  `compose.p2.yaml`; `compose.split.p3.test.yaml` follows `compose.split.p3.yaml`. Each includes
  the stand-in and mounts its CA as the compose config `github-stand-in-ca` on core's service
  (`kn`, `kn-core`), with `KN_TLS_EXTRA_CA_FILE` naming the file. Both need Phase 3 images: a
  released Phase 1 or 2 core refuses the variable (`78`). `kn/tests/compose.rs` checks them, and
  that no other compose file sets `KN_TLS_EXTRA_CA_FILE`, names the CA or includes the stand-in: a
  dev stack used with a real token never trusts a test CA.
- **`KN_PHASE=3`**: `scripts/stack-origin.sh` and `acceptance/gate/fixtures.sh` add
  `github-stand-in:443` to the platform setting `net.egress.allowed-hosts` (the stand-in's address
  is private, spec p3/05 C22), keeping its entries and writing nothing when it is listed;
  fixtures.sh also bootstraps the git tenant `gate-git`, which no other case writes.
  `acceptance/gate/env.sh kn-automation` gives `acceptance/automation` tenant A's accounts and
  `GIT_TENANT_BASE_URL`, `GIT_TENANT_TOKEN` (the git admin's session), `GIT_TENANT_PAT` (that
  admin's PAT), `GITHUB_STAND_IN_URL` (`http://localhost:${KN_DEV_GITHUB_PORT:-8027}`, unless the
  caller sets it: `gate.sh` gives a Phase 3 runner `http://github-stand-in:8080`) and
  `GITHUB_STAND_IN_API` (`https://github-stand-in`).
- The gate (spec p3/16 C4): `distribution.py stack-files` layers, for each phase from 3,
  `compose.p<m>.yaml`, the topology's test overlay (`compose.p<m>.test.yaml`, or
  `compose.split.p<m>.yaml` and `compose.split.p<m>.test.yaml`), then `compose.p<m>.gate.yaml`,
  each optional and each marked `x-kn-phase: m`. `compose.p3.gate.yaml` resets the stand-in's ports
  and sources the config `github-stand-in-ca` from `KN_GATE_GITHUB_STAND_IN_CA`, which `gate.sh`
  reads from `github-stand-in/certs/ca.test-only.pem` from phase 3 and forwards to compose and the
  runner, as the role script and edge key are.

## Phase 4 test stacks (`compose.p4.test.yaml`, `compose.split.p4.test.yaml`)

Spec p4/01 C24: the module host's cases fetch module versions from the module fixture
(`acceptance/modules/support/module-fixture.mjs`), an HTTPS server the Playwright worker runs for
the one host `module-fixture` on port 8443. The overlays (`x-kn-phase: 4`) follow the Phase 3 test
overlays:

```bash
GH_TOKEN=$(gh auth token) docker compose -f compose.yaml -f compose.test.yaml -f compose.p2.yaml \
  -f compose.p3.test.yaml -f compose.p4.test.yaml up --build --wait
docker compose -f compose.split.yaml -f compose.split.test.yaml -f compose.p2.yaml \
  -f compose.split.p2.yaml -f compose.split.p3.yaml -f compose.split.p3.test.yaml \
  -f compose.split.p4.yaml -f compose.split.p4.test.yaml up --wait
```

- **Trust**: core's service (`kn`, both `kn-core` replicas) gets `KN_TLS_EXTRA_CA_FILE` naming the
  compose config `test-ca-bundle`, `compose/test-ca-bundle.test-only.pem`: the GitHub stand-in's
  CA, then the fixture's (`acceptance/modules/support/certs/ca.test-only.pem`), each permitting one
  name. `kn/tests/compose.rs` checks the bundle is exactly those two files.
- **Name**: `extra_hosts: ["module-fixture:host-gateway"]` on core's service, so the fixture on
  this machine answers. In the gate, `compose.p4.gate.yaml` (all-in-one) and
  `compose.split.p4.gate.yaml` (split, which `distribution.py stack-files` layers in place of the
  shared gate overlay) reset it and take the bundle by content from `KN_GATE_TEST_CA_BUNDLE`; the
  runner container joins the stack's network as `module-fixture` (spec p4/15 wires both in
  `gate.sh`).
- **Address**: `KN_PHASE=4` makes `scripts/stack-origin.sh` and `acceptance/gate/fixtures.sh` add
  `module-fixture:8443` to `net.egress.allowed-hosts`, an exact host and port, keeping its entries.
- No other compose file names `module-fixture` or the bundle (`kn/tests/compose.rs`).

## Gate stacks (`compose.gate.yaml`, `compose.split.gate.yaml`)

The gate (spec p1/12) runs each topology as dev stack + test override + gate override:
`compose.yaml compose.test.yaml compose.gate.yaml` (all-in-one) and `compose.split.yaml
compose.split.test.yaml compose.split.gate.yaml` (split), with `up --no-build --wait`.

- `compose.gate.yaml` replaces every build of `compose.yaml` with `distribution.yaml`'s image
  (`KN_IMAGE` for `kn`, `kn-migrate` and `kn-bootstrap`; `KN_SHELL_IMAGE`), drops the build
  secrets and runs `kn` ×2 (each replica its own edge, core and identity).
- Both publish **no host port** (`ports: !reset []`): gate stacks and developers' stacks on one
  Docker daemon never collide. The runner container joins the stack's network and forwards its
  own `127.0.0.1:8080` to the edge (`acceptance/gate/loopback.mjs`).
- Both hand the role init script and the edge's key over **by content**
  (`configs`/`secrets` from the variables `KN_GATE_POSTGRES_INIT` and `KN_GATE_EDGE_SIGNING_KEY`):
  on `kn-runner` the Docker daemon is the node's and cannot see the runner's checkout, so a bind
  mount or a `file:` source from it would be empty. The dev and split stacks use files.
- `kn/tests/compose.rs` checks no port, no bind mount, the content-sourced config and secret,
  the pinned image variables and the replicas.

## Gate runner (`scripts/gate.sh`, `gate.yml`)

`KN_GATE_PHASE` selects the runner's checked `acceptance/gate/p<n>.yaml` (default 1).
Missing/unsafe phase inputs or mismatched list/suite `KN_PHASE` values fail before stack work.
Every host/container verdict command receives the selected list and fixtures receive the
phase. Later phases use separate compose project/output defaults; Phase 1 keeps its paths.
Phase 2's cumulative list is `acceptance/gate/p2.yaml` (acceptance/gate README → Source-candidate
workflow selection); Phase 3's is `acceptance/gate/p3.yaml` (every `p2.yaml` entry at `KN_PHASE=3`,
then `kn-automation`; spec p3/16). No runner code names a phase: scripts test `KN_PHASE >= n`.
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
checkout's `acceptance/` (below): a gate runs the tests of the kn-dev commit it runs from.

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
  containers' logs, `scan-secrets.sh` (a hit fails the run and drops the file), the copy out,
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
  Secrets: `KN_DEPLOY_KEYS` and `KN_GATE_DEPLOY_KEYS` (for `distribution.py check`); `report`
  needs none.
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
[`candidate upstream-tag validation`](specs/p2/milestones/candidate-upstream-tag-validation.md).

## `distribution.yaml`

Candidate provenance helpers (p2/39): `scripts/candidate_images.py` verifies the content-addressed
OCI index/manifest/config chain for an explicit platform and checks the runnable config's source
and revision labels, retaining all selected digests. `scripts/candidate_ci.py` verifies successful
trusted main-push CI, every requested runtime job and the actual full checkout commits recorded
by checkout in those jobs. PR head statuses and skipped jobs are insufficient. These helpers do
not yet publish candidates or enable candidate CLI mode; the publisher still needs integration.
`scripts/candidate_actions.py` first proves the exact commit is reachable from current main
using the candidate-to-main merge base, then reads authoritative run/job metadata and actual
checkout logs, with bounded responses and pagination. Historical main CI alone is insufficient
after a force push. Its main-only manual `source-verification.yml` workflow uses the existing
`KN_GATE_GH_TOKEN` credential with Actions-read and Contents-read permissions;
that credential needs access to every selected private source repository. The local CLI may use
the existing gh credential. No credential value is printed or extracted. This is source-CI
evidence, not a full candidate/gate verdict. `LiveSources.image_provenance` connects
the OCI verifier to `scripts/candidate_registry.py`: bounded GHCR metadata reads by digest,
scoped pull authentication and HTTPS redirects that strip credentials. An unreadable registry
fails; the released push-log fallback is never candidate provenance. `scripts/candidate_node.py` checks the
private SDK archive checksum, clean exact-source provenance and private package marker without
extracting/executing it, rejecting duplicate/unsafe paths and links. The existing installed Node
regressions still run in SDK CI; archive inspection does not replace them. Tests run in
distribution CI.

The main-only source diagnostic optionally accepts an immutable `image` input. After source
CI/main ancestry succeeds, it tests that exact OCI chain with kn-dev's own package-read token,
the same registry identity as the gate, and retains a separate image proof only on success.
Source proof is retained before the optional registry step, so a registry refusal cannot be
mistaken for failed source CI. This read-only access probe neither publishes nor runs images.

`scripts/candidate_artifacts.py` consumes evidence only from a successful main push/manual
publisher workflow, with the expected workflow path/job, exact recorded checkout and matching
current run-attempt artifact. It checks current-main ancestry for the publishing workflow
implementation and selected source, refuses expired/unavailable artifacts and reads bounded
ZIP members without extracting uploaded paths. Callers must still validate the returned Node
archive/checksum or Cargo/OCI evidence; this transport alone is not a candidate gate verdict.
Rust callers use `source-candidate.yml`, job `candidate`, artifact
`image-candidate-<source-sha>-<run-id>-<attempt>`. Node uses `node-candidate.yml` and
`sdk-node-<source-sha>-<run-id>-<attempt>`.
For a Rust repository calling the shared workflow, the exact nested job name is
`candidate / candidate`; kn-dev's direct manual run is `candidate`.

Candidate publishers can use `.github/actions/verify-candidate-source`, pinned to a reviewed
kn-dev commit. It accepts repository/commit/runtime/workflow, defaults to the caller's token
(Actions-read and Contents-read required), and outputs a retained-proof file path only after
verification. It rejects callers outside a main push/manual dispatch. It neither checks out
nor builds the candidate; the publisher must subsequently verify its exact clean checkout
and publish using its own repository-scoped package credential. The main-only source diagnostic
uses the same action with the cross-repository gate reader.

`.github/actions/publish-candidate` is the common publisher mechanism. Pin both actions to a
reviewed commit that includes the verifier's `python` output, and pass its `proof` and `python`
outputs in the same job. After checking the exact clean source and tracked context lock, it
builds Linux/amd64, exports the Dockerfile's `candidate-metadata` target and compares all Git
SourceIDs to the source lock before pushing. It publishes only a unique full-SHA-prefixed
candidate transport tag, then verifies the pushed digest's complete OCI/config label chain.
Retain its evidence directory with the caller's artifact uploader. The caller must use a
trusted main/manual workflow with `packages: write` on its own repository and read-only
dependency deploy keys. Docker credentials live in an ephemeral private directory; cleanup
removes only this action's image references and SSH agent. Hosted source publishers and
strict candidate preparation are recorded in candidates/evidence/implemented-platform-cohort;
they do not establish a deployed milestone or full Phase2 gate pass.

The publisher's `runtime` defaults to `rust`; TypeScript callers select `typescript` or
`typescript-browser` and must supply the matching exact-checkout CI proof. The web path checks
tracked regular package/lock inputs and every Git package/subdirectory resolution before the
normal Docker build, retains the selected frozen pnpm lock as `metadata/pnpm-lock.yaml`, and
rechecks source cleanliness before publication. Rust keeps its actual Cargo metadata export.
Both paths use the same source/revision/platform checks, unique candidate tags, credential
isolation and post-push OCI proof. Existing workflow callers pinned to older Rust-only action
commits are unchanged; advance the shared workflow pin/runtime input before enabling web calls.

`source-candidate.yml` supplies a main-only manual image publisher for `kn` and a reusable
workflow for service repositories. `runtime` defaults to Rust; web callers explicitly select
TypeScript (or TypeScript plus Browser CI). Callers pin the reusable workflow to a reviewed commit,
pass exact source SHA/image name/context/CI workflow, and explicitly supply only their existing
read-only dependency key pack. The repository's own token needs Contents-read, Actions-read
and Packages-write. Publication creates a unique candidate transport tag plus a 30-day private
evidence artifact; it creates no release alias or Git tag. Run it only after exact source main
runtime CI is green. A successful hosted publication and artifact-reader/OCI verification are
still required; merely adding this workflow does not complete the candidate gate.

`scripts/candidate_metadata.py --checkout <clean-source> --commit <full-sha>` runs actual
`cargo metadata --locked --all-features` and checks every first-party Git SourceID against
the workspace lock. Use `--manifest kn/Cargo.toml` for the all-in-one workspace. It refuses
dirty/wrong-commit checkouts, missing/untracked locks, escaped manifests and source mutation;
proof records the lock and metadata hashes. Run only on trusted sources, since Cargo can
select external tooling. This helper is not yet wired into candidate construction and does
not replace main ancestry, source CI, image provenance or the full gate.

Source-candidate graph foundation (spec p2/39): `distribution.discover(...,
source_candidate=True)` uses `scripts/candidate_sources.py` to discover full-commit library
refs recursively and compare Cargo manifests/locks by repository URL, ref kind/ref and locked
commit. `metadata_problems` compares all Git sources from a locked all-features Cargo metadata
result with that consumer's lock, without a crate-name allowlist. The pnpm checker compares
workspace importer refs, package Git resolutions/subdirectories and nested peer/snapshot refs
against declared full-commit sources. Its regressions run alongside the released-distribution
tests. This foundation does not enable a candidate CLI, prove image provenance or pass the
Phase 2 gate; publisher, phase/list/report and complete candidate checks still need integration. The
default released path remains tag-only.

`distribution.yaml` is one releasable platform (spec p1/12, ROADMAP → Repos): every service by
tag, commit and image digest (`kn` by commit: kn-dev's `kn/` at a `main` commit with a
`ghcr.io/kelta-io/kn:<commit>` image), the kelta-io libraries they build with (discovered, never
listed by hand), the stacks' third-party images, and the gate's Playwright image (`gate:
{playwright}`: the suites are the kn-dev commit's own `acceptance/`, nothing to pin). Schema: `schemas/distribution.schema.json`. Only the tool writes it:

- `python3 scripts/distribution.py pin` (Python 3.12, PyYAML, jsonschema). Service tags come from
  `kn/Cargo.toml` at the `kn` commit, the shell's from `compose.yaml`'s build context;
  `--set kn-core=v0.19.4` or `--set kn=<commit>` override one. `--phase <n>` (spec p3/16 C5)
  writes `phase: n` and `name: phase-<n>` and takes the services and infrastructure from phase
  n's compose files (a phase 3 pin adds kn-notify, the clock provider as `postgres`, Mailpit and
  the stand-in, each by digest); without it the file keeps its phase. From phase 2 the file's
  `gate.nodeSdk` names kn-sdk-web's private Node candidate artifact for the pinned kn-sdk-web
  commit (`--node-artifact <run-id>:<artifact-id>`, from its `node-candidate.yml` run; a re-pin
  keeps it while that commit is unchanged), which the gate host verifies and the installed-package
  probe runs, as a candidate's `candidate.nodeSdk`; `check` refuses a file without it. The
  artifact expires after 30 days. It
  peels each tag (`<tag>^{}`: the repos mix annotated and lightweight tags), reads a dependency
  named by a full commit as the one tag that peels to it (kn-shell names kn-sdk-web by a
  release's commit; no tag or two tags fail), resolves each
  `<image>:<commit>` on GHCR, takes `kn` as the newest `main` commit that has an image, and fails
  when two manifests pin different tags of one library or a service links another tag of a
  service (kn-identity links kn-core). A pin is a kn-dev PR.
- `python3 scripts/distribution.py check` fails on any drift: schema, a tag's commit, an image's
  digest, `kn/Cargo.toml` or `kn/Cargo.lock` at the `kn` commit, library tags, the compose files'
  infrastructure images or image variables, a `@playwright/test` in `acceptance/*/` other than
  `gate.playwright`'s version, a component catalog skew (the pinned kn-shell's
  `catalog/components.json` must equal, byte for byte, the pinned kn-core's
  `metadata/system/records/components.json`; spec p2/09), a setup copy skew (the pinned kn-shell's
  `mfe/setup/messages/en.json` must equal, byte for byte, the pinned kn-core's
  `metadata/ui-messages.en.json`, the seed of `ui-messages`; spec p2/41). The `distribution` workflow runs the tool's tests and `check` on
  every PR that touches the file, `kn/Cargo.*`, a compose file, an `acceptance/*/` manifest or
  the tool.
- `eval "$(python3 scripts/distribution.py env)"` exports `KN_IMAGE`, `KN_CORE_IMAGE`,
  `KN_IDENTITY_IMAGE`, `KN_EDGE_IMAGE`, `KN_SHELL_IMAGE` (`<NAME>_IMAGE`, one per service); the
  split and gate stacks read platform images only from these. `distribution.py get <dotted.key>`
  prints one value (`get gate.playwright`).
- Registry access: `GHCR_TOKEN` or `GITHUB_TOKEN`, else `gh auth token`. The packages are
  private; kn-dev's workflows have Read access to each (CI uses `packages: read`). A token without
  `read:packages` gets a 403, and the tool then reads the digest from the log of the Image job
  that pushed `:<commit>` (`gh api`) and says so.
- CI's git access: `KN_DEPLOY_KEYS` (kn-sdk-rust, kn-core, kn-identity, kn-edge) plus
  `KN_GATE_DEPLOY_KEYS` (kn-shell, kn-sdk-web), one read-only deploy key per repo.
  A new private repo in the platform needs its key in one of them.
- After a release: bump `kn/Cargo.toml` (pin-only PR), let `kn.yml` publish `kn:<commit>` from
  `main`, then `pin` in a new PR.

## Acceptance suites (`acceptance/`)

The black-box tests of Kelta Next (spec `specs/ops/acceptance-in-kn-dev.md`): one folder per
suite (`api`, `authz`, `automation`, `config`, `edge`, `identity`, `metadata-contract`, `modules`, `platform`, `ui`,
`ui-runtime`), each its own
Playwright package (`package.json`, lockfile, `playwright.config.ts`, `README.md` with the env it
reads and its `## Inventory rows` table), plus `gate/` (the gate list, fixtures, verdict and
runner image; its `README.md` is the gate's manual). Every case runs on Kelta Next only; there is
no `@contract` tag and no reference stack (Guiding rule 1). A case of a later phase's slice
declares it with `forSlice('p2/05')` from its suite's `support/slices.ts`.

- A slice's black-box tests land in the slice's PR (or one right before it), with the suite
  README's inventory table and the gate list's `cases:` count: `node acceptance/gate/verdict.mjs
  counts` (with each gate suite `npm ci`-installed) prints the right numbers from `playwright test
  --list`. Rebase before you push: a parallel PR may have changed a count.
- `python3 inventory/gen/extract_acceptance.py --sync-features` reads the README tables into
  `inventory/sources/acceptance-tests.json` (ids `kn-dev:acceptance/<suite>/<test>`) and adds them
  to the rows' `tests`. kn-acceptance's retired reference suites are frozen in
  `inventory/sources/reference-tests.json` (`kn-acc:` ids).
- The `acceptance` workflow runs the gate tooling's tests, `verdict.mjs validate`, `verdict.mjs
  counts` (every Playwright entry's `cases:` in the gate list equals `playwright test --list` with
  `KN_PHASE=1`, `KN_SLICES` unset and the entry's grep) and `tsc --noEmit` in every suite on each
  change under `acceptance/`. Its `acceptance / Quality Gate` runs on every pull request (it passes
  when nothing under `acceptance/` changed) and is a required check beside `ci / Quality Gate`, so
  a drifted count cannot merge. The suites themselves run against a stack: locally on the test
  stack (above), or in the gate.

## Cross-repo discipline

### Unreleased source candidates (p2/39)

Use `distribution.py --file candidates/phase-2.yaml candidate`, with explicit `--set
NAME=<full-source-sha>` and `--artifact NAME=<run-id>:<artifact-id>` for **every** platform
image variable in the current stacks, plus `--node-artifact <run-id>:<artifact-id>`. No HEAD,
release-image or newest-image fallback supplies a missing source. Candidate construction
checks the full graph/evidence before atomically replacing the separate file. `pin` remains
released-only; do not replace `distribution.yaml` with a candidate. `check` dispatches by the
explicit `mode: source-candidate`; `env` emits only digest image refs for either mode.

Candidate checks require a Git/Cargo environment compatible with the selected sources
(current platform: Rust 1.99.1), because each workspace/library's actual locked all-features
metadata is inspected from a fresh clean exact-source checkout. Main ancestry, runtime CI,
publisher artifact attempt/checkout, OCI source/revision/digests, recursive Rust/npm source
identities, component catalogs, stack/browser pins and the private installed Node archive all
must agree. `KN_GATE_GH_TOKEN` supplies private repository Actions/Contents reads; registry
reads separately use `GHCR_TOKEN` or `GITHUB_TOKEN` with package-read access. An ordinary local
gh token without package scope cannot prove registry provenance; no log fallback is allowed.

The schema/checker unit fixtures do not prove the complete platform graph works. Hosted Node
candidate run 41590352134 passed; Edge image publication 41594122455 passed its authenticated
OCI/Cargo verification. Remaining image producers (including shell), unified source pins,
candidate workflow integration and both fresh topology pairs are still required. No Phase 2
completion, release or deployment is established by these producer checks.

Protocol change → `kn-protocol` release → SDK release → consumers bump via Renovate. The
full-stack run always uses the pinned `distribution.yaml` in `kn-dev` (above).

## Candidate build metadata (p2/39)

The authenticated Docker build captures actual locked all-features Cargo metadata before
compiling. The `candidate-metadata` scratch target exports only `cargo-metadata.json` via
`--output type=local,dest=<private-evidence-dir>`; it is excluded from the final runtime image.
Candidate tooling must compare all Git SourceIDs to the exact source Cargo.lock, alongside
main ancestry, exact-source CI and OCI provenance. This export alone is not a gate verdict.
Phase 2's full gate passed on 2026-11-11; the coordinated Phase 2 release follows (spec p2/39 R19).

Phase-selected compose discovery uses each file's top-level `x-kn-phase` minimum (positive
integer; absent means1). Invalid markers fail closed. Historical released distributions
default to phase1; source candidates default to phase2 and newly constructed candidates
record `phase: 2`. Optional explicit distribution `phase` selects its cumulative service
and infrastructure set. A Phase2 overlay's image variable/literal infrastructure must be
pinned in that candidate; filtering overlays never permits an unpinned Phase2 service.
This discovery foundation does not supply the complete Phase2 gate list or acceptance.

`distribution.py --file <file> get phase` reports this effective phase; `stack-files <topology>
--phase n` refuses a different distribution phase and prints the ordered gate stack. Phase2
requires `compose.p2.yaml`, split additionally `compose.split.p2.yaml`, and finally
`compose.p2.gate.yaml`, each explicitly marked phase2. Missing overlays never fall back to
Phase1. Gate preflight/prepare/run/report bind the distribution and list phase. Every pinned
platform image variable is forwarded to the runner dynamically; overlay files are copied
with the existing project-scoped stack files. This does not add a complete Phase2 list.

The source-candidate reusable workflow also accepts an optional dedicated read-only
`KN_NOTIFY_DEPLOY_KEY`. When supplied it appends a `kn-notify` entry to the existing opaque
deploy-key pack for the all-in-one dependency; absent secrets add no empty key entry. This
does not replace or rotate `KN_DEPLOY_KEYS`, distribute the key to other repositories, or
create credentials. Key/secret provisioning is a separate explicit access decision.

Gate image export/pull/container discovery must propagate producer failures before using
any output. The runner parses only closed immutable image assignments without eval and
forwards every pinned variable. Partial or failed container enumeration/inspection cannot
write a provenance receipt. `test_gate_producers.py` executes the actual functions with
failing/partial producers and inherited-pin canaries. Phase2 runners also receive KN_PHASE
and the disposable MAILPIT_URL; selected mail cases must never rely on missing-fixture skips.

## Formula WASM source proof (p2/16, p2/39)

`scripts/candidate_formula.py` verifies a successful exact-source Core main-push Formula
WASM job, its current attempt and actual checkout, plus the source's native main CI. It
requires artifact creation inside that job attempt, strict bounded ZIP membership, the
pinned toolchain/engine/tzdb, code hashes and all365 frozen conformance vectors. It then
reads the six generated assets/proofs from regular Git blobs at a clean exact kn-sdk-web
commit and compares every byte. Disk overrides, PR producer runs, old-attempt artifacts,
partial corpora or hash-only SDK claims cannot substitute for the producer evidence.

Run with `--core-commit FULL_SHA --run RUN_ID --artifact ARTIFACT_ID --sdk-checkout PATH
--sdk-commit FULL_SHA`. The checker reads private Core Actions with KN_GATE_GH_TOKEN (Dev
only), GITHUB_TOKEN when appropriately scoped, or the existing local gh credential; it
never copies credentials to SDK-Web. SDK CI separately runs the shipped-WASM vectors and
installed Node/browser checks. Require both before merging the facade, then include that
exact SDK source in candidate integration. No npm publication or Git version tag is needed.
## Phase 2 Notify integration

`kn` also composes `kn_notify::service`, declared module variables, private schema migrations,
`provision-notify-stream` after Identity's migration step and the Notify outbox relay. The
`outbox dead` operator includes `notify.outbox_dead`. Every SDK dependency across the combined
Cargo graph must retain one exact source reference. Never publish a candidate from mixed SDK
or Core sources.

Notify's public and internal routes join the shared loopback listener in `kn`; the edge receives
that loopback as `Upstreams.notify`. Explicit `KN_NOTIFY_URL`, `KN_NOTIFY_INTERNAL_URL` and
`KN_NOTIFY_INTERNAL_PORT` are refused by the combined serve command. Core's module job port (spec
p3/04 C15) calls Notify's `POST /internal/jobs/runs` on that same loopback, so
`notify.email-log.retention` runs in `kn` with nothing to set
(`kn/tests/notify.rs › core_runs_notify_jobs_through_the_loopback_listener`); a split kn-core
reaches it at `KN_NOTIFY_INTERNAL_URL`. The flow engine's module tool port (spec p3/10 C2) calls
Notify's `POST /internal/flow-tools/calls` at the same address, so a flow's `notify.email` step
runs in `kn` with nothing to set
(`kn/tests/notify.rs › a_flow_email_step_reaches_the_smtp_sink_through_the_loopback_listener`).
Split Notify has a distinct
internal listener on 8081 and trusts the edge's assertion key plus the shared internal token.

Released Phase 1 compose files retain their original images and service set. Phase 2 adds
`compose.p2.yaml` (Mailpit, both topologies), `compose.split.p2.yaml` (Notify and its migration,
plus the Edge URL) and `compose.p2.gate.yaml` (no Mailpit host port). Every overlay declares
`x-kn-phase: 2`; source-candidate discovery and gate selection must include all applicable
overlays. Dev Mailpit binds only `127.0.0.1:${KN_DEV_MAILPIT_PORT:-8025}`; neither gate topology
publishes it. `KN_PHASE=2` makes stack-origin/fixtures configure the disposable Mailpit SMTP
sink with an `example.com` sender. The Phase 1 default never writes Notify settings.

`compose.p2.yaml` also replaces `postgres` with the clock provider image (`clock-provider/`, spec
p2/18) and adds the one-shot `kn-rate-admission`, which runs `kn rate-admission install` after
`kn-bootstrap`, so finite budgets answer on both topologies. A later-phase overlay's literal image
overrides the base file's in `distribution.py`. A candidate must pin the provider image as its
`postgres` infrastructure. The dev stack stays stock PostgreSQL, where a finite budget answers `503`.

The new Dev build credential is additive `KN_NOTIFY_DEPLOY_KEY`, appended in memory to the
existing opaque deploy-key pack. Preserve existing keys/secrets and never log their values.
Producer green checks and trusted main source evidence precede final pins. Mailpit acceptance
passed in both topologies with the full Phase 2 gate on 2026-11-11 (run 42879191033); the
coordinated Phase 2 tags and releases follow that gate (spec p2/39 R19), and a released
distribution with other digests needs its own validation.

### Field security (P2/24)

kn-core enforces field grants from the tenant's Cedar bundle on every read and write path (specs
`p2/24-*`). `acceptance/authz/tests/field-security.spec.ts` holds A1–A26 and the native fixtures
N1–N20 are in kn-core. `Actor::Platform` takes a `PlatformWriter`, so a repo moving its kn-core pin
past this slice uses a named writer: kn-identity's bootstrap uses `PlatformWriter::BOOTSTRAP`.

### Field protection (P2/21)

kn-core seals `encrypted` fields with the ring `FieldKeys`, read from `KELTA_ENCRYPTION_KEY` and
the optional `KELTA_ENCRYPTION_KEY_PREVIOUS` (runbook kn-core `docs/runbooks/field-keys.md`). A
repo moving its kn-core pin past this slice passes the ring to `kn_core::service`. `kn` builds it
in `config_from`, so a bad previous key exits `78`, and embeds `ProtectionCommand` as
`kn protection key-id|status|rewrap|clear`, through `kn_core::protection::protection_with`
(`kn::tests::protection_commands_are_declared`).

### Record history (P2/30)

kn-core writes a `data_record_version` row per write of a tracked collection, keyed by field identity,
and reads it through the record's authorization: gate, scoped record lookup, page, projection. A guest
is refused on every history route. Timeline sources are `activity-sources` rows, and a module adds one
through its package (kn-notify's email row). `kn.record-detail` holds the History tab and the timeline
as built-in parts; `BlocksNavigation.query` feeds them.

### View-runtime contracts (P2/29)

`acceptance/ui-runtime/` holds the view admission, validation and browser cases. The slice is
implemented in kn-core, kn-sdk-web and kn-shell. CI only typechecks and lists these cases; they
passed on local all-in-one and split stacks, and no gate run is implied. They are not in the closed implemented-platform cohort or its
frozen identity. `specs/p2/29-view-runtime.md` §8 records the build's departures from the
annex and what the proof does not yet cover.
