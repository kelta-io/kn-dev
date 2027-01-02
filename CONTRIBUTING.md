# Contributing to Kelta Next

Thanks for your interest. This file covers how to set up a checkout, how changes are made here,
and what a pull request needs. The engineering rules every change follows are in
[`CLAUDE.md`](CLAUDE.md); read its "Critical rules" before your first change.

By taking part you agree to follow the [Code of Conduct](CODE_OF_CONDUCT.md).

## Before you start

- **Bugs**: open an issue with the bug template. Include the commit, the topology (all-in-one
  `kn` or split) and the smallest steps that reproduce it.
- **Features and design changes**: open an issue first. Work here is planned as slices, each with
  a spec in [`specs/`](specs/) written before the code (see "How work is done" below), so a
  feature usually starts as a spec, not a pull request.
- **Security issues**: never in a public issue. See [SECURITY.md](SECURITY.md).
- Small fixes (typos, docs, an obvious bug with a test) can go straight to a pull request.

## Setting up

| Tool | Version | Used for |
|---|---|---|
| Rust | pinned in [`rust-toolchain.toml`](rust-toolchain.toml) (rustup installs it) | every service and SDK crate |
| Node.js | [`.node-version`](.node-version) | the web packages, the shell, the acceptance suites |
| pnpm | `packageManager` in [`package.json`](package.json) (`corepack enable`) | the pnpm workspace |
| Bun | [`.bun-version`](.bun-version) | the `kelta` CLI (`kn-cli/`) |
| Docker with Compose v2 | recent | the stacks, and tests that start Postgres or NATS |
| Python | 3.12 or newer | `scripts/` and the gate tooling |
| `cargo-nextest`, `cargo-deny` | recent | running the Rust tests, checking dependencies |

The repository is large. A blobless clone keeps it quick:

```bash
git clone --filter=blob:none https://github.com/kelta-io/kn-dev.git
```

```bash
corepack enable
pnpm install
```

## Running the platform

| You want | Run |
|---|---|
| To see Kelta Next, or to work on something that talks to it | `./dev`: the published version nearest to your checkout, in less than a minute once it is downloaded |
| To work on `kn` or the shell | `scripts/dev-native.sh`: builds `kn` on your computer, a few minutes at most after a change, and prints the command that serves the shell with live reload |
| To try your checkout as the images that ship | `./dev --build`: about 20 minutes the first time |

All three are one stack with one database: the same ports, data and admin. Each linked git worktree
has its own. Details: [`.claude/docs/stacks.md`](.claude/docs/stacks.md).

## Building and testing

There is one Cargo workspace and one pnpm workspace at the root. Build and test one crate at a
time with `-p`: a whole-workspace `target/` is very large.

```bash
cargo build -p kn
```

```bash
cargo nextest run -p kn-core -j 2
```

```bash
cargo clippy --locked --all-targets -p kn-core -- -D warnings
```

```bash
cargo fmt --all --check
```

```bash
pnpm -r --if-present test
```

```bash
pnpm lint
```

Each component's `CLAUDE.md` lists its own test commands, and which tests need Docker.
To see which packages and CI jobs a change affects:

```bash
python3 scripts/affected.py --base origin/main
```

Before pushing a change to `kn-core/`, run `kn-core/scripts/precheck.sh`: it catches stale
generated files and snapshots in minutes instead of after a full CI run
([`.claude/docs/ci.md`](.claude/docs/ci.md) → Before every push).

The black-box suites in [`acceptance/`](acceptance/) run against a compose stack; each suite's
`README.md` says which stack and how ([`.claude/docs/acceptance.md`](.claude/docs/acceptance.md)).

## How work is done

1. **A spec comes first.** Each slice of work has a spec in `specs/<phase>/<slice>.md`, from
   [`specs/_template.md`](specs/_template.md): the jobs it does, its rules, its design calls and
   its test map. A change that alters behavior updates its spec in the same pull request.
2. **Contracts first.** An interface between services, modules or clients is OpenAPI or JSON
   Schema in [`kn-protocol/`](kn-protocol/) before code; Rust and TypeScript types are generated
   from it.
3. **Every rule has a test.** Black-box rules in `acceptance/`, internal rules as unit tests
   beside the code.
4. **Docs in the same pull request**: the component's `CLAUDE.md` or `docs/`, the spec's status
   line, the inventory rows the change completes. Follow the [documentation workflow](docs/documentation-workflow.md).

Much of the code here is written by AI coding agents from these specs. The same rules apply
whoever, or whatever, writes a change.

## Pull requests

- Branch from a current `main`: `feature/…`, `fix/…`, `chore/…` or `docs/…`.
- Use [Conventional Commits](https://www.conventionalcommits.org/):
  `<type>(<scope>): <description>`, where the scope is usually the directory, e.g.
  `fix(kn-edge): …`.
- One change is one pull request, across every directory it touches: a contract, its generated
  types and their consumers land together.
- Fill in the pull request template: what changed, why, and how it was tested.
- **CI**: one required check, `Quality Gate`, runs only the jobs your change affects. CI runs on
  the project's own runners, so a maintainer approves the workflow run of a pull request from a
  fork before it starts.
- **Security paths**: a change under a path listed in
  [`.github/security-paths.yaml`](.github/security-paths.yaml) (identity, the edge,
  authorization, the vault, CI, and more) needs a code owner's review before it merges.

## License of contributions

Kelta Next is licensed under the [Apache License 2.0](LICENSE). Unless you state otherwise, any
contribution you submit for inclusion is licensed under the same terms, without any additional
terms or conditions (Apache-2.0, section 5).
