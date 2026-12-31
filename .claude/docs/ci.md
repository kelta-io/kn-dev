# CI

Part of the kn-dev agent guide ([`CLAUDE.md`](../../CLAUDE.md)). If this file and the code disagree,
trust the code and fix this file in the same PR.

Every kelta-io job, Java and Rust alike, runs on one of three shared homelab ARC sizes named in
`runs-on`: `kelta-small`, `kelta-medium`, `kelta-large` (homelab-argo `arc/README.md` → kelta-io
sizes). The one exception is Apple's: Xcode needs macOS, so the `Apple` job runs on kn-dev's own
Mac (`kelta-macos`, below), `kn for macOS` on that Mac's second runner (`kelta-macos-release`, Main
binaries below) and `apple-release.yml` on GitHub's hosted `xcode-27` image. Every job
and run step has a `timeout-minutes`.

## The monorepo's CI (`ci.yml`)

[`.github/workflows/ci.yml`](../../.github/workflows/ci.yml) (spec ops/monorepo D7) runs on every
pull request, every push to `main`, `merge_group` and `workflow_dispatch`.

- **One required check: `Quality Gate`.** It `needs` every other job. A skipped job passes it; a
  failed or cancelled job fails it.
- **`Changes`** runs `scripts/affected.py` (unit tests: `scripts/test_affected.py`) on the diff
  from the merge base: a PR's base, or on a push the previous main commit. A dispatch has no base,
  so everything runs. `Cargo.lock` is the one root input read by content: it affects only the
  crates whose locked packages (name, version, source, checksum, dependencies, transitively)
  differ between the merge base and head, plus their dependents; when either lock cannot be read,
  or no crate moved, everything runs. `monorepo/affects.toml` maps every path outside a package:
  `[everything]` (the root build inputs, `ci.yml`, `.github/actions/**`), `[scoped.<job>]` (a job
  that reads only some of them: `Apple` runs on the toolchain, `.cargo/` and the `pass-marker`
  action, and on `ci.yml` and `Cargo.toml` only when its part of them changed (`reads-part`: its own
  job block and the workflow's `env`; not the member list, the dev and test profiles, or a
  dependency the UI core does not name); any change that reaches `kn-ui-core-ffi`, a moved lock
  included, runs it; `migration acceptance`, ~30 minutes, runs on none of them, nor on a crate change: only the
  migration's own files in its `[[path]]` rule select it, and the nightly runs it every night),
  `[nothing]` (prose, specs, `.claude/`), `[[path]]` rules to packages, jobs or images; an
  unmatched file in an area runs that whole area. `kn-core/modules/**` (the link to kn-protocol's
  `modules/`) runs only the crates that read it: `core-modules`, `core-settings`, `core-vault`,
  `kn-core` (a test fails if another kn-core crate starts to).
  A symlinked kn-protocol file counts as a change at each link (`monorepo/symlinks.txt`). If the
  script fails, everything runs. Locally: `python3 scripts/affected.py --base origin/main` (or
  `--paths <file>…`) prints the same JSON.
- **`Guards`** always runs: no self-registration, tenant SQL only in `kn-sdk-rust/crates/kn-db`,
  no vendor script, `SOURCE` file, `git+ssh` dependency or SSH mount (T6), the vendored JS engine
  equals the SDK's build, the symlink rule (`scripts/symlinks.py --check`), CODEOWNERS generated
  from `.github/security-paths.yaml` with no GitHub error, actionlint, the timeout rule, the Apple hygiene check
  (`scripts/apple_hygiene.py`: kn-apple's pinned Xcode and deployment targets, no signing
  material, profile or committed framework, and the source rules of spec p8/02 R63) and the
  tooling unit tests.
- **Rust.** `Rust lint` (fmt, clippy `-D warnings` on the affected packages, `cargo deny` on a
  manifest or lock change); `Rust build` (one build of every package a shard
  tests, then one `cargo nextest archive -E` per group from it); `Rust doc tests`; `Rust tests (<shard>)`, one per affected group of `affects.toml`
  (`sdk`, `core` in 6 partitions, `identity`, `edge`, `notify`, `ui-core`, `kn` in 2), each running its own
  filter from its group's archive with the group's `postgres` / `nats` services. kn-core's shard 1 runs
  the `fast` nextest profile first. A shard unpacks its archive once (`Unpack the test archive`) and
  every nextest run in it takes `$NEXTEST_REUSE`: a second `--archive-file` run unpacks it again,
  for minutes when all shards do it at once. All on `kelta-large`, except the shards whose group
  sets `runner = "kelta-medium"` (every group but `core` and `kn`), with `sccache` on the homelab's S3 store
  (`.github/actions/rust-setup`; release images never use it).
  sccache keys a crate on its source files' contents, not their names: a migration renamed
  with its text unchanged (`sqlx::migrate!` reads the version from the name) reuses the old
  artifact and its old version. Change the file's text in the same commit.
- **SDK.** When a `kn-sdk-rust/` package is affected: `SDK semver` (`cargo semver-checks` against
  the last `sdk-rust/v*` tag) and `SDK mirror` (`sdk-mirror-check.yml`: both mirror trees export
  and pass their tests standalone).
- **TypeScript.** `TypeScript` (`pnpm install --frozen-lockfile`, `biome ci`, `typecheck`, `test`,
  `build` on the affected `--filter`s, the route-literal check, `pnpm audit` on a lock change);
  `Browser` (`test:browser` in the Playwright image); `protocol` (`pnpm --filter kn-protocol run
  check`, which includes the agent parity guard of spec p8/04: the lint's rule `agent` and
  `agent-surface.mjs --check`; a change under `kn-core/metadata/system/` runs it too, and
  core-model's tests check each system collection's `agent`; and the tree guard of kn-dev spec
  p9/04: the lint's rule `tree` (every operation's `x-kn-tree`, `generated/tree-operations.json`)
  and `tree-parity.mjs --check` (each non-`public` entry on a verified registry route,
  `reports/tree-parity.md`); a change to `tree-operations.json` also runs kn-routes, kn-edge-core
  and core-authz, which embed it; then `scripts/ui_portability.py` and its tests: spec ops/ui-portability R1–R3, R14, R15,
  the catalog's `surface`/`renderers` against each renderer's manifest, equal sets, and no
  `className`/`style`/`html` prop on a runtime descriptor; `affects.toml` runs it when a
  descriptor, the catalog, a renderer manifest or the script changes); `CLI binaries`; `Formula WASM`.
- **UI core WASM** (spec p2/46 R2, R4, R55, R56), when `kn-ui-core-wasm` or `@kn/ui-core` is
  affected, or a path `affects.toml` maps to the job (`kn-ui-core/**`, the render fixtures, the
  view corpus, the date-range presets, the deps guard): `scripts/ui_core_deps.py` (the core's
  `cargo tree` names no runtime, socket, TLS, randomness or uuid crate; it needs cargo, so it runs
  here, its unit tests in Guards), `kn-ui-core/scripts/build-wasm.sh`, then
  `kn-ui-core/scripts/ui-core-wasm-proof.mjs` (every render fixture on the built files, the size
  budget: 4 MiB raw, 1.2 MiB brotli, 40 KiB glue), and a byte comparison with the committed
  `kn-sdk-web/packages/ui-core/wasm/` (`manifest.json` but its `sourceCommit`). The artifact
  `ui-core-wasm-<sha>` holds the files to commit, and the job's outputs `built` and `stale` (set
  even when it fails) tell `MCP view app` to build from it. A kn-ui-core change also runs `Apple`.
  `kn-ui-core/scripts/write-built.sh` writes the same bytes on a Mac (Before every push, below).
- **MCP view app** (kn-dev spec p8/08 R7, R21), when `@kn/mcp-view` is affected (so also
  `@kn/blocks` and `@kn/ui-core`, the committed WASM included, through the pnpm graph), when `UI
  core WASM` runs (the view app inlines the WASM), or a path `affects.toml` maps to the job
  (`kn-sdk-web/packages/mcp-view/built/**`, `kn-protocol/ui/mcp-view/**`,
  `kn-protocol/schemas/mcp/**`, which also run `kn-mcp` and `kn`). It `needs: ui-core-wasm` and
  runs after it, or right away when that job is skipped; when that job's build differs from the
  committed WASM it downloads `ui-core-wasm-<sha>` over `kn-sdk-web/packages/ui-core/wasm/` first,
  so one run yields both artifacts (and it is skipped if that job failed before its proof passed).
  `pnpm --filter @kn/mcp-view run check` rebuilds `view.html`, `catalog.json` and `manifest.json` in
  memory, with kn-mcp's `core-catalog.json` and `core-requests.json` (kn-dev spec p8/37 C7, R17),
  fails over R7's budget (5 MiB raw, 2 MiB brotli at quality 11) and fails unless they
  equal the committed `built/` and `kn-protocol/ui/mcp-view/` (`manifest.json` but its
  `sourceCommit`). The DEFLATE inside `view.html` is fflate's, pure JS, so a build on any host has
  these bytes (`node:zlib`'s differ between macOS and Linux). The artifact `mcp-view-<sha>` holds
  the files to commit. Then it builds the
  context of `kn-mcp/Dockerfile` and `kn/Dockerfile` through each one's dockerignore and fails if
  the view app, its catalog or the result schema is missing from it.
- **Apple** (spec p8/02 R61): on kn-dev's self-hosted Mac, label `kelta-macos` (a repo runner, not
  an org one, so only kn-dev sends it jobs), in `kn-apple/`. The Mac holds:
  - Xcode at `/Applications/Xcode_<.xcode-version>.app` (license accepted, first launch run) and
    its iOS and watchOS simulator runtimes;
  - `rustup` (the script adds the pinned toolchain, the Apple targets and the watch nightly);
  - a sudoers rule `/etc/sudoers.d/github-runner` that allows only `/usr/bin/xcode-select` and
    `/usr/bin/automationmodetool` without a password;
  - developer mode on and the runner's user in `_developer` (`sudo DevToolsSecurity -enable`,
    `sudo dseditgroup -o edit -a <user> -t user _developer`): without them `xcodebuild` asks for
    an administrator before it drives the app, and the macOS UI tests wait out their 15 minutes;
  - the runner (`~/actions-runner`) as a LaunchAgent in a logged-in session, never asleep or
    locked: UI tests need the window server and an unlocked screen (`sudo pmset -a sleep 0
    displaysleep 0 disksleep 0`, `defaults -currentHost write com.apple.screensaver idleTime -int
    0`, Lock Screen's password after screen saver or display off set to Never). With FileVault on
    there is no automatic login, so after a reboot someone logs in (or reboots with
    `sudo fdesetup authrestart`).
  - The first UI-test run on a new Mac may still ask once to let the test runner control the
    computer: rerun the job while someone watches the screen (Screen Sharing) and allows it.

  Cargo's `target/` is a link to `~/.cache/kn-dev-apple-target`, so the Apple slices build
  incrementally across runs. The runner's temp directory also outlives a job, and `xcodebuild`
  refuses an existing `-resultBundlePath`, so each test step deletes its `.xcresult` first: a
  cancelled job's half-written bundle failed every later job's iOS step. A new Xcode is installed there by hand, under the name the pin
  expects, before `.xcode-version` moves. It selects
  the Xcode in `.xcode-version`, builds `KnUiCore.xcframework` and its Swift bindings
  (`scripts/build-core.sh`, every slice: iOS, macOS and the watch's, its tier-3 `arm64_32` slice on
  the nightly `kn-apple/rust-watch-nightly` pins, spec p8/02 W4), runs `swift test`, checks the
  committed renderer manifests (`swift run kn-apple-manifest --check`, and `--renderer watch` for
  `renderer-watch.json`), builds the app unsigned for macOS, iOS and the iOS Simulator (the iOS
  builds embed the watch app) and the watch companion `KeltaWatch` for watchOS and its simulator
  (`KN_BUNDLE_ID=test.kn-apple.unsigned`, `CODE_SIGNING_ALLOWED=NO`), builds macOS and the watch in
  Release and fails when either binary carries a `KeltaKitTesting` symbol or string (spec p8/03
  R41), enables automation mode and runs the UI tests on macOS, on the newest iPhone and iPad
  simulators and on a new, unpaired Apple Watch simulator of the newest watchOS (a paired watch
  uninstalls the side-loaded watch app mid-run), and KeltaKitTests on the iPhone. `affects.toml` runs it on `kn-apple/**`, the hygiene scripts,
  `kn-protocol/ui/**`, `kn-protocol/schemas/ui/**`, the portability rule's paths, and the two
  `compiled.json` catalogs the app bundles (kn-sdk-web's blocks and kn-shell's views).
  The Release build must also embed the Mac Notification Service Extension
  (`KeltaNotificationServiceMac.appex`) and name no `KN_UI_TEST_*` switch. A failed UI-test step
  uploads its result bundles (failures, screen recordings, the UI hierarchy) for 7 days:
  `apple-ui-macos-xcresult`, `apple-ui-ios-xcresult` (the iPhone, the iPad and KeltaKitTests) and
  `apple-ui-watch-xcresult`.
- **`apple-release.yml`** (spec p8/02 R58): dispatched on `main` with `version` (`YYYY.M.n`, the
  platform version, as `CFBundleShortVersionString`) and `dry-run`; the build number is the run
  number. In the `apple-release` environment it imports the signing `.p12` into a temporary
  keychain, writes the App Store Connect key, runs `kn-apple/scripts/archive.sh` (archives for iOS
  and macOS, automatic signing with the key, exported `.ipa` and `.pkg`) and, unless a dry run,
  uploads both to TestFlight with `altool`; a dry run keeps the exports as an artifact for 7 days.
  `nightly.yml` calls it with `unsigned: true`: the same archives, no secret, no signing.
- **Others:** `Wasm guests`, `Wasm renderer` (kn-core's document renderer: two builds, one committed digest, its clippy, tests and own `deny.toml`; both upload their build, `wasm-guests` and `renderer`, even when the digest step fails, so a moved digest's binary is CI's to commit), `GitHub stand-in`, `Clock provider`, `acceptance` (`acceptance.yml`),
  each when its paths change. `acceptance` also builds the gate runner image
  (`acceptance/gate/Dockerfile`, never pushed), so it runs on that image's inputs outside
  `acceptance/` too (`kn-identity/conformance/**` and the `scripts/` and `schemas/` files it copies).
  Its `counts` job installs every suite folder with a Playwright config when a list is
  `wholePhase` (`acceptance/gate/p9.yaml`, spec p9/14 C2: `counts` lists each folder for the
  phase's tag), and its `isolation claims` job (Python 3.12 by uv, as in `parity.yml`) lints the
  org-tree claims catalog against the suite's listing at `KN_PHASE=9`, `p9.yaml` and
  `tree-operations.json` (`inventory/gen/isolation.py lint`, R33). `parity.yml` also runs
  `isolation.py --check`: every committed isolation report regenerates from its own gate
  evidence (R36).
- **Images** (`push: main` and a dispatch on main; never on a PR): each image whose inputs are
  affected is built with the repo root as context, labelled
  `org.opencontainers.image.source`/`.revision` and pushed as `ghcr.io/kelta-io/<image>:<commit>`.
  `Images (Rust services)` compiles every affected service (`service = true` in `affects.toml`) in
  one Cargo run, `kn/Dockerfile`'s `build` target with `BINS`, and packages each with its own
  Dockerfile over those binaries; `Image (<image>)` builds each other image on its own. A new
  service goes in `affects.toml`, in `kn/Dockerfile`'s `-p` list and in `kn/tests/monorepo.rs`'s
  `IMAGE_BINARIES`.
  `Re-tag unchanged images` gives every image not built the new `:<commit>` from the previous main
  commit (`docker buildx imagetools create`), so every main commit has a complete set. Main runs
  are not serialized, so it first waits up to 70 minutes for the previous commit's tag (that run
  may still be building or re-tagging); only then is a missing tag an error. Only these jobs get
  `packages: write`. Before the build, `git repack -a -d` copies into the checkout's `.git` the
  objects it borrows from the runner node's git mirror (`GIT_ALTERNATE_OBJECT_DIRECTORIES`): the
  Docker build sees neither the variable nor the mirror, and kn-cli's image runs `git show HEAD`.
- **Main binaries** (`main-binaries.yml`, spec ops/monorepo D8): after a green `ci` run of a push to
  main, it replaces the rolling prereleases `kn/main` and `kn-cli/main`, each only when its product
  is affected since the commit its release notes name. It is not part of `ci.yml`, because
  `staging-deploy.yml` waits for the whole `ci` run. The Linux `kn` and every `kelta` are copied out
  of the commit's own images (`.github/actions/publish-main-binaries`); `kn for macOS` builds the
  darwin-arm64 `kn`. Only the publish jobs get `contents: write`. Download one with
  `curl -fsSL https://github.com/kelta-io/kn-dev/releases/download/kn/main/kn-darwin-arm64.tar.gz | tar -xz`.
  - **The runner `kelta-macos-release`** is kn-dev's second runner on the Mac Studio: a LaunchDaemon
    under its own non-admin user, with no GUI session, no sudo and no Homebrew on its `PATH`. It
    needs the Command Line Tools (`/Library/Developer/CommandLineTools`; the job sets
    `DEVELOPER_DIR`, since the Apple job's `xcode-select -s` is machine-wide) and, for that user,
    `rustup` in `~/.cargo/bin`.
  - **Trust.** Only main's commits build there, never on `kelta-macos`, which runs pull requests'
    code. Our workflow files enforce the label, not GitHub: any job that names it gets the runner,
    a pull request's edited workflow included. Never name it in another workflow.
  - Its Rust target directory is `~/.cache/kn-dev-release-target`; a build that finds it at 30 GiB or
    more empties it first. The build takes half the cores under `nice`, and `CARGO_INCREMENTAL=0`.
  - While the runner is offline, the build waits (GitHub fails it after 24 hours) and `kn/main` keeps
    its last build. `kn-cli/main`, `ci` and staging do not wait for it.
- **Pass markers** (spec D7.6): a Rust shard, `Rust lint`, `TypeScript`, `Browser` or `Apple` that
  passes uploads an artifact `ci-pass-<key>` (`.github/actions/pass-marker`, 30 days), where the
  key hashes the unit's inputs (`affected.py --markers`; for `Cargo.lock`, the packages it
  resolves for the unit's crates, `kn-ui-core-ffi` for Apple, not the whole file). A push to `main` skips a unit whose marker a
  run of this repository already uploaded; pull requests always run what they affect.
- **No merge queue, not strict.** Two green PRs can still make `main` red; the main push runs the
  affected set against the previous commit and catches it. A red main is fixed first.
- **`nightly.yml`** (03:37 UTC and on demand): every Rust test of the workspace, the `#[ignore]`d
  ones too (`--run-ignored all`; not the migration rehearsals' targets, which need its artifact), in
  `ci.yml`'s shards, plus `pnpm -r test` and `test:browser`,
  and `UI core benches` (`cargo bench -p kn-ui-core --bench core`, spec p2/46 R57/R58, thresholds
  enforced, the timings in the step summary; it has no pass marker, since the runner's timing is
  what it measures), and the `UI runtime` jobs (below). It also calls `apple-release.yml` unsigned (`Apple release (unsigned)`) and runs the migration
  rehearsals (`Migration target test` builds kn-core's test binary, then `Migration acceptance` calls
  `migration-acceptance.yml`), with no pass marker. It skips a unit whose `ci-pass-nightly-<key>` marker exists. Its `nightly / Quality Gate` is not
  required. A slow or Docker-heavy suite is `#[ignore]`d so pull requests skip it.
- **`UI runtime (<part>)`** (`nightly.yml`): every case of `acceptance/ui-runtime` in a browser, on
  the images of the commit the nightly runs. `UI runtime images` waits for them first (up to 70
  minutes: that commit's main run may still be pushing); a dispatch on a branch, which has none,
  takes the main commit the branch starts from. Each part of the matrix runs
  `scripts/ui-runtime.sh <part>` on an all-in-one stack of its own: `suite-<i>of<n>` are whole-file
  shards, `setup` holds the cases that rewrite tenant-wide rows (P2.41, UI portability). The stack is
  the gate's through Phase 2 plus MinIO (`compose/overlays/ui-runtime.yaml`), seeded by the gate's
  `fixtures.sh` and `env.sh`. A case that fails, skips or does not run fails the job; the job summary
  names it, and the artifact `ui-runtime-<part>-<attempt>` (14 days) holds the reports and container
  logs the secret scan cleared. No pull request runs these cases, and there is no pass marker. When
  the suite gains a case of a later phase's slice, raise `SUITE_PHASE` in the script, or it skips and
  fails the job.
- **Other workflows:** `identity-conformance.yml` (OpenID conformance, scheduled),
  `kn-core-generated-contracts.yml` and `kn-core-postgres-diagnostics.yml` (manual diagnostics),
  `sdk-web-release-check.yml` (on `sdk-web/v*` tags), `security-paths.yml` (the `security` label),
  `distribution.yml`, `gate.yml`, `parity.yml`, `release.yml`, `sdk-release.yml`, `apple-release.yml`,
  `staging-mirror.yml`, `main-binaries.yml` (above), `staging-deploy.yml` (after a green `ci` on main: that commit's images to
  staging, spec ops/homelab-staging S11), `config.yml`, `config-staging.yml`.
- **Before every push** of a kn-core change, run `kn-core/scripts/precheck.sh` (fmt, the two
  wiring greps, clippy, the `fast` profile; a few minutes, no Docker) until green, and the tests of
  the crates you changed (`cargo nextest run -p <crate>`). A failed CI run costs about 30 minutes;
  the precheck's failures say which command regenerates the file (`KN_UPDATE_DOCS=1 …`,
  `cargo insta review`, or the owner list to extend).
  Its last step links only the test programs that the `fast` filter of `.config/nextest.toml` can
  match. nextest reads them from the filter before anything is built, so a program that joins the
  filter is built with no change to the script. Keep `kind(lib)` or a `binary(…)` on each term: a
  bare `package() & test()` also links that package's integration tests. The other test programs
  are type-checked by the clippy step (`--workspace --all-targets`), not linked.
- **Before every push** of a change that reaches the UI core's WASM or the MCP view app (kn-ui-core,
  `core-views`, `core-formula`, `kn-rich-text`, the render fixtures, the icon set, `Cargo.lock`, or
  a package `@kn/mcp-view` bundles), run `kn-ui-core/scripts/write-built.sh` and commit what it
  writes. It builds the WASM in a pinned `linux/amd64` Rust container (CI's bytes: Cargo hashes the
  host into symbols, so a native macOS build differs), runs the proof, and rebuilds the view app;
  files equal to the committed ones are left alone. It needs Docker, Node, pnpm and wasm-bindgen
  0.2.130; the first run in a checkout takes a few minutes under emulation, later ones seconds (its
  Cargo target is a Docker volume named after the checkout, since a target shared by two worktrees
  hands one the other's WASM; `docker volume ls -q -f name=kn-ui-core-wasm` lists them, and a
  removed worktree's goes with `docker volume rm`). Without it the
  first push fails `UI core WASM` and `MCP view app` (and the TypeScript job's
  `conformance.test.ts` and `build.test.ts`), and their two artifacts hold the files to commit.
- **Test databases:** `eval "$(scripts/test-db.sh up)"` runs CI's PostgreSQL and PgBouncer step on
  your Docker (`postgres: true`, below, describes what it provides); `scripts/test-db.sh down`
  removes it. Each checkout or worktree has its own cluster, and `up` replaces only that one; two
  sessions in one checkout each set their own `KN_TEST_DB_KEY`.
- **Docker Desktop (macOS).** CI's test services publish on their Docker network's gateway, which
  a runner pod reaches on its node. Docker Desktop's daemon cannot bind that address on the Mac
  (its networks live in a VM), so the `postgres` step and kn-nats' `NatsServer`/`SharedNats`
  detect the refused publish and publish on `127.0.0.1` instead: `test-db.sh up` then exports
  loopback URLs. No variable selects it, and a daemon that binds the gateway (CI, Linux) is
  unchanged.

## Mac and Linux

Every script and its tests run on macOS as on Linux, with what macOS ships: bash 3.2 and the BSD
tools. A test that fails only on a Mac is a bug in the script, not in the Mac.

- `scripts/test_portable_shell.py` (`Guards`, on every PR) refuses what macOS lacks in any tracked
  `*.sh`, and names what to write instead: `mapfile`, associative arrays, `${x,,}`, `stat -c`, sed's
  `\|`, `date -d`. It cannot see an empty array under `set -u`, an error before bash 4.4: write
  `${a[@]+"${a[@]}"}` for an array that may be empty.
- `shopt -s inherit_errexit 2>/dev/null || set -o posix` keeps a failure inside `$(…)` fatal on
  bash 3.2. In that mode `<(…)` is a syntax error, and `VAR=x some_function` keeps `VAR` set after the
  call: use a subshell.
- On bash 3.2 a script with an `EXIT` trap ends with 0 when an unset variable stops it. A script whose
  exit code is a verdict sets `FINISHED=1` at its end, and its trap fails without it (the same test
  checks `acceptance/`).
- `scripts/python.sh` runs Python as CI does (3.11 or newer with the pinned packages), since macOS's
  own `python3` is 3.9: `scripts/python.sh -m unittest discover -s scripts -p 'test_*.py'`, and
  `scripts/python.sh --run scripts/gate_test.sh` for a script that starts Python itself.
- The steps inside `.github/workflows/` run on CI's Linux only, except those a
  `.github/scripts/selftest-*.sh` runs.

## Org templates for out-of-tree repos

kn-billing and future module repos call the org template
[`.github/workflows/rust-ci.yml`](../../.github/workflows/rust-ci.yml) (spec p1/01; kept at its path
by spec ops/monorepo D7.6). rust-ci's `Rust` job defaults to `kelta-large`, `Image` to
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
- **Image cache integrity:** `kn/Dockerfile` locks the shared target cache for its entire
  build-and-copy RUN and refreshes build-context inputs before Cargo (excluding the target
  cache). This prevents cross-branch timestamps or concurrent cache writes from selecting a
  stale local binary. The image's revision label relies on this build integrity.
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
  the job dies. `ci.yml` starts the same services with `.github/actions/test-services`, which
  first sweeps its node's daemon: a `kn-ci-*` or `kn-nats-test-*` network older than 3 h, or a
  `kn-gate-*` one older than 6 h, is a leak and goes with its containers (the `*-shared-v1`
  fixtures stay). Leaked networks exhaust the daemon's address pools (about 31 bridge networks),
  and then no test service starts.
- **`nats: true`** starts NATS 2.11 with JetStream on the node's Docker for the Tests step and
  exports `NATS_URL` (`nats://host:port`, no credentials). The container ends after 2 h even if
  the job dies.
- **Nightly suites:** a slow or Docker-heavy suite is `#[ignore]`d, so pull requests skip it, and
  a second caller (`schedule` and `workflow_dispatch`, `run-ignored: only`) runs every ignored test
  of the workspace on `main`. Its `nightly / Quality Gate` is not a required check.
- **Private crates:** the job token cannot read other private repos. A repo that depends on
  a private repo (kn-billing on the `kelta-io/kn-sdk-rust` mirror) holds the secret `KN_DEPLOY_KEYS`: for each dependency, a line with the
  repo name, then a read-only deploy key of that repo (OpenSSH private key). The template maps
  each key to its repo with `url.insteadOf`. New dependency: add a read-only deploy key to the
  dependency's repo and append the pair to the consumer's secret. With `image: true`, the
  service's `Dockerfile` also mounts the new repo's id (above).
- `ci-template-selftest.yml` checks the gate logic of both templates, the SQL guard, the Postgres
  steps, the NATS steps, the route-literal check, the `Image` job (each event's tags, the
  deploy keys reaching a `Dockerfile` by repo name), actionlint and the timeout rule on every
  change under `.github/`.

An out-of-tree TypeScript repo calls [`.github/workflows/ts-ci.yml`](../../.github/workflows/ts-ci.yml)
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
- **Private packages:** pnpm git dependencies on private repos (the `kelta-io/kn-sdk-web` mirror) come through `KN_DEPLOY_KEYS`, as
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
  `kit-version`, `args` (extra kit arguments, e.g. `--skip version.no-ui`).
- **Verdict:** the report (`conformance-report.v1`) is uploaded as
  `kn-conformance-report-<run id>-<attempt>`; exit `1` (a check failed or erred) or `2` (usage)
  fails the job. Every step has a timeout; the containers end after 1 h even if the job dies.
- kn-sdk-rust runs the kit against its stub module in-process in its own tests, not through this
  workflow. `ci-template-selftest.yml` lints it and runs it against the stub image.
