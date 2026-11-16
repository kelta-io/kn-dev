# CI templates

Part of the kn-dev agent guide ([`CLAUDE.md`](../../CLAUDE.md)). If this file and the code disagree,
trust the code and fix this file in the same PR.

## CI

Every Rust repo calls the org template [`.github/workflows/rust-ci.yml`](../../.github/workflows/rust-ci.yml)
(spec p1/01). Every kelta-io job, Java and Rust alike, runs on one of three shared homelab ARC
sizes named in `runs-on`: `kelta-small`, `kelta-medium`, `kelta-large` (homelab-argo
`arc/README.md` → kelta-io sizes). rust-ci's `Rust` job defaults to `kelta-large`, `Image` to
`kelta-medium`, `Changes` and `Quality Gate` to `kelta-small`:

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
  `only` for a nightly caller, below), `fast-profile` (the fast pass, below), `postgres` (database tests, below), `nats` (tests that
  need NATS with JetStream, below), `sql-guard-allow` (the one crate directory that may hold raw
  SQL and the tenant binding: `crates/kn-db` in kn-sdk-rust, empty everywhere else), `image`,
  `image-name`, `image-push` and `image-context` (the service image, below), `tag-tests` (tag runs, below),
  `runner`, `rust-runner`, `image-runner` (size labels, defaults above).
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
- **Fast pass:** with `fast-profile: <name>`, the `Fast tests` step runs that nextest profile of
  the workspace's `.config/nextest.toml` after Clippy and before the services start
  (`--no-tests=fail`, the profile's `default-filter` and `fail-fast = true`). It holds the static
  checks of generated files, snapshots and source scans, so a stale one fails about ten minutes
  in instead of after the full suite; the Tests step runs them again. It is skipped when
  `run-ignored` is not `default`. The same profile is the repo's pre-push check (below).
- **Before every push** of a Rust repo with a fast profile, run its `scripts/precheck.sh`
  (fmt, the two wiring greps, clippy, the fast profile; a few minutes, no Docker) until green, and
  the tests of the crates you changed. A failed CI run costs about 30 minutes; the precheck's
  failures say which command regenerates the file (`KN_UPDATE_DOCS=1 …`, `cargo insta review`,
  or the owner list to extend).
- **Image cache integrity:** `kn/Dockerfile` locks the shared target cache for its entire
  build-and-copy RUN and refreshes build-context inputs before Cargo (excluding the target
  cache). This prevents cross-branch timestamps or concurrent cache writes from selecting a
  stale local binary. Candidate source labels rely on this build integrity (p2/39).
- **`image: true`** (spec p1/12, D4): the `Image` job builds the `Dockerfile` in
  `working-directory` (build context `image-context`, default `.`; a workspace crate whose image
  needs the workspace passes `../..`, spec p4/10 C2) on every run that changes the Rust paths, and pushes it to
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

Every TypeScript repo (kn-sdk-web, kn-shell) calls [`.github/workflows/ts-ci.yml`](../../.github/workflows/ts-ci.yml)
(spec p1/11 Q15) the same way, `uses: kelta-io/kn-dev/.github/workflows/ts-ci.yml@main` with
`secrets: inherit`, and has the same one required check, `ci / Quality Gate`:

- **The repo has** (in `working-directory`): `.node-version` (Node 24), `package.json` with
  `packageManager` (pnpm 10: corepack enables it in the TypeScript job; the Browser job installs it with npm, since the Playwright image has no corepack) and the root scripts `typecheck`, `test`
  (`vitest run --coverage`), `build`, and `test:browser` with `browser: true`; `pnpm-lock.yaml`;
  `biome.json`.
- **Inputs:** `working-directory` (pnpm workspace root, default `.`), `paths` (regex of changed
  paths that run the jobs), `runner` (`Changes`, `Quality Gate`; default `kelta-small`),
  `typescript-runner`, `browser-runner`, `image-runner` (default `kelta-medium`), `browser` (run `test:browser` in `browser-image`, the pinned Playwright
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

## Module conformance (`module-conformance.yml`)

Every module repository's CI calls [`.github/workflows/module-conformance.yml`](../../.github/workflows/module-conformance.yml)
(spec p4/10 C32) with its module image, `fixtures` (its `kn-conformance.json`, C29) and
`kit-version` (a `ghcr.io/kelta-io/kn-conformance` tag, kn-sdk-rust's version):

- **The run:** the module and the kit (`kn-conformance run`, kn-sdk-rust) on one Docker network on
  the node, as `postgres: true` does. The kit plays the platform: it serves the issuer's JWKS and a
  recording API at `http://kit:9000` and signs each call with its own ephemeral key. The module
  is told the issuer `http://kit:9000/api/modules` and the base URL
  `https://module.conformance.test`, which the kit's calls name; the calls reach it at
  `http://module:<module-port>`.
- **Inputs:** `image` (a pullable reference or a tag an earlier step loaded), `module-env` (extra
  `KEY=VALUE` lines with the plain placeholders `{issuer}` and `{base-url}`, never `${{ }}`;
  a kn-module module needs none: `KN_MODULE_ISSUER`, `KN_MODULE_BASE_URL` or
  `KN_MODULE_NATIVE_ID`, `KN_MODULE_LISTEN` and `KN_MODULE_PROBE_LISTEN` are always set),
  `module-port` (8080), `fixtures`, `native` (a native module's id: no token, the kit's internal
  JWKS behind a generated internal token), `manifest` (default the module's own well-known URL),
  `kit-version`, `args` (extra kit arguments, e.g. `--skip version.ui`).
- **Verdict:** the report (`conformance-report.v1`) is uploaded as
  `kn-conformance-report-<run id>-<attempt>`; exit `1` (a check failed or erred) or `2` (usage)
  fails the job. Every step has a timeout; the containers end after 1 h even if the job dies.
- kn-sdk-rust runs the kit against its stub module in-process in its own tests, not through this
  workflow. `ci-template-selftest.yml` lints it and runs it against the stub image.
