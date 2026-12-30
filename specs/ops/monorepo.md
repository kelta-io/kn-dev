# ops — One repository for the Kelta Next platform

> **Status:** 🟡 In progress — §M steps 1–7 are done (T12, the gate, is recorded separately);
> step 8 (freeze ends: archive, docs, memory) is in progress. Spec reviewed by Craig, 2026-11-16:
> "i will accept your recomendations" (Q1–Q5 decided as recommended, §5). The move was decided by
> Craig on 2026-11-16 ("lets do it"). This spec is now a record of what was built: where the code
> and an earlier draft differed, the text follows the code. The build is its own slice: after
> Phase 5 wave 1 (p5/02, p5/19) lands and before wave 2 starts.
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
  clock-provider/  samples/  reports/  spikes/  gate0/  docs/  monorepo/  ROADMAP.md  CLAUDE.md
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
| `kn-acceptance` | Its suites moved to kn-dev `acceptance/` (spec ops/acceptance-in-kn-dev). Archived 2026-11-20, together with the rehearsal repo `kn-monorepo-rehearsal`. |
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
  overrides for `argon2`, `bcrypt` and the rest move there. Third-party crates build at
  `opt-level = 1` without debug assertions or overflow checks in dev and test builds, as they run
  in a release build; the platform's crates keep both checks.
- **Versions.**
  - Service and library crates that are not part of the module SDK get `version = "0.0.0"` and
    `publish = false`. A service's version is the platform version (D8).
  - The **module SDK crates** (every crate under `kn-sdk-rust/crates/`) carry their own `version`,
    all equal, bumped together by the SDK release (D9). A test asserts they are equal.
- **Feature unification.** Resolver 3 keeps dev-dependency features (`testing`) out of normal
  builds. A workspace build still unifies features across members, though. So a release build
  selects the image packages with `-p`, never `--workspace`. The Rust services are compiled in one
  run that always selects all eight packages (D8), so each gets the same features whichever
  binaries are built; they are `kn`'s own, which links every service. A root test runs `cargo tree
  -e features` for every image binary alone and for all of them together. It fails if a `testing`
  feature is present.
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
| `kn-core/scripts/vendor-protocol-schemas.sh`, `vendor-wit.sh`, `vendor-modules.sh`, `vendor-ui-messages.sh`, `vendor-component-catalog.sh` | **Read in place.** Each old vendored path is now a symlink into `kn-protocol/`, at the path the code already read: `kn-core/schemas -> ../kn-protocol/schemas`, `kn-core/modules -> ../kn-protocol/modules`, `kn-core/crates/core-wasm/wit -> ../../../kn-protocol/wit`, `kn-core/crates/core-modules/module-surface.json`. Rust embeds through the link with `include_str!`/`include_bytes!`. Docker build contexts are the repo root (D10), so the link resolves. |
| `kn-sdk-rust/scripts/vendor-module-protocol.sh`, `vendor-wit.sh`, `vendor-api-prefixes.sh`; `crates/kn-module/protocol/SOURCE`, `kn-conformance/protocol/SOURCE` | Symlinks the same way: `kn-module/protocol/{module,modules,schemas}`, `kn-conformance/protocol/*`, `kn-extension/wit`, `kn-routes/public-api`. The SDK mirror export (D13) dereferences them, so the mirror holds real files. |
| `kn-notify/scripts/vendor-package.sh`, `module/SOURCE` | Read in place: `kn-notify/crates/kn-notify/module` links `kn-protocol/modules/kn-notify/`, and kn-identity's and kn-edge's packages link theirs. kn-notify's manifest `version` stays a semver: it is module data, the registry version a tenant installs, not a build version. It changes only in kn-protocol. |
| `kn-sdk-web/scripts/vendor-protocol.sh` | `@kn/protocol` (`kn-protocol/packages/protocol`) is a workspace dependency. The schemas and vectors `@kn/sdk` and `@kn/mfe-vite` read are symlinks into kn-protocol. |
| kn-core's "published copies" of generated config-type schemas, written with `KN_UPDATE_DOCS=1` and copied to kn-protocol by hand | **Generate and diff.** `kn-core/schemas` is the link above, so the generator writes `kn-protocol/schemas/...` directly, and the test fails if the output differs from the committed file. One PR changes both. `kn-core-generated-contracts.yml` is a manual diagnostic that regenerates them with the update flags and keeps the patch. |
| `distribution.py check`'s component catalog skew (kn-shell `catalog/components.json` vs kn-core `metadata/system/records/components.json`) and setup copy skew (kn-shell `mfe/setup/messages/en.json` vs kn-core `metadata/ui-messages.en.json`) | **One file each, both owned by kn-shell.** `kn-shell/catalog/components.json` and `kn-shell/mfe/setup/messages/en.json` are the files. kn-core's `metadata/system/records/components.json` and kn-protocol's `packages/core/records/components.json` link the catalog; kn-core's `metadata/ui-messages.en.json` links the messages. |
| kn-notify `routes.json` "byte-identical to kn-protocol"; the kn-audit catalog that must equal kn-protocol's `event-types` | Read in place: `kn-edge/crates/kn-edge-core/fixtures/notify-routes.json` and `kn-sdk-rust/crates/kn-audit/catalog/event-types.v1.yaml` are symlinks. |
| kn-protocol's `generated/*.json`, `generate-protocol-types.mjs` | **Generate and diff**, run by the `protocol` CI job (D7): `pnpm --filter kn-protocol run check`. |
| The formula WASM: kn-core builds it, kn-sdk-web ships it, and `candidate_formula.py` proves the bytes cross-repo | The `Formula WASM` job builds it from `kn-core/crates/core-formula` in the same commit, runs the 365 vectors (`kn-core/scripts/formula-wasm-proof.mjs`) and fails unless it equals `kn-sdk-web/packages/formula/wasm/`. `candidate_formula.py` is gone. |
| The JavaScript engine of the wasm guests (spec p4/11): kn-core's `engine/SOURCE` and `engine-provenance.yml` | Still two committed copies, `kn-core/crates/core-wasm/engine/` and `kn-sdk-web/packages/extension/engine/`. The `Wasm guests` job proves `kn-sdk-rust/crates/kn-js-engine` builds to its committed digest, and a `Guards` step fails unless each copy is that build. |

Every symlink is listed in `monorepo/symlinks.txt` (37 today).

**Symlink rule.** A symlink in the tree must resolve inside the repo, must not point at a
directory that contains a symlink, and is listed in `monorepo/symlinks.txt`. `scripts/symlinks.py
--check`, a `Guards` step, checks all three. The `One source per file` step of `Guards` (T6) fails on
any `scripts/vendor-*.sh` or `SOURCE` file outside `spikes/`. Symlinks need nothing on Craig's Mac
or on the Linux runners. Windows is unsupported for development today.

### D7 — CI: one workflow, affected-set jobs, one required check

`.github/workflows/ci.yml` runs on `pull_request`, `push: main`, `merge_group` (wired now; see D7.4)
and `workflow_dispatch`. Its jobs:

| Job | Pool | Runs when |
|---|---|---|
| `Changes` | `kelta-small` | always: computes the affected set (below) and each unit's input key (D7.6) |
| `Guards` | `kelta-small` | always, ~1 min: self-registration, SQL guard (allow `kn-sdk-rust/crates/kn-db`), one source per file (T6), the vendored JS engine is the SDK's build, symlink rule, CODEOWNERS generated and error-free (D11), actionlint, the timeout rule, the tooling unit tests |
| `Rust lint` | `kelta-large` | any affected Rust package: `fmt --check`, `clippy -D warnings` on the affected packages, `cargo deny check` (when a manifest or lock changed) |
| `Rust build` | `kelta-large` | any affected Rust tests: every package a shard tests, compiled once, into one `cargo nextest archive` per group |
| `Rust doc tests` | `kelta-large` | any affected Rust tests: the doc tests, which are not in the archive |
| `Rust tests (<shard>)` | `core`, `kn`: `kelta-large`; the others: `kelta-medium` (the group's `runner`) | below: each shard runs its tests from its group's archive |
| `SDK semver` | `kelta-large` | a `kn-sdk-rust/` package is affected: `cargo semver-checks` against the last `sdk-rust/v*` tag |
| `SDK mirror` | `sdk-mirror-check.yml` | a `kn-sdk-rust/` package is affected: the D13 export builds and tests standalone |
| `TypeScript` | `kelta-medium` | affected pnpm packages: `biome ci`, `typecheck`, `test`, `build`, route-literal check, `pnpm audit --prod --audit-level high` (on a lock change) |
| `Browser` | `kelta-medium` | affected packages with `test:browser` (Playwright image, as today) |
| `protocol` | `kelta-small` | `kn-protocol/**` changed: `pnpm --filter kn-protocol run check`, its generate-and-diff checks included |
| `acceptance` | `acceptance.yml` | `acceptance/**` changed: today's acceptance workflow (`verdict.mjs counts`, `tsc`) |
| `Wasm guests` | `kelta-medium` | the engine, its build script or the guest stubs (`kn-extension`, `kn-extension-stub`, `kn-extension-net`) changed: two builds, one digest, the committed engine. `Guards` checks every vendored engine copy against that digest, which replaces kn-core's `engine-provenance.yml` and `engine/SOURCE` |
| `Formula WASM` | `kelta-medium` | `core-formula-wasm` or `@kn/formula` affected: builds the WASM, runs the 365 vectors and diffs it against `kn-sdk-web/packages/formula/wasm/` (D6) |
| `CLI binaries` | `kelta-medium` | `kn-cli` affected: kn-cli's three Bun targets, the smokes and the darwin signature (p5/19 C21) |
| `GitHub stand-in`, `Clock provider` | `kelta-medium` | their directories (and `compose/postgres/**` for the clock) changed: their tests and image smokes; `Images` pushes them |
| `Images (Rust services)` | `kelta-medium` | `main` only, not on pull requests: the affected Rust services, compiled once and packaged one image each (D8) |
| `Image (<image>)` | `kelta-medium` matrix | `main` only, not on pull requests: each other image whose inputs are affected (D8) |
| `Re-tag unchanged images` | `kelta-small` | `push: main`, unless everything ran: every other image's previous `:<commit>` gets this commit's tag (D8) |
| `Quality Gate` | `kelta-small` | always: `needs` every job. A skipped job passes; a failed or cancelled job fails. |

The pools are the three shared ARC sizes (D7.3). `SDK mirror` and `acceptance` call reusable
workflows, which pick their own pools. Every job and step keeps a `timeout-minutes` (R11), and
every job narrows its token to `contents: read` except `Changes` (`actions: read`, for the pass
markers) and the image jobs (`packages: write`).

**D7.1 Affected set.** `scripts/affected.py` is Python, like the rest of kn-dev's tooling, with
unit tests (`scripts/test_affected.py`, run by `Guards`):

- **Input:** the changed paths, `git diff --name-only --no-renames <merge-base> HEAD`. The base is
  the PR's base commit, the merge group's base, or on `push: main` the previous main commit
  (`github.event.before`). A dispatch has no base, so everything runs.
- **Graph:** the workspace graphs, read from the manifests (the root `Cargo.toml` members and each
  crate's dependency tables; `pnpm-workspace.yaml` and each package's `workspace:` dependencies),
  so `Changes` needs no Rust or Node toolchain.
- **File map:** a small committed `monorepo/affects.toml` maps every path that is not inside a
  package. It has, first match winning:
  - `[everything]`: the root build inputs (`Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml`,
    `deny.toml`, `.config/**`, the root `package.json`, `pnpm-workspace.yaml`, `pnpm-lock.yaml`,
    `biome.json`, `.node-version`, `.github/workflows/ci.yml`, `.github/actions/**`,
    `scripts/affected.py`, `monorepo/affects.toml`, `monorepo/symlinks.txt`);
  - `Cargo.lock` is read by content, not matched: it affects the workspace crates whose locked
    package set (name, version, source, checksum and dependencies, for the crate and everything
    it reaches in the lock) differs between the merge base and head, plus their dependents, as a
    source change to those crates would. When either lock cannot be read, when there is no base
    (`--paths`, a dispatch) or when no crate moved, it is an `[everything]` path;
  - `[scoped.<job>]`: a job that reads only some root build inputs. An `[everything]` path runs it
    only if it is in the job's `reads`; a change that reaches one of its `cargo` crates through the
    Cargo graph runs it, a moved `Cargo.lock` included, and an unknown `Cargo.lock` always does. Two jobs are
    scoped. `apple` (`cargo = ["kn-ui-core-ffi"]`, `reads` `rust-toolchain.toml`, `.cargo/**`
    and the `pass-marker` action): the macOS runner is one machine, and a pnpm, nextest or map
    change never reaches the Swift build. It reads two files in part (`reads-part`), and a change to
    one runs it only when that part differs between the merge base and head: of `ci.yml`, the job's
    block and the workflow's `env`; of the root `Cargo.toml`, all but the member list, the dev and
    test profiles, and the workspace dependencies that neither `kn-ui-core-ffi` nor a workspace
    crate it reaches names. Comments do not count. A part that cannot be read, or no base, runs it. `migration` (`reads = []`, no `cargo`): the
    rehearsals take about 30 minutes, so only the migration's own files, listed in its `[[path]]`
    rule, run them, and the nightly (D7.5) catches what any other change broke (Craig, 2026-12-29);
  - `[nothing]`: prose and specs (`**/*.md`, `specs/**`, `docs/**`, `**/.claude/**`, `reports/**`,
    `inventory/**`, `samples/**`, …): no job but `Guards`;
  - `[[path]]` rules that map a non-package path to packages, jobs or images: for example
    `compose*.yaml` and `compose/**` affect `kn`, `kn-protocol/**` runs `protocol`, other
    `.github/**` runs `Guards` only, and `kn-core/metadata/**` affects `kn-core`.
  - An unmatched file inside an area (a top-level directory with packages) affects every package
    of that area; an unmatched root path affects everything.
- `affects.toml` also holds the test shards (`[groups.*]`, D7.2) and the image map (`[images.*]`,
  D8).

**Output:** the packages that own a changed file, plus all their reverse dependencies, as Rust `-p`
arguments grouped into test shards and pnpm `--filter` arguments, plus flags for the non-package
jobs (`protocol`, `acceptance`, `tooling`, `stand-in`, `clock`, `wasm-guests`, and `sdk` when a
`kn-sdk-rust/` package is affected), the images to rebuild, and why each other image is kept.

- **Symlink targets count as package files.** A change to a symlinked kn-protocol file is also a
  change at each link that points at it, so it affects every package that holds the link.
  `affected.py` resolves `monorepo/symlinks.txt` for this.
- **Fail-safe.** If the script fails, or there is no usable base, or the change touches an
  `[everything]` path, the output is "everything" (but for a `[scoped.<job>]` job, which the path
  must reach as above; an unmatched root path runs every job), and nothing is skipped.

nextest's `rdeps()` filterset is not enough on its own: it filters which tests run but still
compiles every test binary. `-p` limits compilation.

**D7.2 Keeping kn-core fast.** Today kn-core's `ci / Rust` takes 31–34 minutes wall time on one
8-CPU pod, cold, with no cache: the template's comment says "each run builds from a clean
target". The monorepo adds work: a kn-core change now also tests its reverse dependencies,
kn-identity, kn-notify and `kn`. Three measures keep that work fast:

1. **A shared compiler cache.** `sccache` with an S3 backend on the homelab's Garage, in a bucket
   `kn-ci-sccache` with a 14-day lifecycle. Third-party crates and unchanged workspace crates come
   from the cache. CI sets `CARGO_INCREMENTAL=0` and `CARGO_PROFILE_DEV_DEBUG=line-tables-only`.
   That shrinks objects, and the runner's work `emptyDir` is the binding limit (D7.3).
   - **Who reads and writes it.** Rust CI jobs only, on PRs and `main`.
   - **Release images never read it.** They build in Docker with the existing locked target cache
     (CLAUDE.md → Image cache integrity). A poisoned cache entry can make a test lie, but it cannot
     reach a shipped binary.
   - **Credentials.** The key is an org Actions secret scoped to kn-dev.
2. **Sharding by package group, then by partition.** The `Rust tests` matrix is built from the
   affected set:
   - one shard per affected group: `core`, `identity`, `edge`, `notify`, `sdk`, `kn`;
   - `core` and `kn` further split with `cargo nextest run --partition hash:<k>/<n>`: `core` n=6,
     `kn` n=2. `core` began at n=3; on 2026-12-23 its shards took 25–29 minutes, each at its
     8-test cap throughout, past the target below, so it doubled. Each partition first runs the group's `warm_filter`: the
     tests that build the fixtures' template databases, which its other tests would queue behind.

   **As built, the shards compile once.** The `Rust build` job builds one `cargo nextest archive`
   of every package a shard tests, and each shard runs its own `package(...)` filter and partition
   from that archive, unpacked once per shard. `Rust doc tests` builds the doc tests beside it. With the cache, compiling is
   mostly linking. Each group's `postgres` and `nats` test services are set per shard in
   `affects.toml`'s `[groups.*]`, as the old repo's CI started them.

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

**D7.3 Runner capacity and disk (homelab-argo).** The draft planned to grow the `kn-rust` scale
set (`maxRunners` 8 → 12, work `emptyDir` 15 Gi → 30 Gi, `ephemeral-storage` limit 20 Gi → 40 Gi).
That homelab-argo change landed, and then the `kn`, `kn-rust` and the other kelta-io sets were
replaced on 2026-11-16 by three shared size classes for every kelta-io job, Java and Rust alike
(runner group `kelta`; homelab-argo `arc/values/kelta-*.yaml`, `arc/README.md`):

| Size | `maxRunners` | CPU request / limit | Memory request / limit | `ephemeral-storage` request / limit | work `emptyDir` |
|---|---|---|---|---|---|
| `kelta-small` | 24 | 0.5 / 4 | 1 Gi / 4 Gi | 2 Gi / 10 Gi | 8 Gi |
| `kelta-medium` | 16 | 2 / 8 | 4 Gi / 10 Gi | 5 Gi / 30 Gi | 25 Gi |
| `kelta-large` | 10 | 6 / 10 | 12 Gi / 24 Gi | 30 Gi / 80 Gi | 50 Gi |

`ci.yml` runs `Changes`, `Guards`, `protocol`, `Re-tag unchanged images` and `Quality Gate` on
`kelta-small`; `TypeScript`, `Browser`, `Wasm guests`, `Formula WASM`, `CLI binaries`, the stand-in,
the clock and the image builds on `kelta-medium`; and every Rust compile or test job (`Rust lint`,
`Rust build`, `Rust doc tests`, the `core` and `kn` shards of `Rust tests`, `SDK semver`) on
`kelta-large`; the other `Rust tests` shards take `kelta-medium`. A
`kn-core/crates/core-authz` change starts 10 shards (core×6, identity, notify, kn×2; `affected.py
--paths`), after lint, build and doc tests: the 10 `kelta-large` runners are shared with
kelta-io/kelta's jobs and the gate.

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

- every Rust test of the workspace, the `#[ignore]`d ones too (`--run-ignored all`), in `ci.yml`'s
  shards;
- `pnpm -r test` and `test:browser`;
- the migration rehearsals (`migration-acceptance.yml`), which `ci.yml` runs only for the
  migration's own files (D7.1).

The SDK mirror export is not part of it: `ci.yml`'s `SDK mirror` job runs it whenever the SDK is
affected (D13). A unit whose inputs have not moved since a nightly passed it is skipped (D7.6).
It replaces the three nightlies. Its `nightly / Quality Gate` is not required, as today. kn-identity's
OpenID conformance run stays a scheduled workflow of its own (`identity-conformance.yml`), and kn-core's
two manual diagnostics become `kn-core-generated-contracts.yml` and `kn-core-postgres-diagnostics.yml`.
The SDK web release check runs on `sdk-web/v*` tags (`sdk-web-release-check.yml`) and installs
`pnpm pack` tarballs, since `workspace:*` cannot be installed by git path.

**D7.6 Pass markers.** A run that may skip work (a `push: main`, the nightly) skips a unit that
already passed at the same inputs:

- **Units.** Each Rust test shard, `Rust lint`, `TypeScript`, `Browser` and `Apple`. Apple's key
  hashes the files that select its job. In every key `Cargo.lock` counts as the packages it
  resolves for the unit's crates (Apple's: its `cargo` crates), not as the file.
- **Input key.** `affected.py --markers` hashes, for each unit, every tracked file (path and blob
  id) whose change would select one of the unit's packages, so the packages, their workspace
  dependencies, the files they read through links or `[[path]]` rules and every `[everything]`
  input, plus the unit's own definition. The key moves with those inputs only.
- **The marker.** A unit that passes uploads an artifact `ci-pass-<key>` (the composite action
  `.github/actions/pass-marker`, kept 30 days). Every `ci.yml` run uploads markers, pull requests
  too. The nightly's keys carry the prefix `nightly-` (`--key-prefix`), so a PR's pass never
  skips a nightly unit, whose run includes the ignored tests.
- **The skip.** On a `push: main` the `Changes` job computes the keys, looks up each
  `ci-pass-<key>` artifact with the Actions API, and counts only unexpired ones uploaded by a run
  of a branch of this repository (`workflow_run.head_repository_id`): a fork's run cannot vouch
  for main. It passes the found keys to `affected.py --passed`, which drops those units. The
  nightly's `Plan` job does the same with its `nightly-` keys. Pull requests always run what they
  affect.

**The org templates stay.** `rust-ci.yml` and `ts-ci.yml` stay at their paths for kn-billing and
future module repos. Their `KN_DEPLOY_KEYS` input stays: an external module still needs a key to
read a private mirror. `ci-template-selftest.yml` stays. The monorepo's workflows (`ci.yml`, `nightly.yml`,
`sdk-mirror-check.yml`, `sdk-release.yml` and the diagnostics) share their setup through composite
actions under `.github/actions/` (`rust-setup`, `test-services`, `test-services-stop`,
`pass-marker`). The two templates keep their own steps; they do not use these actions.

**D7.7 The gate.** `gate.yml` and `scripts/gate.sh` are unchanged in shape. They already run the
tests of the commit they run from. They now also run the images of `distribution.yaml`'s
`platform.commit`, which `gate.sh` requires to be that commit or an ancestor of it (D8). A push that
changes `distribution.yaml` still triggers the gate. The gate phase may be at or below the
distribution's phase, never above: an earlier phase's list still holds on a later pin, but a later
list would run cases the pinned images were never built for (`gate.sh`'s `phase_matches`,
`distribution.py`'s `check_gate_phase` in `stack-files`).

### D8 — Releases: a platform version is one commit plus its image digests

- **Images.**
  - **Names are kept:** `kn`, `kn-core`, `kn-identity`, `kn-edge`, `kn-notify`, `kn-shell`,
    `kn-cli`, `kn-conformance`, `kn-module-stub`, `kn-github-stand-in`, `kn-postgres-clock` (built
    from `clock-provider/`). Compose files and staging name them. `affects.toml`'s `[images.*]`
    lists each one with its Dockerfile, its package (Rust or pnpm) and, for the stand-in and the
    clock, its own build context; every other image builds with the repo root as context (D10).
  - **On every `push: main`** (and a dispatch on main), CI builds each image whose inputs are
    affected (D7.1: its package is affected, a `[[path]]` rule names it, or its Dockerfile or
    `.dockerignore` changed) and pushes `:<commit>`.
  - **The Rust services build together** (2026-12-29): the eight images marked `service = true` in
    `affects.toml` share almost all of their crates, and a job each compiled `kn-core` six times
    over. `Images (Rust services)` compiles the affected binaries in one Cargo run (the `build`
    target of `kn/Dockerfile`, `BINS`), then packages each with its own Dockerfile, whose `build`
    stage it replaces with the compiled binaries (`--build-context`), starts it once (`--help`) and
    pushes it. A compile error keeps back all of them; a packaging or push error, only its own
    image. Each Dockerfile still builds alone, for compose and local use. Every other image has an
    `Image (<image>)` matrix job.
  - **An image whose inputs did not change is not rebuilt.** The `Re-tag unchanged images` job
    gives its previous main commit's `:<commit>` the new `:<commit>` too (`docker buildx
    imagetools create`), so **every main commit has a complete image set**, and `affected.py`
    records why each image was kept. It fails if the previous tag is missing.
  - **Labels.** `org.opencontainers.image.revision` is the commit an image was **built** from,
    `.source` is `https://github.com/kelta-io/kn-dev`. A re-tagged image keeps its build revision
    label, and the distribution records both (below).
  - **Pull requests** build no images. Main proves every Dockerfile, as kn-core's CI already does.
- **Main binaries** (2026-12-29): the newest green main commit's `kn` and `kelta` commands, as GitHub
  prereleases of kn-dev, for a machine that runs no container.

  | Release (and tag) | Archives, with `SHA256SUMS` |
  |---|---|
  | `kn/main` | `kn-linux-x64.tar.gz`, `kn-darwin-arm64.tar.gz` |
  | `kn-cli/main` | `kelta-linux-x64.tar.gz`, `kelta-linux-arm64.tar.gz`, `kelta-darwin-arm64.tar.gz` |

  - **One rolling prerelease per product**, replaced in place: main takes 10–20 commits a day, so a
    release each would bury the platform's. The download URLs never change; the notes name the
    commit. A pinned build is a platform release's image.
  - **A workflow of its own**, `main-binaries.yml`, started by a green `ci` run of a push to main.
    Not a job of `ci.yml`, even outside the gate: `staging-deploy.yml` waits for the whole `ci` run
    and its success, so a slow, replaced or offline Mac there would hold staging back.
  - **Compared with the published commit**, not the previous main commit: a product is published
    when `affected.py` finds its image affected since the commit its notes name. A build that failed
    or was replaced in the queue is caught up by the next run, and an older run publishes nothing.
  - **Nothing is built twice.** The Linux `kn` and every `kelta` are the files of the commit's own
    images. Only the darwin-arm64 `kn` is a new build (`kn for macOS`); `Publish kn` waits for it,
    `Publish kn-cli` does not.
  - **The Mac.** kn-dev's Mac Studio runs a second runner, label `kelta-macos-release`, as its own
    non-admin user. The build takes half the cores at low priority and keeps its Rust target
    directory between runs. One build runs at a time: a newer commit replaces a waiting one and
    never cancels a running one.
  - **Trust: only main's commits build there, and a published binary is never built on
    `kelta-macos`**, which runs pull requests' code. Our workflow files enforce the label, not
    GitHub: a repo runner takes any job that names it. `.github/` is a security path (D11), so naming
    the label elsewhere needs Craig's review to merge, but a pull request's own run uses its own
    workflow files before any review.
  - **Not notarized.** The macOS binaries carry an ad-hoc signature; one downloaded by a browser is
    quarantined, one downloaded by `curl` or `gh` runs.
  - `kelta update` and `install.sh` are unchanged: they take the build their platform serves.
- **`distribution.yaml` becomes** (written by `distribution.py pin`, never by hand):

  ```yaml
  schema: 2
  phase: 5
  name: phase-5
  platform: {commit: <kn-dev main sha>, version: 2026.11.1}   # version only on a release
  images:                                                    # every image of affects.toml
    kn-core: {digest: sha256:…, builtFrom: <sha>}            # builtFrom ≤ commit, same inputs
    kn-cli:  {digest: sha256:…, builtFrom: <sha>, files: {linux-x64: {sha256: …, size: …}, …}}
    …
  modules:                                                  # out-of-tree modules the stacks run
    kn-billing: {repo: kelta-io/kn-billing, tag: v0.2.1, commit: …, digest: sha256:…}
  infrastructure: {postgres: <image@digest>, nats: …, mailpit: …, github-stand-in: …, …}
  gate: {playwright: <image@digest>}
  ```

  - `services[]`, `libraries[]`, `gate.nodeSdk` (D9) and `candidate.*` go.
  - `phase` and `infrastructure` stay as they are: `infrastructure` holds the compose files'
    literal images, each `image@digest`.
  - kn-cli's entry keeps its `files` (spec p5/19 C23), each target binary by `{sha256, size}`.
  - **Out-of-tree modules keep today's pinning**, by tag, peeled commit and digest. kn-billing is
    one. `check` also verifies that each module builds on `kn-sdk-rust` only by a released mirror
    tag (D9), never a commit. This is the one place tag peeling survives.
  - The schema `schemas/distribution.schema.json` changes. A file is the current form when it
    has `platform`, `schema: 2` or `phase ≥ 5`. The old form (schema 1, phases 1–4: `services`,
    `libraries`) stays readable for history (`reports/p*-gate.json` reference old distributions):
    `env`, `get` and `stack-files` read it, `pin` writes the current form, and `check` refuses
    the old one.
- **`distribution.py` keeps:**
  - `pin`: the newest first-parent `main` commit whose `:<commit>` exists for every image;
    `--commit` overrides; `--phase N` (and `--name`); `--module NAME=TAG`; `--version`, which
    `release.yml` uses. `builtFrom` is each image's revision label;
  - `check`: schema; every image of `affects.toml` and no other; each digest equals `:<commit>`;
    each source label is kn-dev and each revision label is `builtFrom`; each `builtFrom` is
    `platform.commit` or an ancestor of it with none of the image's inputs changed between them,
    re-run through `affected.py`; kn-cli's served files; each module's tag, commit, digest and SDK
    pin; compose images and image variables; the Playwright pin; the conformance probe's copy of
    kn-notify's manifest version;
  - `env`, `get`, `stack-files` and phase selection;
  - the OCI verifier (`candidate_images.py`, `candidate_registry.py`), renamed
    `scripts/oci_verify.py`.
- **`distribution.py` drops:**
  - library discovery and tag peeling, the one-tag-per-library rule, and the check that a service
    links one tag of another;
  - `kn/Cargo.toml`/`Cargo.lock` reads at the kn commit;
  - the component catalog and setup copy skew checks (D6);
  - the Image-job log fallback for digests: registry access is `GHCR_TOKEN` or `GITHUB_TOKEN`,
    else `gh auth token`, and there is no CI-log fallback;
  - candidate mode, which follows below.
- **Repository access.** `distribution.yml` and `gate.yml` run `check` with the job's own token
  (`packages: read`) plus two read-only deploy keys, `KN_BILLING_DEPLOY_KEY` (kn-billing) and
  `KN_SDK_RUST_DEPLOY_KEY` (the kn-sdk-rust mirror). `KN_DISTRIBUTION_REPO` and
  `KN_IMAGE_TAG_PREFIX` point the tool at another repository and tag prefix (the rehearsal's
  `rehearsal-`).
- **The p2/39 candidate machinery is retired.** Every main commit already is a source candidate:
  one source graph, its CI on that commit and its images built from it. These go:
  - `candidate_sources.py`, `candidate_metadata.py`, `candidate_ci.py`, `candidate_actions.py`,
    `candidate_artifacts.py`, `candidate_node.py`, `candidate_formula.py`;
  - `source-candidate.yml`, `source-verification.yml`;
  - `.github/actions/verify-candidate-source` and `publish-candidate`;
  - the `candidates/` files, which are kept in git history.
  `candidates/evidence/` is history and moved to `reports/candidates-evidence/`.
- **Platform releases.**
  - `release.yml` (`workflow_dispatch`, `main` only) takes a commit whose `distribution.yaml` gate
    passed.
  - It requires a successful `gate.yml` push run on that very commit, and a commit that is not
    already a platform release.
  - It tags `platform/v<YYYY>.<M>.<n>`, the n-th platform of the month, for example
    `platform/v2026.11.1`. The month has no leading zero. That is CalVer: a platform is a dated
    set, and nobody does semver arithmetic on it.
  - It adds `:platform-v2026.11.1` to every image `distribution.yaml` pins, by digest (`crane
    tag`), and opens the PR that writes `platform.version` into `distribution.yaml`
    (`distribution.py pin --version`).
  - The `phase-N` tags stay as they are.
- **Gone:** per-service versions and tags (kn-core `v0.57.0` etc.), `pin-only.sh` and its rule 10
  exception, the batched kn-core release ritual (memory `kn-core-batched-releases`) and Renovate for
  internal packages.

### D9 — The module SDK is still released, versioned and tagged

External authors (R5) keep a stable, versioned SDK:

- **Rust.** `sdk-release.yml` (`workflow_dispatch`, main only, inputs `sdk` and `version`) is
  dispatched twice with the same inputs:
  1. while main's SDK is at another version, it opens the PR that bumps every
     `kn-sdk-rust/crates/*` `version` (`scripts/sdk_version.py bump`) and stops;
  2. once that PR is merged, it runs `semver-checks` against the last `sdk-rust/v*` tag (the
     imported `kn-sdk-rust/v*` tags before the first one);
  3. tags kn-dev `sdk-rust/v<version>`;
  4. runs the mirror export (D13) and pushes the mirror commit and tag `v<version>` to
     `kelta-io/kn-sdk-rust`;
  5. pushes the `kn-conformance` and `kn-module-stub` images as `:<version>`.

  Module repos keep `git = "https://github.com/kelta-io/kn-sdk-rust", tag = "vX"`. Their manifests
  and lockfiles see no change in shape.
- **Web.** `sdk-release.yml` with `sdk: web`, dispatched twice the same way:
  1. opens the PR that bumps `kn-sdk-web/packages/*` versions;
  2. after merge, runs the release check (`sdk-web-release-check.yml`'s, here before the tag: a tag
     the job's token pushes triggers no workflow) and tags `sdk-web/v<version>`;
  3. exports to `kelta-io/kn-sdk-web` with `workspace:*` rewritten to the exact versions
     (`pnpm pack` semantics) and tags `v<version>` there.

  Consumers outside the monorepo use `git+ssh://…kn-sdk-web.git#v<version>&path:/packages/<p>`,
  as kn-shell does today.

  `gate.nodeSdk`'s installed-package probe stays in the gate. The gate host builds and packs
  `@kn/sdk`'s Node package from its own checkout (`scripts/node_sdk_bundle.py`), after proving the
  SDK's inputs did not change between `platform.commit` and that checkout. The runner revalidates
  the bundle and installs it with no GitHub access (`scripts/node_sdk_probe.py`). It no longer
  needs a cross-repo artifact.
- **Unreleased SDK changes** are used immediately by the platform in the same commit. That is the
  point of the move. Releasing an SDK is needed only for external modules.

### D10 — Dockerfiles: repo-root context, no SSH, no tokens

- **Context.** Each service's Dockerfile keeps its path (`kn-core/Dockerfile`, …) but builds with
  context `.`, the repo root, and a `.dockerignore` per image (`<Dockerfile>.dockerignore`, a
  BuildKit feature) that admits only that image's inputs. `affects.toml` counts the Dockerfile and
  its `.dockerignore` as the image's inputs, beside its package. No test compares a
  `.dockerignore` with the package graph yet. The stand-in and the clock keep their own
  directories as context.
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
      "required_status_checks": [{"context": "Quality Gate", "integration_id": 15368}] }} ] }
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
- **The check's name is `Quality Gate`,** the job name GitHub reports for `ci.yml`'s job: a
  workflow's own jobs report without the `ci / ` prefix that a reusable-workflow caller's jobs
  had. `acceptance / Quality Gate` folds into it (D7).
- The live ruleset (`gh api repos/kelta-io/kn-dev/rulesets/<id>`, read 2026-11-16) matches the
  JSON above. GitHub also returns parameters the JSON does not set: `required_reviewers: []`,
  `require_extra_approval_for_unattributed_changes: true`, `do_not_enforce_on_create: false` and a
  disabled `dismissal_restriction`.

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

New: the sccache S3 key (D7.2) and the `kelta-agents` App key, which lives only on the agent machines
(worker-01 and Craig's Mac, `~/.config/kelta-agents/`, mode 0600) and is never a repo secret.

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

> **Amended 2026-12-08 (Craig):** kn-dev itself goes public, with its full history, under
> Apache-2.0 (RZWare LLC), the license of every part. The SDK mirrors below stay: out-of-tree
> modules build on their release tags.

- **Export.** `scripts/monorepo/export.sh <area> <out>` (`<area>` is `kn-sdk-rust` or
  `kn-sdk-web`) writes `git archive` of `<area>/` at `KN_EXPORT_REF` (default `HEAD`), with every
  symlink of `monorepo/symlinks.txt` dereferenced (`scripts/monorepo/export.py`). It adds the
  area's standalone root files, from templates in `<area>/mirror/`:
  - **kn-sdk-rust:** `Cargo.toml` (`mirror/Cargo.toml.in` plus the SDK subset of the root
    `[workspace.dependencies]`), the root `rust-toolchain.toml`, `.config/nextest.toml`, and
    `Cargo.lock`, the root lock trimmed by Cargo to the SDK, so the mirror builds the versions
    the monorepo tested;
  - **kn-sdk-web:** a copy of `kn-protocol/packages/protocol` (`@kn/sdk` imports
    `@kn/protocol`), every `workspace:` range rewritten to the exact version (`pnpm pack`
    semantics), `pnpm-workspace.yaml`, `.node-version` and a freshly resolved `pnpm-lock.yaml`;
  - **both:** a README (`mirror/README.md`, "Mirror of kelta-io/kn-dev …; open issues and pull
    requests on kn-dev", above the area's own README), the area's own `LICENSE`, and
    `.github/CODEOWNERS` and `.gitignore` from `mirror/`.
  - It then runs the area's tests in that tree (`KN_EXPORT_TEST`: `full`, the default; `check`;
    `none`). The Rust tree runs nextest and the doc tests; the web tree runs `typecheck` and `test`.
  - **The web export needs the full history and tags.** Its tests read release history (catalog
    versions, the packed SDK's commit), so the export builds a throwaway git history: the latest
    `sdk-web/v*` tag's tree (else the imported `kn-sdk-web/v*`), tagged `v<version>`, then the new
    tree. In a shallow checkout it stops with an error, so every job that runs it checks out with
    `fetch-depth: 0`.
  - When `<out>` is a clone of the mirror, its tracked files are replaced by the tree and committed
    as `mirror: kn-dev@<sha>`, so the mirror has a linear release history of its own. The first
    mirror commits continued the existing kn-sdk-rust and kn-sdk-web history, so their old tags
    stay. Tagging and pushing is `sdk-release.yml`'s (D9).
- **The check.** `sdk-mirror-check.yml`, called as `ci.yml`'s `SDK mirror` job, exports and tests
  each tree on every change that affects the SDK, and pushes nothing.
- **The release push.** `sdk-release.yml` pushes the mirror commit and tag `v<version>` with
  `KN_SDK_MIRROR_TOKEN`, a fine-grained token with contents write on the two mirrors only, and
  pushes kn-dev's own `sdk-<sdk>/v<version>` tag with the job's `GITHUB_TOKEN`. The kn-dev tag is
  on the commit the run checked out. **A release fails if `main` moves during the run:**
  `GITHUB_TOKEN` cannot create a tag whose commit differs from `main` in workflow files. Dispatch
  it again on the new `main`.
- **Mirror rulesets.** Each mirror's `protect-main` ruleset has only `deletion` and
  `non_fast_forward`: no required check and no review, so the release token can push the mirror
  commit straight to `main`, and nobody can rewrite it.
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
| The separate `acceptance / Quality Gate` required check | folded into `Quality Gate` |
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
| T9 | `affected.py` unit tests: a docs path → nothing; `kn-sdk-rust/crates/kn-db` → sdk, core, identity, edge, notify, kn; a symlinked `kn-protocol/modules/…` file → its readers; a root file → everything (Apple only on a root input it reads); `Cargo.lock` → the crates whose locked packages moved, everything when unknown; script failure → everything; a passed Apple is skipped | `scripts/test_affected.py` |
| T10 | Timing table for the four D7.2 cases, from rehearsal and the first week | spec §M step 2 note, PR |
| T11 | Every image `:<cut-over commit>` exists, each `.source` label is kn-dev, and each `.revision` is an ancestor with no input change | `distribution.py check` on the new-form `distribution.yaml`: passed 2026-11-16. `check` reported "distribution.yaml matches kn-dev, the registries and the stacks" on the phase-5 pin (#609). |
| T12 | **The gate passes** on the cut-over distribution, both topologies (Q5) | `gate.yml`: recorded as information, 2026-11-17. Craig closed step 7 without a passing gate. Run 44020797443 (phase 4, `bfd00863`) was compared case by case with Phase 4's last run, 43779487588. Both runs list the same 2261 cases. all-in-one: 2338 of 2386 passed (was 2234 of 2451). split: 2335 of 2388 passed (was 2231 of 2453). The 171 module conformance cases that did not run before now pass. 27 (all-in-one) and 30 (split) failures are the same as before. One new failure was caused by the move: `acceptance/authz/runtime-faults.sh` expected split images labelled with the old kn-core and kn-edge sources, so `kn-authz-runtime` wrote no results. It now expects kn-dev. Five new failures passed in the other topology, so they are not move-related: audit sign-in flood and rollup delete (all-in-one); packages-page destructive plan, isolated UI `DATABASE_BUSY` and theme save (split). |
| T13 | Staging rolls to the cut-over distribution and `config-staging.yml`'s drift check is clean | homelab-argo, `config-staging.yml`: passed 2026-11-16. `config-staging.yml` run 44013882475 on main was green (plan, apply and drift); staging runs distribution `f3f1201` (platform `133c7d5`). It took homelab-argo #556–#559 and kn-dev #618–#622. |
| T14 | Ruleset: the App's scratch PR on `kn-identity/` gets the label `security`, has its auto-merge turned off, stays blocked with green checks, then merges after Craig's approval. A `specs/`-only scratch PR auto-merges with no review. | §M step 3: passed 2026-11-16. #600 (security path) was labelled, its auto-merge turned off, and it merged after approval; the label job needed `contents: write`. #601 (`specs/` only) was blocked by `require_last_push_approval` until that rule went off. |
| T15 | CODEOWNERS equals the generated file, the errors API is empty, and every path matches a file | `Guards` job |
| T16 | The SDK mirror export builds and tests standalone, and kn-billing's CI is green on the first mirror tag | `SDK mirror` job; kn-billing PR: passed 2026-11-17. The first mirror releases are sdk-rust `v0.40.0` and sdk-web `v0.12.0`. kn-billing#9 re-pinned to sdk-rust `v0.40.0`, and its CI and Conformance are green on main, as is its `v0.2.2` tag's CI. |
| T17 | The listed secrets and deploy keys are gone (`gh secret list`, `gh api …/keys`) | §M step 9 checklist: passed 2026-11-17, after Craig's yes. The listed secrets and deploy keys are gone from kn-dev and the old repos. kn-sdk-rust keeps the kn-billing CI and kn-dev SDK mirror deploy keys, and kn-billing keeps its own key and secret. `allow_auto_merge` is off on every old repo. |
| T18 | The darwin-arm64 `kn` builds with only rustup and the Command Line Tools, starts, is signed and links only system libraries | `main-binaries.yml`, `kn for macOS` job |
| T19 | A run after a green main `ci` publishes `kn/main` and `kn-cli/main`; each archive matches `SHA256SUMS`, and the notes name the commit | the first `main-binaries.yml` run after the merge |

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
