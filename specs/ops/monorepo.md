# ops — One repository for the Kelta Next platform

> **Status:** 🟡 Spec reviewed — Craig, 2026-11-16: "i will accept your recomendations" (Q1–Q5
> decided as recommended, §5). The move was decided by Craig on 2026-11-16
> ("lets do it"). This spec records how it is done. The build is its own slice: after Phase 5
> wave 1 (p5/02, p5/19) lands and before wave 2 starts.
> **Repos:** kn-dev (target), kn-core, kn-sdk-rust, kn-identity, kn-edge, kn-notify, kn-protocol,
> kn-sdk-web, kn-shell, kn-cli (imported, then archived); kn-sdk-rust and kn-sdk-web also live on
> as release mirrors; kn-billing and `kelta-io/pingora` stay separate; homelab-argo (runner pools).
> **Reference:** none. No product behavior changes. Facts about today's repos were read on
> 2026-11-16 from each repo's `origin/main`: kn-dev `607707b`, kn-core `v0.56.3`+, kn-sdk-rust
> `v0.39.0`, kn-identity `v0.8.4`, kn-edge `v0.9.3`, kn-notify `v2.0.5`+, kn-sdk-web `v0.11.2`,
> kn-shell `v0.12.3`, kn-cli (2 commits). Rulesets, secrets and deploy keys were read with `gh api`.
> **Extractor session:** this one. **Implementer session:** a different one (CLAUDE.md → Spec workflow).

## 1. Scope

Kelta Next's platform is ten private repositories. They build one product, released as one
`distribution.yaml`. Running it as ten repositories costs more than it saves:

- **One fix, many PRs.** A one-line kn-core fix took 7 PRs and 4 tags: the core fix, the core
  release, the kn-protocol manifest bump, the kn-identity and kn-notify re-pins, the `kn` pin and the
  distribution pin.
- **Pin drift needs its own machinery.** Today kn-core and kn-edge build on kn-sdk-rust `v0.39.0`,
  while kn-identity, kn-notify, `kn/` and kn-billing build on `v0.37.3`. These guard against drift:
  `distribution.py`'s one-library-tag rule, library discovery and tag peeling, `pin-only.sh`, and
  the p2/39 source-candidate tooling. That tooling is about 1,300 lines in `distribution.py`, plus
  `candidate_*.py`, `source-candidate.yml`, `source-verification.yml` and two composite actions.
- **Vendored copies skew.** kn-core has five `vendor-*.sh` scripts. kn-sdk-rust has three, plus two
  `SOURCE` files. kn-notify has `vendor-package.sh` and `module/SOURCE`; kn-sdk-web has
  `vendor-protocol.sh`; kn-billing has a `SOURCE` file. Byte-equality checks then catch the skew:
  the component catalog, the setup copy, `routes.json` and kn-core's published schema copies.
- **Access needs its own machinery.** It takes 13 deploy-key and token secrets (`KN_DEPLOY_KEYS` in eight repos, plus five more in
  kn-dev and kn-notify) and 17 deploy keys,
  a `type=ssh` mount per private repo in every Dockerfile, and `GH_TOKEN` for the dev stack build.
- **Parallel sessions collide** on the shared pins.

This spec moves the platform into **kn-dev**. It does so with full history, one Cargo workspace,
one pnpm workspace, one CI, one CODEOWNERS file and one required check. A platform version becomes
one commit plus its image digests.

No inventory row changes, and no client sees a difference. The black-box proof is the gate on the
monorepo commit (§6).

Out of scope:

- **Renaming kn-dev.** See Q2.
- **Publishing to crates.io or npm.** §3 D13 makes it possible later.
- **Any product change.**
- **Moving the acceptance suites into the pnpm workspace.** They stay npm packages, one lockfile
  each, as the gate runner image installs them today.

## 2. Jobs to keep

The multi-repo setup does these jobs today. The monorepo must still do each one.

| # | Job | Where it is done today |
|---|---|---|
| R1 | Each service builds and tests on every change that can affect it, and a red check blocks the merge | each repo's `ci.yml` → kn-dev `rust-ci.yml` / `ts-ci.yml`, required `ci / Quality Gate` |
| R2 | Only Craig can approve a change to a security path, and such a change never merges without his approval | rule 10, CODEOWNERS in each repo, `allow_auto_merge: false` on kn-identity, kn-edge, kn-notify, kn-protocol. **Today this is a convention, not enforcement:** every `protect-main` ruleset has `required_approving_review_count: 0` and `require_code_owner_review: false` |
| R3 | A platform release is an exact, reproducible set: source commits, image digests, infrastructure images, the Playwright pin | `distribution.yaml`, `distribution.py pin` / `check` |
| R4 | The gate runs a release's images against the tests of the kn-dev commit it runs from | `gate.yml`, `scripts/gate.sh` |
| R5 | External module authors build against a **released, versioned** module SDK: Rust crates and `@kn/*` packages. A platform change does not move them | kn-billing pins kn-sdk-rust `v0.37.3` by git tag. kn-shell and kn-cli pin kn-sdk-web by commit |
| R6 | The module SDK's semver is checked before a release | kn-sdk-rust CI `semver-checks: true` |
| R7 | Contracts come first: OpenAPI, JSON Schema, AsyncAPI and WIT live in one place, and code is generated from them or checked against them | kn-protocol, plus the vendor scripts |
| R8 | Long or Docker-heavy suites run nightly, not on PRs | `nightly.yml` in kn-sdk-rust, kn-identity and kn-dev |
| R9 | Images are pushed to GHCR with `org.opencontainers.image.source`/`.revision` labels and verified by digest | rust-ci `Image` job, `candidate_images.py` |
| R10 | Staging runs `distribution.yaml`'s images by digest | `staging-mirror.yml`, homelab-argo `kelta-next-staging/` |
| R11 | Every job runs on homelab ARC pools and never on GitHub-hosted runners; every job and step has a timeout | `kn-runner`, `kn-rust-runner` |
| R12 | Static guards: no self-registration, no tenant SQL outside `kn-db`, the route-literal check, `cargo deny`, `pnpm audit` | rust-ci and ts-ci steps |
| R13 | The history and blame of every repo stay readable, and old tags still resolve for anyone who pinned them | git |

## 3. Design

### D1 — Target: fold into kn-dev, keep the name for now

The platform moves into **kelta-io/kn-dev**. A new repo was the alternative; kn-dev is better
because it already holds most of what the move needs:

- **The release and its proof.** kn-dev has `kn/` (the all-in-one binary that links every service),
  `distribution.yaml`, the gate, `acceptance/`, the compose stacks, the specs and the inventory.
- **The org CI templates.** kn-billing and future modules call
  `kelta-io/kn-dev/.github/workflows/rust-ci.yml` at a fixed path. A new repo would break that path,
  or keep a second repo alive just for templates.
- **Links.** About 590 PR numbers, the `phase-*` tags and every spec link `kelta-io/kn-dev#N` keep resolving.
- **Package history.** The `ghcr.io/kelta-io/kn` package is already linked to kn-dev.

The name `kn-dev` undersells the repo. GitHub keeps redirects after a rename, so a rename can come
later without breaking anything (Q2).

### D2 — Layout: one top-level directory per imported repo, named as the repo

```
kn-dev/
  Cargo.toml  Cargo.lock  rust-toolchain.toml  deny.toml  clippy.toml  rustfmt.toml  .config/nextest.toml
  package.json  pnpm-workspace.yaml  pnpm-lock.yaml  biome.json  .node-version  .bun-version
  .github/  CODEOWNERS  security-paths.yaml          (D11)
  kn-core/  kn-sdk-rust/  kn-identity/  kn-edge/  kn-notify/        Rust: each keeps crates/, docs/,
  kn-protocol/  kn-sdk-web/  kn-shell/  kn-cli/                      CLAUDE.md, .claude/docs, Dockerfile, …
  kn/  acceptance/  specs/  inventory/  compose*.yaml  compose/  scripts/  github-stand-in/
  clock-provider/  samples/  candidates/  reports/  spikes/  gate0/  docs/  ROADMAP.md  CLAUDE.md
```

**Why repo-named directories, and not `crates/` + `packages/` at the root:**

- Every reference written so far maps mechanically. "kn-core `crates/core-authz/`" becomes
  `kn-core/crates/core-authz/`. This covers specs, CLAUDE.md files, runbooks and memory.
- Each repo's `CLAUDE.md` and `.claude/docs/` stay beside its code. Claude Code loads a nested
  `CLAUDE.md` when it works in that directory.
- CODEOWNERS paths gain only a prefix.
- `git log -- kn-core/` is that repo's history.
- The 61 Rust packages have unique names, so nothing has to be renamed.

The names are repo names, not product names. A later reshuffle is a separate, mechanical PR.

**What stays separate:**

| Repo | Why it stays separate |
|---|---|
| `kn-billing` and every future module | They are the proof that a third party can build a module. They build against **released** SDK tags (R5), from the mirrors (D13), with their own CI calling the org template. If a module lived in the monorepo, it would build against unreleased SDK source and prove nothing. |
| `kelta-io/pingora` | A fork of an upstream project, rebased on Cloudflare's releases and tagged `0.9.0-kn.N`. The root `[patch.crates-io]` keeps pointing at it. Folding it in would make every upstream rebase a giant monorepo PR. |
| `kn-acceptance` | Already archived (spec ops/acceptance-in-kn-dev). Nothing to do. |
| `kn-sdk-rust`, `kn-sdk-web` | **Kept as read-only release mirrors** (D13), not archived. External consumers keep the same URL. |

### D3 — History: `git filter-repo` into subdirectories, one merge commit per repo

`scripts/monorepo/import.sh` is committed so the import can be replayed and reviewed. For each
repo, it works on a fresh mirror clone of `origin`:

1. `git filter-repo --to-subdirectory-filter <repo> --tag-rename '':'<repo>/'` moves every path
   under `<repo>/`, and renames every tag `vX` to `<repo>/vX`. The old repo keeps its own `vX` tags.
2. kn-dev fetches the rewritten `main` and tags. It then records
   `git merge --allow-unrelated-histories --no-ff -m "chore(monorepo): import <repo> at <sha>"`.

All nine merges land in **one PR**, merged with **"Create a merge commit"**, not squash. The ruleset
already allows `merge`. The PR changes no file outside the nine new directories.

`monorepo/import.json` records, for each repo:

- the source `main` SHA, its tree SHA and its commit count;
- the rewritten head SHA;
- the tag map.

Commit SHAs change, which is inherent to the rewrite. The `import.json` map and the old repos
(archived, still readable) keep every old SHA resolvable. Commit messages that say `#123` meant
the old repo's PR. A `filter-repo --message-callback` rewrites a bare `#123` to
`kelta-io/<repo>#123`, so GitHub links it to the right PR instead of kn-dev's #123.

Signed commits are not used today, so no signature is lost.

**Old repos at cut-over:**

- **Open PRs.** The freeze (§M) drains them; at cut-over today there are kn-core 2 and
  kn-protocol 1. Any PR still open is ported with `scripts/monorepo/port-branch.sh <repo> <branch>`
  (`git format-patch` | `git am --directory=<repo>/`) to a kn-dev branch. The old PR is then closed
  with a link to the new one.
- **Tags** stay in each old repo, read-only. Old pins, such as a Cargo `git = ".../kn-core", tag =`
  pin, still resolve.
- **Archiving.** After the proof (§M step 7), every imported repo is archived with the description
  "Moved to kelta-io/kn-dev/<repo>". The exceptions are kn-sdk-rust and kn-sdk-web, which become
  mirrors (D13).
- **Branches** in old repos are left as they are; archiving keeps them.

### D4 — One Cargo workspace

The root `Cargo.toml`:

```toml
[workspace]
resolver = "3"
members = ["kn", "kn-core/crates/*", "kn-sdk-rust/crates/*", "kn-identity/crates/*",
           "kn-edge/crates/*", "kn-notify/crates/*"]
exclude = ["spikes", "gate0", "kn-sdk-rust/crates/kn-extension/stub", "kn-sdk-rust/crates/kn-extension/stub-net"]
```

The Wasm guest stubs build for `wasm32-wasip2` from their own small workspace, as their scripts do
today.

- **Internal dependencies** become `path` dependencies in `[workspace.dependencies]`, with no tag
  and no rev. The only remaining git source is `kelta-io/pingora` in `[patch.crates-io]`, which is
  kept once at the root. `kn/tests/pingora_fork.rs` moves to a root test that reads the one
  `Cargo.lock`.
- **Third-party unification.** Merge each repo's `[workspace.dependencies]`. Where two repos pin
  different versions of one crate, take the newer **semver-compatible** one. A semver-incompatible
  pair is kept as two entries, with a TODO that names the owner crate; Cargo builds both. The
  implementer lists every such pair in the PR body. `cargo tree -d` before and after is part of the
  evidence.
- **One `Cargo.lock`.** It is generated with `cargo update --workspace` after the merge, never with
  a bare `cargo update`. That keeps every crate the old locks already chose: the old locks are the
  seed, as `Cargo.lock` entries for the same crate version are identical.
- **Toolchain.** One `rust-toolchain.toml`, `1.99.1`, the version every repo pins today. Edition 2024
  and `rust-version = "1.99"` come from `[workspace.package]`.
- **Lints.** One `[workspace.lints]` (the union; `unsafe_code = "forbid"`). One `clippy.toml`,
  `rustfmt.toml` and `deny.toml`: the union of today's allow-lists, each entry with the crate that
  needs it.
- **Profiles** are kept only at the root, as Cargo requires. kn-identity's test `opt-level = 3`
  overrides for `argon2`, `bcrypt` and the rest move there.
- **Versions.**
  - Service and library crates that are not part of the module SDK get `version = "0.0.0"` and
    `publish = false`. A service's version is the platform version (D8).
  - The **module SDK crates** (every crate under `kn-sdk-rust/crates/`) carry their own `version`,
    all equal, bumped together by the SDK release (D9). A test asserts they are equal.
- **Feature unification.** Resolver 3 keeps dev-dependency features (`testing`) out of normal
  builds. A workspace build still unifies features across members, though. So every release image
  builds with `cargo build --locked --release -p <bin>`, never `--workspace`. A root test runs
  `cargo tree -p <bin> -e features` for every image binary. It fails if a `testing` feature is
  present.
- **SDK boundary.** A root test reads `cargo metadata`. It fails if any `kn-sdk-rust/` crate depends
  on a crate outside `kn-sdk-rust/`, except crates.io. This is what keeps the mirror (D13) buildable.
- **`sqlx` offline data** stays per crate (`.sqlx/`). `SQLX_OFFLINE=true` in CI, as today.

### D5 — One pnpm workspace

Root `pnpm-workspace.yaml`:

```yaml
packages: ["kn-protocol/packages/*", "kn-sdk-web/packages/*", "kn-shell", "kn-shell/mfe/*", "kn-cli"]
minimumReleaseAge: 10080
```

- **Internal dependencies.** `@kn/*` git dependencies (`git+ssh://…kn-sdk-web.git#<sha>&path:`)
  become `workspace:*`.
- **kn-protocol tooling.** kn-protocol's root `package.json` (`npm`, `package-lock.json`) becomes
  the workspace package `kn-protocol` (`private: true`), and its lockfile goes.
- **One `pnpm-lock.yaml`.** It is seeded the same way as the Cargo lock: install with every
  version each old lock resolved, then `pnpm install --frozen-lockfile` must pass.
  `pnpm dedupe --check` is reported, not enforced.
- **One toolchain:** Node 24 (`.node-version`), `packageManager: pnpm@10.34.8`, which every repo
  pins today, and one `biome.json`, the union. kn-cli's `.bun-version` moves to the root.
- **The acceptance suites** stay npm packages with their own lockfiles (§1 Out of scope).

### D6 — Contracts in-tree: no vendoring, one source per file

kn-protocol becomes the directory `kn-protocol/`, and consumers read it where it is. Each vendor
script and its copy goes. Each byte-equality check is replaced by one of three mechanisms:

| Today | In the monorepo |
|---|---|
| `kn-core/scripts/vendor-protocol-schemas.sh`, `vendor-wit.sh`, `vendor-modules.sh`, `vendor-ui-messages.sh`, `vendor-component-catalog.sh` | **Read in place.** Rust embeds with `include_str!`/`include_bytes!` through a symlink inside the crate, `crates/<c>/protocol -> ../../../kn-protocol/<dir>`. Docker build contexts are the repo root (D10), so the link resolves. |
| `kn-sdk-rust/scripts/vendor-module-protocol.sh`, `vendor-wit.sh`, `vendor-api-prefixes.sh`; `crates/kn-module/protocol/SOURCE`, `kn-conformance/protocol/SOURCE` | Same symlinks. The SDK mirror export (D13) dereferences them (`cp -L`), so the mirror holds real files. |
| `kn-notify/scripts/vendor-package.sh`, `module/SOURCE` | Read in place: kn-notify's manifest and package are `kn-protocol/modules/kn-notify/`. Its manifest `version` stays a semver: it is module data, the registry version a tenant installs, not a build version. It changes only in kn-protocol. |
| `kn-sdk-web/scripts/vendor-protocol.sh` | `@kn/protocol` (`kn-protocol/packages/protocol`) is a workspace dependency. |
| kn-core's "published copies" of generated config-type schemas, written with `KN_UPDATE_DOCS=1` and copied to kn-protocol by hand | **Generate and diff.** The generator writes to `kn-protocol/schemas/...` directly, and the test fails if the output differs from the committed file. One PR changes both. |
| `distribution.py check`'s component catalog skew (kn-shell `catalog/components.json` vs kn-core `metadata/system/records/components.json`) and setup copy skew (kn-shell `mfe/setup/messages/en.json` vs kn-core `metadata/ui-messages.en.json`) | **One file.** kn-shell's build reads kn-core's file through a workspace path, or kn-core's through a symlink. The implementer picks the owner by who generates it: today kn-shell generates the catalog and kn-core the messages. |
| kn-notify `routes.json` "byte-identical to kn-protocol"; the kn-audit catalog that must equal kn-protocol's `event-types` | Read in place (symlink or `include_str!`). |
| kn-protocol's `generated/*.json`, `generate-protocol-types.mjs` | **Generate and diff**, run by the `protocol` CI job (D7). |
| The formula WASM: kn-core builds it, kn-sdk-web ships it, and `candidate_formula.py` proves the bytes cross-repo | `@kn/formula` builds from `kn-core/crates/core-formula` in the same commit, and a CI job diffs it against the committed asset. `candidate_formula.py` goes. |

**Symlink rule.** A symlink in the tree must resolve inside the repo, must not point at a
directory that contains a symlink, and is listed in `monorepo/symlinks.txt`. A CI guard checks all
three. Symlinks need nothing on Craig's Mac or on the Linux runners. Windows is unsupported for
development today.

### D7 — CI: one workflow, affected-set jobs, one required check

`.github/workflows/ci.yml` runs on `pull_request`, `push: main`, `merge_group` (wired now; see D7.4)
and `workflow_dispatch`. Its jobs:

| Job | Pool | Runs when |
|---|---|---|
| `Changes` | `kn-runner` | always: computes the affected set (below) |
| `Guards` | `kn-runner` | always, ~1 min: self-registration, SQL guard (allow `kn-sdk-rust/crates/kn-db`), symlink rule, CODEOWNERS generated and error-free (D11), actionlint, the timeout rule |
| `Rust lint` | `kn-rust-runner` | any affected Rust package: `fmt --check`, `clippy -D warnings` on the affected packages, `cargo deny check` (when a manifest or lock changed) |
| `Rust tests (<shard>)` | `kn-rust-runner` matrix | below |
| `SDK semver` | `kn-rust-runner` | `kn-sdk-rust/**` changed: `cargo semver-checks --baseline-rev sdk-rust/v<last>` |
| `SDK mirror` | `kn-rust-runner` | `kn-sdk-rust/**` changed: the D13 export builds and tests standalone |
| `TypeScript` | `kn-runner` | affected pnpm packages: `biome ci`, `typecheck`, `test`, `build`, route-literal check, `pnpm audit --prod --audit-level high` (on a lock change) |
| `Browser` | `kn-runner` | affected packages with `test:browser` (Playwright image, as today) |
| `protocol` | `kn-runner` | `kn-protocol/**` or a generator changed: `npm run check` (now `pnpm --filter kn-protocol check`) and every generate-and-diff check |
| `acceptance` | `kn-runner` | `acceptance/**` changed: today's acceptance workflow (`verdict.mjs counts`, `tsc`) |
| `Wasm guests` | `kn-rust-runner` | the engine, the guest stubs or their build script changed: kn-sdk-rust's `wasm-guests.yml` (two builds, one digest, the committed engine). `Guards` checks every vendored engine copy against that digest, which replaces kn-core's `engine-provenance.yml` and `engine/SOURCE` |
| `Formula WASM` | `kn-rust-runner` | `core-formula-wasm` or `@kn/formula` affected: builds the WASM, runs the 365 vectors and diffs it against `kn-sdk-web/packages/formula/wasm/` (D6) |
| `CLI binaries` | `kn-runner` | `kn-cli` affected: kn-cli's three Bun targets, the smokes and the darwin signature (p5/19 C21) |
| `GitHub stand-in`, `Clock provider` | `kn-runner` | their directories (and `compose/postgres/**` for the clock) changed: their tests and image smokes; `Images` pushes them |
| `Images` | `kn-runner` | `push: main` only: D8 |
| `Quality Gate` | `kn-runner` | always: `needs` every job. A skipped job passes; a failed or cancelled job fails. |

Every job and step keeps a `timeout-minutes` (R11).

**D7.1 Affected set.** `scripts/affected.py` is Python, like the rest of kn-dev's tooling, with
unit tests:

- **Input:** the changed paths, `git diff --name-only <base>...HEAD`. On `push: main` the base is
  the previous main commit.
- **Graph:** the workspace graphs, `cargo metadata --format-version 1 --locked` and
  `pnpm ls -r --json --depth -1` plus each package's `workspace:` dependencies.
- **File map:** a small committed `monorepo/affects.yaml` maps non-package paths to packages. For
  example, `kn-protocol/modules/**` affects `kn-core` and `kn-notify`, and `rust-toolchain.toml`,
  `Cargo.lock` and `.github/**` affect everything.

**Output:** the packages that own a changed file, plus all their reverse dependencies, as two
lists, Rust `-p` arguments and pnpm `--filter` arguments, plus flags for the non-package jobs.

- **Symlink targets count as package files.** A change to a symlinked kn-protocol file affects
  every crate that links it. `affected.py` resolves `monorepo/symlinks.txt` for this.
- **Fail-safe.** If the script fails, or the change touches a root build file, the output is
  "everything".

nextest's `rdeps()` filterset is not enough on its own: it filters which tests run but still
compiles every test binary. `-p` limits compilation.

**D7.2 Keeping kn-core fast.** Today kn-core's `ci / Rust` takes 31–34 minutes wall time on one
8-CPU pod, cold, with no cache: the template's comment says "each run builds from a clean
target". The monorepo adds work: a kn-core change now also tests its reverse dependencies,
kn-identity, kn-notify and `kn`. Three measures keep that work fast:

1. **A shared compiler cache.** `sccache` with an S3 backend on the homelab's Garage, in a bucket
   `kn-ci-sccache` with a 14-day lifecycle. Third-party crates and unchanged workspace crates come
   from the cache. CI sets `CARGO_INCREMENTAL=0` and `CARGO_PROFILE_DEV_DEBUG=line-tables-only`.
   That shrinks objects, and the 15 GiB `emptyDir` is the binding limit.
   - **Who reads and writes it.** Rust CI jobs only, on PRs and `main`.
   - **Release images never read it.** They build in Docker with the existing locked target cache
     (CLAUDE.md → Image cache integrity). A poisoned cache entry can make a test lie, but it cannot
     reach a shipped binary.
   - **Credentials.** The key is an org Actions secret scoped to kn-dev.
2. **Sharding by package group, then by partition.** The `Rust tests` matrix is built from the
   affected set:
   - one shard per affected group: `core`, `identity`, `edge`, `notify`, `sdk`, `kn`;
   - `core` and `kn` further split with `cargo nextest run --partition hash:<k>/<n>`: `core` n=3,
     `kn` n=2.

   Each shard compiles only its group's packages. With the cache, compiling is mostly linking.
   `postgres: true` and `nats: true` are per shard, as today.

   The Docker-fixture tests keep their `docker-fixtures` test group (`max-threads = 8`) per shard.
   Each shard's database and NATS containers are its own, as the template already does per job.
3. **The fast profile first.** kn-core's `fast` nextest profile runs before the full suite, as today.

**Targets**, measured on the rehearsal (§M step 2) and recorded in the PR:

| Change | Wall time | Today |
|---|---|---|
| docs or specs only | ≤ 3 min | 2–3 min |
| one TS package | ≤ 10 min | ~8 min |
| a kn-core crate, with its reverse dependencies | ≤ 25 min | kn-core 31–34 min, then each re-pin PR again |
| `Cargo.lock` or toolchain (everything) | ≤ 40 min | n/a |

If a target is missed, more partitions come first. Disk is checked before more pods.

**D7.3 Runner capacity and disk (homelab-argo).** A core change now uses up to 7 `kn-rust-runner`
pods at once: core×3, identity, notify, kn×2. The `kn-rust` scale set changes:

- `maxRunners`: 8 → **12**. That is 96 of the three nodes' 144 cores at the limit. Requests stay
  4 CPU / 1 GiB.
- `work` `emptyDir.sizeLimit`: 15 Gi → **30 Gi**.
- `ephemeral-storage` limit: 20 Gi → **40 Gi**.

This is one homelab-argo PR before the rehearsal. The `kn` pool (16) is unchanged.

**On worker-01**, a whole-workspace `target/` is larger than kn-core's 30–70 GB. The local rule:
build with `-p`, keep `CARGO_TARGET_DIR` per worktree, and `rm -rf target` once a branch merges
(memory `worker-disk-targets`). The `/verify` skill (D12) runs the affected set, not the workspace.

**D7.4 Merge queue: not now.** GitHub's merge queue is available for private repositories only on
GitHub Enterprise Cloud, and `kelta-io` is on the **Team** plan (one seat). So:

- **The required check is not strict.** `strict_required_status_checks_policy` stays `false`.
  Strict mode would force a rebase and full rerun on every merge.
- **`push: main` runs the affected set against the previous main commit.** It is the check that
  catches two green PRs that conflict in meaning.
- **A red main is fixed first.** The session whose PR turned it red reverts or fixes forward before
  merging anything else. The CLAUDE.md CI section says so.
- **The nightly runs the whole workspace** (D7.5) and catches what the affected set missed.
- **`merge_group` is already a trigger**, so turning the queue on later is a settings change. That
  happens if the repo goes public, where the queue is free, or the org upgrades (Q3).

**D7.5 Nightly.** `nightly.yml` (`schedule`, `workflow_dispatch`, on `main`) runs everything:

- `cargo nextest run --workspace --run-ignored all` with the same shards;
- `pnpm -r test` and `test:browser`;
- the SDK mirror export.

It replaces the three nightlies. Its `nightly / Quality Gate` is not required, as today. kn-identity's
OpenID conformance run stays a scheduled workflow of its own (`identity-conformance.yml`), and kn-core's
two manual diagnostics become `kn-core-generated-contracts.yml` and `kn-core-postgres-diagnostics.yml`.
The SDK web release check runs on `sdk-web/v*` tags (`sdk-web-release-check.yml`) and installs
`pnpm pack` tarballs, since `workspace:*` cannot be installed by git path.

**D7.6 The org templates stay.** `rust-ci.yml` and `ts-ci.yml` stay at their paths for kn-billing
and future module repos. Their `KN_DEPLOY_KEYS` input stays: an external module still needs a key
to read a private mirror. `ci-template-selftest.yml` stays. The monorepo's own `ci.yml` reuses
their steps through composite actions under `.github/actions/`, so the two cannot drift.

**D7.7 The gate.** `gate.yml` and `scripts/gate.sh` are unchanged in shape. They already run the
tests of the commit they run from. They now also run that commit's images (D8). A push that changes
`distribution.yaml` still triggers the gate.

### D8 — Releases: a platform version is one commit plus its image digests

- **Images.**
  - **Names are kept:** `kn`, `kn-core`, `kn-identity`, `kn-edge`, `kn-notify`, `kn-shell`,
    `kn-cli`, `kn-conformance`, `kn-module-stub`, `kn-github-stand-in`, `kn-postgres-clock` (built
    from `clock-provider/`). Compose
    files, staging and the candidate tooling name them.
  - **On every `push: main`,** the `Images` job builds each image whose inputs are affected
    (D7.1, with each Dockerfile's context mapped in `affects.yaml`) and pushes `:<commit>`.
  - **An image whose inputs did not change is not rebuilt.** The job re-tags its previous digest
    with the new `:<commit>` (`crane tag`), so **every main commit has a complete image set**, and
    `affected.py` records why each image was not rebuilt.
  - **Labels.** `org.opencontainers.image.revision` is the commit an image was **built** from,
    `.source` is `https://github.com/kelta-io/kn-dev`. A re-tagged image keeps its build revision
    label, and the distribution records both (below).
  - **Pull requests** build no images. Main proves every Dockerfile, as kn-core's CI already does.
- **`distribution.yaml` becomes:**

  ```yaml
  name: phase-5
  phase: 5
  platform: {commit: <kn-dev main sha>, version: 2026.11.1}   # version only on a release
  images:
    kn-core: {digest: sha256:…, builtFrom: <sha>}            # builtFrom ≤ commit, same inputs
    …
  modules:                                                  # out-of-tree modules the stacks run
    kn-billing: {repo: kelta-io/kn-billing, tag: v0.2.1, commit: …, digest: sha256:…}
  infrastructure: {postgres: …, nats: …, mailpit: …, github-stand-in: …}
  gate: {playwright: …}
  ```

  - `services[].tag` goes, and so do `libraries[]`, `gate.nodeSdk` (D9) and `candidate.*`.
  - `phase` and `infrastructure` stay as they are.
  - **Out-of-tree modules keep today's pinning**, by tag, peeled commit and digest. kn-billing is
    one. `check` also verifies that each module's `kn-sdk-rust` pin is a released mirror tag
    (D9), never a commit. This is the one place tag peeling survives.
  - The schema `schemas/distribution.schema.json` changes. A platform is at `phase ≥ 5` or carries
    `platform.commit`, and the old form stays readable for history (`reports/p*-gate.json` reference
    old distributions).
- **`distribution.py` keeps:**
  - `pin`: newest main commit with a complete `:<commit>` image set; `--commit` overrides; `--phase`;
  - `check`: schema; each digest exists and equals `:<commit>`; each `builtFrom` is an ancestor
    of `commit` with no input change between them, re-run through `affected.py`; compose images
    and image variables; the Playwright pin;
  - `env`, `get`, `stack-files` and phase selection;
  - the OCI verifier (`candidate_images.py`, `candidate_registry.py`, renamed `oci_verify.py`).
- **`distribution.py` drops:**
  - library discovery and tag peeling, the one-tag-per-library rule, and the check that a service
    links one tag of another;
  - `kn/Cargo.toml`/`Cargo.lock` reads at the kn commit;
  - the component catalog and setup copy skew checks (D6);
  - the Image-job log fallback for digests: kn-dev's own token reads its own packages;
  - candidate mode, which follows below.
- **The p2/39 candidate machinery is retired.** Every main commit already is a source candidate:
  one source graph, its CI on that commit and its images built from it. These go:
  - `candidate_sources.py`, `candidate_metadata.py`, `candidate_ci.py`, `candidate_actions.py`,
    `candidate_artifacts.py`, `candidate_node.py`, `candidate_formula.py`;
  - `source-candidate.yml`, `source-verification.yml`;
  - `.github/actions/verify-candidate-source` and `publish-candidate`;
  - the `candidates/` files, which are kept in git history.
  `candidates/evidence/` is history and moves under `reports/`.
- **Platform releases.**
  - `release.yml` (`workflow_dispatch`, `main` only) takes a commit whose `distribution.yaml` gate
    passed.
  - It tags `platform/v<YYYY>.<MM>.<n>`, for example `platform/v2026.11.1`. That is CalVer: a
    platform is a dated set, and nobody does semver arithmetic on it.
  - It adds `:platform-v2026.11.1` to every image, and opens the PR that writes `version` into
    `distribution.yaml`.
  - The `phase-N` tags stay as they are.
- **Gone:** per-service versions and tags (kn-core `v0.57.0` etc.), `pin-only.sh` and its rule 10
  exception, the batched kn-core release ritual (memory `kn-core-batched-releases`) and Renovate for
  internal packages.

### D9 — The module SDK is still released, versioned and tagged

External authors (R5) keep a stable, versioned SDK:

- **Rust.** `sdk-release.yml` (`workflow_dispatch`, main only, input `version`):
  1. bumps every `kn-sdk-rust/crates/*` `version` in a PR;
  2. after merge, runs `semver-checks` against the last `sdk-rust/v*` tag;
  3. tags kn-dev `sdk-rust/v<version>`;
  4. runs the mirror export (D13) and pushes the mirror commit and tag `v<version>` to
     `kelta-io/kn-sdk-rust`;
  5. pushes the `kn-conformance` and `kn-module-stub` images as `:<version>`.

  Module repos keep `git = "https://github.com/kelta-io/kn-sdk-rust", tag = "vX"`. Their manifests
  and lockfiles see no change in shape.
- **Web.** `sdk-release.yml` with `sdk: web`:
  1. bumps `kn-sdk-web/packages/*` versions;
  2. tags `sdk-web/v<version>`;
  3. exports to `kelta-io/kn-sdk-web` with `workspace:*` rewritten to the exact versions
     (`pnpm pack` semantics) and tags `v<version>` there.

  Consumers outside the monorepo use `git+ssh://…kn-sdk-web.git#v<version>&path:/packages/<p>`,
  as kn-shell does today.

  `gate.nodeSdk`'s installed-package probe stays as a CI job on the monorepo commit: it installs
  `pnpm pack` tarballs of the packages into a scratch project. It no longer needs a
  cross-repo artifact.
- **Unreleased SDK changes** are used immediately by the platform in the same commit. That is the
  point of the move. Releasing an SDK is needed only for external modules.

### D10 — Dockerfiles: repo-root context, no SSH, no tokens

- **Context.** Each service's Dockerfile keeps its path (`kn-core/Dockerfile`, …) but builds with
  context `.`, the repo root, and a `.dockerignore` per image (`<Dockerfile>.dockerignore`, a
  BuildKit feature) that admits only that image's inputs. Those are the same inputs `affects.yaml`
  lists, and a test checks the two agree.
- **No private access.** Every `--mount=type=ssh,id=<repo>`, `url.insteadOf` and `github_token`
  BuildKit secret goes.
- **Compose.** `compose.yaml`'s `kn-shell` build context becomes `./kn-shell` (with root context),
  not `https://github.com/kelta-io/kn-shell.git#v…`. `GH_TOKEN=$(gh auth token)` disappears from
  every documented `docker compose` command.
- The target-cache lock rules (CLAUDE.md → Image cache integrity) stay.

### D11 — Security: CODEOWNERS from one list, enforced by the ruleset

**One source of the security paths.** `.github/security-paths.yaml` lists each path with its spec
and a one-line reason. It is today's rule 10 prose, today's nine CODEOWNERS files and kn-identity,
kn-edge and kn-notify's `*`.

`scripts/codeowners.py` generates `.github/CODEOWNERS` from it, every entry `@cklinker`, with
`/.github/`, `/.github/CODEOWNERS`, `/.github/security-paths.yaml` and `/monorepo/` always included.
CI fails if:

- the generated file differs from the committed one;
- `GET /repos/kelta-io/kn-dev/codeowners/errors` lists any error;
- a listed path matches no file, so a renamed path cannot silently drop out.

Rule 10 then says "the paths in `.github/security-paths.yaml`" instead of listing them in prose.

**Kept whole as security paths, as today:**

- `kn-identity/`, `kn-edge/`, `kn-notify/`;
- kn-shell's and kn-cli's listed files;
- the dependency manifests: the root `pnpm-lock.yaml` and every `package.json` under kn-shell,
  kn-sdk-web and kn-cli.

**Not added:** the root `Cargo.lock` and `Cargo.toml`. Today no Cargo lock is a security path, and
making the shared one a security path would put every dependency bump in front of Craig. Q4
covers this.

**Enforcement: the ruleset, exactly.** kn-dev's `protect-main` repository ruleset becomes:

```json
{ "enforcement": "active", "target": "branch",
  "conditions": {"ref_name": {"include": ["~DEFAULT_BRANCH"], "exclude": []}},
  "bypass_actors": [],
  "rules": [
    {"type": "deletion"}, {"type": "non_fast_forward"},
    {"type": "pull_request", "parameters": {
      "required_approving_review_count": 0,
      "require_code_owner_review": true,
      "require_last_push_approval": false,
      "dismiss_stale_reviews_on_push": true,
      "required_review_thread_resolution": false,
      "allowed_merge_methods": ["squash", "merge"] }},
    {"type": "required_status_checks", "parameters": {
      "strict_required_status_checks_policy": false,
      "required_status_checks": [{"context": "ci / Quality Gate", "integration_id": 15368}] }} ] }
```

What this does:

- **A PR that changes a CODEOWNERS path** cannot merge until a code owner, `@cklinker`, approves it.
- **`dismiss_stale_reviews_on_push`** means a push after his approval needs a new approval.
  `require_last_push_approval` stays off: GitHub applies it to every PR, even with no required
  review, so every agent PR would wait for Craig (T14, kn-dev #601).
- **A PR that touches no owned path** needs no review. With `required_approving_review_count: 0`,
  code owner review applies only when owned files change.
- **`bypass_actors` is empty,** so no admin, App or token can skip the rule. That includes Craig as
  org owner, because rulesets do not exempt admins unless they are listed.
- **Auto-merge is harmless.** On a security PR it waits for the approval, so it can stay enabled
  repo-wide. The "check the PR ~10 minutes after creating it" ritual goes, because a security PR
  with auto-merge on can no longer merge itself.
- **`acceptance / Quality Gate`** folds into the one `ci / Quality Gate` (D7).

**Craig cannot approve his own PRs, and today every agent PR is opened as `cklinker`.** GitHub
never counts a PR author's approval. So the rule above alone would make every security PR
unmergeable. This is why today's security rule is a convention.

The fix is a second identity for agents. A **GitHub App `kelta-agents`**, installed on kn-dev only,
has these permissions: contents write, pull requests write, actions read, and workflows write (for
`.github/` changes). It is free, and needs no seat.

- `scripts/agent-gh-token.sh` mints a one-hour installation token from the App key on worker-01
  (`~/.config/kelta-agents/app.pem`, `0600`). Agent sessions use it as `GH_TOKEN` for `git push`
  and `gh pr create`.
- Commits keep Craig's git author identity (`cklinker@rzware.com`) and the Co-Authored-By trailer.
  Only the PR author and the pusher are the App.
- Craig approves from his own account.
- **Fallback, if Craig declines the App (Q1):** there is no GitHub-enforced protection. Agents keep
  opening PRs as Craig, and the ruleset keeps `require_code_owner_review: false`.
  `.github/workflows/security-paths.yml` labels every PR that touches a listed path `security`. It also turns its
  auto-merge off with `gh pr merge --disable-auto`, using the job's `GITHUB_TOKEN` with
  `pull-requests: write`, on `opened`, `synchronize` and `auto_merge_enabled`. That is better than
  today, because it is automatic, but it is still not enforcement.

**Confirming the rule works.** §M step 3 does not assume the ruleset behaves as documented; it
proves it:

- a scratch PR from the App that touches `kn-identity/` stays `reviewDecision: REVIEW_REQUIRED`
  and blocked with green checks and auto-merge on, and merges only after Craig approves;
- a scratch PR that touches only `specs/` auto-merges with no review.

GitHub's documentation does not say outright that code owner review applies with zero required
approvals in a ruleset. This test settles it. If it fails, the second mechanism is the ruleset's
`required_reviewers` parameter: a team `security-owners` (Craig only), with
`minimum_approvals: 1` and `file_patterns` generated from the same `security-paths.yaml`. Its
documentation states that it applies per file pattern. If both fail, the implementer stops and
asks. Setting `required_approving_review_count: 1` would make every PR wait for Craig, which is
not acceptable for throughput.

**Secrets and keys that go away:**

| Secret or key | Where | Fate |
|---|---|---|
| `KN_DEPLOY_KEYS` | kn-core, kn-identity, kn-edge, kn-notify, kn-shell, kn-cli, kn-dev | deleted. kn-billing keeps its own for the kn-sdk-rust mirror. |
| `KN_GATE_DEPLOY_KEYS`, `KN_NOTIFY_DEPLOY_KEY`, `KN_GATE_GH_TOKEN` | kn-dev | deleted |
| `KN_BILLING_DEPLOY_KEY` | kn-dev | kept: `distribution.py` still reads kn-billing, an out-of-tree module (D8) |
| `KN_CORE_DEPLOY_KEY` | kn-notify | deleted with the repo |
| Deploy keys `kn-identity-ci`, `kn-dev-ci-2`, `kn-notify-ci-core` (kn-core); `kn-ci`, `kn-identity-ci`, `kn-edge-ci`, `kn-dev-ci-2`, `kn-notify-ci` (kn-sdk-rust); `kn-dev-ci-2` (kn-identity, kn-edge); `kn-dev-ci-notify` (kn-notify); `kn-shell CI`, `kn-dev-ci-gate`, `kn-cli CI` (kn-sdk-web); `kn-dev-ci-gate` (kn-shell) | old repos | removed before archiving. The matching private halves in secrets are deleted above. |
| `kn-billing CI` deploy key | kn-sdk-rust | kept: it reads the mirror |
| `KN_SDK_RUST_DEPLOY_KEY`, with the `kn-dev-ci-sdk-rust` deploy key (kn-sdk-rust) | kn-dev | added for the move: `distribution.py` reads the kn-sdk-rust mirror (D8) |
| `KN_SDK_MIRROR_TOKEN` | kn-dev | added for the move: `sdk-release` pushes the two SDK mirrors |
| `kn-dev (gate, read-only)` | kn-billing | kept while the gate builds or reads kn-billing |
| `KN_STAGING_REGISTRY*` | kn-dev | kept: move them into an Environment `staging-mirror` so only that workflow reads them |

New: the sccache S3 key (D7.2) and the `kelta-agents` App key, which lives on worker-01 only and is
never a repo secret.

**Blast radius.** Every workflow in the monorepo can write to every directory, where a workflow in
kn-shell could not write to kn-identity before. `.github/` is a security path, and every job
narrows `permissions` to `contents: read` except `Images` (`packages: write`) and the release
workflows. That keeps today's model.

### D12 — Agent guides and tooling

- **Root `CLAUDE.md`** stays the platform guide. It gains a "Repository layout" section (D2), and
  rule 10 becomes the pointer to `security-paths.yaml`.
- **Sections that go:**
  - "Cross-repo discipline"; "Unreleased source candidates", "Candidate build metadata", "Formula
    WASM source proof", most of `distribution.yaml` and Phase 2 Notify integration (deploy keys);
  - "Private crates" under CI;
  - the pin-only and per-phase auto-merge history. The history moves to `docs/history.md`.
- **Each moved repo's `CLAUDE.md`** loses its own git, CI and release sections, and points to the
  root ones. Its package map, idioms and test commands stay.
- **Skills.** The per-repo `/verify` skills (`.claude/skills/verify`) merge into one root
  `/verify [area|--affected]` that runs `affected.py` locally.
- **Memory.** These memories change at cut-over, in a PR-free step by the session that does §M
  step 8:
  - retire `kn-core-batched-releases`, `kn-protocol-publish-flow`, the pin-only part of
    `kn-auto-merge-prs`, and `kn-local-stack-images`' token workaround;
  - update `worker-disk-targets` and `kn-test-db-template-seeds` (paths);
  - add one memory on the App identity.
- **`scripts/stack-origin.sh`, `fixtures.sh` and `test-db.sh`** keep working. `test-db.sh`'s
  per-checkout cluster key is unchanged.

### D13 — Going public later: subtree mirrors

A part goes public as a **mirror repo**, never by making kn-dev public. Rule 0 already keeps every
repo free of tenant data, and the license of core is still open (ROADMAP → Repos).

- **Export.** `scripts/monorepo/export.sh <area> <out>` uses `git archive` of `<area>/`, dereferences
  the listed symlinks and writes the area's standalone root files from templates in
  `<area>/mirror/`: `Cargo.toml` with the SDK subset of `[workspace.dependencies]`, the toolchain,
  `LICENSE`, and a README that says "mirror of kelta-io/kn-dev; PRs go there".
  - It then generates the standalone lockfile and runs the area's tests in that tree.
  - It commits onto the mirror's history with message `mirror: kn-dev@<sha>`, so the mirror has a
    linear release history instead of the monorepo's. A first mirror commit continues the existing
    kn-sdk-rust and kn-sdk-web history, so their old tags stay.
- **Mirrors today:** kn-sdk-rust and kn-sdk-web, both MIT, both private for now. Going public is a
  visibility flip plus `allow_forking`.
- **Contributions** are PRs on kn-dev. Mirrors have issues and PRs disabled, and a CODEOWNERS of
  `* @cklinker`.
- **crates.io / npm** is possible from the same export, because the SDK boundary test (D4) already
  guarantees the SDK has no path dependency outside itself. It is not decided here.
- kn-protocol could be mirrored the same way (MIT). It is not mirrored now: no external consumer
  reads it except through the SDKs.

## 4. Dropped

| What | Why |
|---|---|
| Per-service versions, tags, releases and re-pin PRs | one commit is the version (D8) |
| `distribution.py`'s library graph, tag peeling, skew checks and log fallback | one source graph (D8) |
| The p2/39 source-candidate machinery (7 scripts, 2 workflows, 2 actions, `candidates/`) | every main commit is a candidate (D8) |
| `pin-only.sh` and rule 10's pin-only exception | no pins between platform parts |
| Every `vendor-*.sh`, `SOURCE` file and byte-equality check between platform repos | D6 |
| `KN_DEPLOY_KEYS` & co., Dockerfile SSH mounts, `GH_TOKEN` for stack builds | D10, D11 |
| Renovate for internal `@kn/*` and `kn-*` | workspace dependencies |
| The separate `acceptance / Quality Gate` required check | folded into `ci / Quality Gate` |
| kn-protocol's npm lockfile | pnpm workspace (D5) |

## 5. Open questions for Craig

**Decided 2026-11-16:** Craig accepted every recommendation below ("i will accept your
recomendations"): Q1 yes, create the `kelta-agents` App; Q2 keep `kn-dev`; Q3 no merge queue;
Q4 `Cargo.lock` is not a security path; Q5 one gate run per topology on the cut-over commit.

These are the only calls that are Craig's. Everything else is decided above.

**Q1 — Agents push as a GitHub App, so Craig's approval can be enforced.**
*Recommendation: yes.* Create the GitHub App `kelta-agents` (free, no seat). Its key lives on
worker-01, and agent PRs are authored by the App. Without it, GitHub cannot enforce security
review, because an author cannot approve their own PR. The rule stays a convention, helped by the
auto-merge-disabling workflow (D11 fallback). This also changes how every agent session pushes.

**Q2 — Keep the name `kn-dev`?**
*Recommendation: keep it through the move, and rename later if wanted, for example to
`kelta-next`.* GitHub redirects renamed repos, but a rename mid-move adds one more moving part.

**Q3 — Merge queue.**
It needs GitHub Enterprise Cloud for a private repo, at about $21/user/month vs. Team's $4.
*Recommendation: no.* Rely on non-strict checks, main-push CI and the nightly (D7.4). Revisit when
the repo goes public, where the queue is free, or if a red main happens more than once a week.

**Q4 — Is `Cargo.lock` a security path?**
*Recommendation: no*, the same as today. With it, every Rust dependency bump in any area waits for
Craig. `cargo deny` runs on every lock change either way.

**Q5 — One gate run on the monorepo commit.**
Craig said gate run 43779487588 was "the last gate run I am allowing" for Phase 4. The move's
black-box proof is the gate on the monorepo's distribution. *Recommendation:* allow **one run per
topology** (`gate.sh run <topology> 1`, not a pair) of the current gate list on the cut-over
commit. The alternative is the local all-in-one and split test stacks plus staging, which is
weaker proof.

## 6. Test map (proof the move worked)

| # | Check | Where |
|---|---|---|
| T1 | For each repo, the import commit's `<repo>/` tree SHA equals the source `main^{tree}`, and the rewritten history has the same commit count | `scripts/monorepo/verify-import.sh` (reads `monorepo/import.json`), run in the import PR |
| T2 | Every old tag `vX` exists as `<repo>/vX`, and its `<repo>/` tree equals the old tag's tree | same script |
| T3 | `cargo metadata --locked`: no `kelta-io` git source but `pingora`, one `Cargo.lock`, no nested workspace among members, 61 platform packages plus `kn` | root test `monorepo::one_cargo_graph` |
| T4 | The SDK boundary: no `kn-sdk-rust/` crate depends outside `kn-sdk-rust/` or crates.io | root test `monorepo::sdk_is_self_contained` |
| T5 | No `testing` feature in any image binary's feature graph | root test `monorepo::release_binaries_have_no_test_features` |
| T6 | No `vendor-*.sh`, no `SOURCE` file, no `git+ssh://…kelta-io` in any `package.json`, no `type=ssh` in any Dockerfile | `Guards` job |
| T7 | Every D6 generate-and-diff check runs, and each removed byte-equality check is named in the PR with the test that replaces it | `protocol` job; PR body |
| T8 | `cargo nextest run --workspace` (all shards) and `pnpm -r test` / `test:browser` are green on the cut-over commit | `ci.yml`, `nightly.yml` |
| T9 | `affected.py` unit tests: a docs path → nothing; `kn-sdk-rust/crates/kn-db` → sdk, core, identity, edge, notify, kn; a symlinked `kn-protocol/modules/…` file → its readers; a root file → everything; script failure → everything | `scripts/affected_test.py` |
| T10 | Timing table for the four D7.2 cases, from rehearsal and the first week | spec §M step 2 note, PR |
| T11 | Every image `:<cut-over commit>` exists, each `.source` label is kn-dev, and each `.revision` is an ancestor with no input change | `distribution.py check` on the new-form `distribution.yaml`: passed 2026-11-16. `check` reported "distribution.yaml matches kn-dev, the registries and the stacks" on the phase-5 pin (#609). |
| T12 | **The gate passes** on the cut-over distribution, both topologies (Q5) | `gate.yml` |
| T13 | Staging rolls to the cut-over distribution and `config-staging.yml`'s drift check is clean | homelab-argo, `config-staging.yml`: passed 2026-11-16. `config-staging.yml` run 44013882475 on main was green (plan, apply and drift); staging runs distribution `f3f1201` (platform `133c7d5`). It took homelab-argo #556–#559 and kn-dev #618–#622. |
| T14 | Ruleset: the App's scratch PR on `kn-identity/` gets the label `security`, has its auto-merge turned off, stays blocked with green checks, then merges after Craig's approval. A `specs/`-only scratch PR auto-merges with no review. | §M step 3: passed 2026-11-16. #600 (security path) was labelled, its auto-merge turned off, and it merged after approval; the label job needed `contents: write`. #601 (`specs/` only) was blocked by `require_last_push_approval` until that rule went off. |
| T15 | CODEOWNERS equals the generated file, the errors API is empty, and every path matches a file | `Guards` job |
| T16 | The SDK mirror export builds and tests standalone, and kn-billing's CI is green on the first mirror tag | `SDK mirror` job; kn-billing PR |
| T17 | The listed secrets and deploy keys are gone (`gh secret list`, `gh api …/keys`) | §M step 9 checklist |

## 7. Contracts touched

None in kn-protocol's content. kn-protocol moves to `kn-protocol/`, and its files are unchanged.
`schemas/distribution.schema.json` changes (D8).

## 8. Docs to update

One PR per step (§M). In order:

- root `CLAUDE.md`: layout, rule 10, CI, releases, the sections removed in D12;
- `ROADMAP.md` → Repos;
- each moved `CLAUDE.md` and `.claude/docs/`;
- `.claude/docs/ci.md`, `distribution.md`, `candidates.md` (deleted), `gate.md`, `stacks.md`;
- `specs/README.md` index (this spec);
- `acceptance/gate/README.md`;
- kn-billing's `CLAUDE.md` (mirror URL, unchanged shape);
- homelab-argo `arc/README.md` (pool sizes);
- the memory changes in D12.

---

## M. Migration plan

Each step is one PR (or none), in order. "Freeze" means no PR merges in the ten repos except the
step's own.

1. **Prerequisites (no freeze).**
   - This spec is reviewed, and Q1–Q5 are answered.
   - The `kelta-agents` App is created (Q1).
   - homelab-argo PR: the `kn-rust` pool sizes (D7.3).
   - The Garage bucket `kn-ci-sccache` and its key, as a kn-dev Actions secret.
   - Each GHCR package grants kn-dev **Write**, in the package's "Manage Actions access"; this is a
     settings change, recorded.
2. **Rehearsal (no freeze).**
   - Run `import.sh` into a scratch private repo `kelta-io/kn-monorepo-rehearsal`.
   - Build the unified workspaces there.
   - Run the full CI including images (pushed under a `rehearsal-` tag prefix).
   - Measure T10 and fix what breaks.
   - Delete the rehearsal repo and its images afterwards.

   The implementer's PRs for steps 4–6 are prepared as branches against the rehearsal, then
   replayed.
3. **Ruleset proof (no freeze).** On kn-dev: commit `security-paths.yaml`, CODEOWNERS and
   `.github/workflows/security-paths.yml` for today's kn-dev paths, set the D11 ruleset, and run T14. This works
   before the import and settles Q1's fallback early.
4. **Freeze starts.**
   - Wave 1 (p5/02, p5/19) is merged and released.
   - No open PR in the ten repos; open ones are merged, closed or ported.
   - Every repo's `main` is green.
   - The orchestrator starts no sessions.

   Target length: **one working day.**
5. **Import PR** (merge commit, D3). Nine merges, T1 and T2 green.
   - Each subdirectory still builds alone with its **own** workspace and git dependencies, so main
     stays green.
   - CI is temporary: the old per-repo `ci.yml` files, moved to `.github/workflows/<repo>-ci.yml`
     with `working-directory: <repo>` and a `paths` filter. The old repos are still readable for
     their git dependencies.
6. **Unify PRs.**
   - **6a:** the Cargo workspace (D4), Dockerfiles (D10), `kn/` on path dependencies.
   - **6b:** the pnpm workspace (D5), the D6 removals and symlinks.
   - **6c:** `ci.yml` (D7), `Images` (D8), CODEOWNERS for the whole tree (D11), deletion of the
     per-repo workflows.
   - **6d:** `distribution.py` and its schema (D8), the candidate tooling deleted, `release.yml`,
     `sdk-release.yml`, the mirror export (D13).

   Each PR is green on CI before the next. After 6c, main pushes a full image set.
7. **Proof.**
   - `distribution.py pin --phase 5` on the 6d commit.
   - T11, then T12 (the gate; Q5), then T13 (staging).
   - T16: the first SDK mirror releases `v0.40.0` (sdk-rust) and `v0.12.0` (sdk-web); a kn-billing
     PR re-pins to the sdk-rust release.
8. **Freeze ends.**
   - Archive the seven imported repos (D3); kn-sdk-rust and kn-sdk-web become mirrors (issues and
     PRs off).
   - Docs PR (§8).
   - Memory updates (D12).
   - Remove worker-01's stale `~/GitHub/kn-*-wt-*` worktrees once each has no unmerged work.
     They are listed first, and nothing is deleted without a check.
9. **Clean-up.** Delete the secrets and deploy keys (T17), turn `allow_auto_merge` off on the
   archived repos, and drop the temporary workflows.

**Rollback.**
- **Until step 8, the old repos are untouched and authoritative.** Any failure in steps 5–7 is
  rolled back by reverting the import and unify PRs on kn-dev, which is one `git revert -m 1` of
  the import merge plus the 6x reverts, and lifting the freeze. Nothing has been archived and no
  secret deleted.
- **The point of no return is the first non-migration PR merged into the monorepo after step 8.**
  After that, going back means exporting each directory to its old repo with the D13 export.
  That is possible, but it is real work.
- **If the freeze passes two working days** without step 7 done, roll back and replan from the
  rehearsal. A long freeze costs more than a second attempt.

**In-flight slices.**
- Wave 1 must merge before step 4.
- A slice whose implementer is mid-branch at step 4 parks it. After step 6 it continues with
  `port-branch.sh` onto a kn-dev branch, keeping its commits.
- Specs written before the move keep their old paths: they are history. A spec written after uses
  the new paths.
- Wave 2 starts after step 8.

## N. Costs and risks

| Cost or risk | Honest assessment | Mitigation |
|---|---|---|
| CI does more per change | A kn-core change now tests identity, notify and `kn` in the same PR, where today it tested them in later re-pin PRs. Total runner-minutes per **change** go up. Per **delivered fix** they go down: 7 PRs → 1. | Affected-set jobs, sccache, sharding (D7) |
| A red main blocks everyone | Before, a red kn-core main blocked only kn-core. With no merge queue (Team plan), two green PRs can make a red main. | Main-push CI, revert-first rule, nightly (D7.4) |
| Runner capacity | Bursts of 7+ Rust pods per core PR; 2 sessions at once can saturate 12 | Raise pool (D7.3), measure, then more partitions |
| Disk | A whole-workspace target dir is the biggest local cost on worker-01 (already ENOSPC once, 2026-11-13) | `-p` builds, per-worktree target dirs, `rm` after merge; CI uses `line-tables-only` |
| The SDK's independence gets weaker | Inside one repo it is easy for the platform to rely on unreleased SDK behavior that external modules never get | SDK boundary test (T4), semver checks against the last release (D9), kn-billing on released mirror tags (D2) |
| Security review becomes enforced | Today's convention becomes a real block: every security PR waits for Craig's approval. That is slower for autonomous phases. Any future per-phase exception becomes a ruleset change (remove `require_code_owner_review`) instead of a habit. | It is the point (R2); exceptions stay explicit and visible in ruleset history |
| Repo size | Combined `.git` is about 350 MB, so clones are slower | `git clone --filter=blob:none` documented; CI checkouts are `fetch-depth: 0` only where needed (the affected set needs the merge base, so `fetch-depth: 0` or a deepen loop) |
| Commit SHAs change | Old SHAs in specs, reports and memory point at archived repos | They still resolve there; `import.json` maps each one |
| One feature-unified build | Builds are bigger, and a feature flag can leak between crates | `-p` builds for images, T5 |
| Tooling one-offs | `affected.py`, the mirror export and the symlink rule are new code to keep | Each has its own tests; all are small Python/bash |
| Freeze | One or two days with no feature merges | Rehearsal first; a hard 2-day rollback rule |
| Blast radius of a workflow | Any workflow can write to any directory | `.github/` is a security path; narrow `permissions` (D11) |
| What gets easier | One PR per change, no pins, no vendored copies, no deploy keys, no candidate machinery, one required check, one place to search, parallel sessions no longer collide on pins | — |
