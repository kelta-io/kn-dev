# `distribution.yaml` and releases

Part of the kn-dev agent guide ([`CLAUDE.md`](../../CLAUDE.md)). If this file and the code disagree,
trust the code and fix this file in the same PR.

## `distribution.yaml`

`distribution.yaml` is one releasable platform (spec p1/12; spec ops/monorepo D8): **one kn-dev
commit plus its image digests**. Schema: `schemas/distribution.schema.json`. Only the tool writes
it, and a pin is a kn-dev PR.

```yaml
schema: 2
phase: 5
name: phase-5
platform: {commit: <kn-dev main sha>, version: 2026.11.1}   # version only on a release
images:   {kn-core: {digest: sha256:…, builtFrom: <sha>}, …}  # every image of monorepo/affects.toml
modules:  {kn-billing: {repo: kelta-io/kn-billing, tag: v0.2.1, commit: …, digest: sha256:…},
           kn-alerting-previous: {repo: kelta-io/kn-alerting, tag: v0.1.0, …}, …}
infrastructure: {postgres: <image@digest>, …}                 # the compose files' literal images
gate:     {playwright: <image@digest>}
```

- **`images`** holds every image `monorepo/affects.toml` lists (`[images.*]`), each by digest of
  `ghcr.io/kelta-io/<image>:<platform.commit>`. `builtFrom` is the commit the image was built from
  (its `org.opencontainers.image.revision` label): `platform.commit` itself, or an earlier main
  commit whose image CI re-tagged because none of its inputs changed.
- **kn-cli's `files`** (spec p5/19 C23): the `kn-cli` image also pins each target's binary
  (`darwin-arm64`, `linux-arm64`, `linux-x64`) by `{sha256, size}`, read from the image's
  `/cli/manifest.json`.
- **`modules`** are the out-of-tree modules the stacks run (kn-billing; from phase 6 kn-alerting,
  kn-alerting-previous and kn-support, spec p6/11 C7): by tag, peeled commit and image digest. A
  module builds on kn-sdk-rust only by a released tag of the mirror `kelta-io/kn-sdk-rust`.
  - The **key** is the stacks' image variable (`KN_ALERTING_PREVIOUS_IMAGE` →
    `kn-alerting-previous`); the **image** is `ghcr.io/<repo>`. So two keys may share a repo:
    `kn-alerting-previous` is kn-alerting at the tag before the pinned one, which the gate's
    upgrade case installs first.
  - `pin` takes a new key's repo from the current file, else `kelta-io/<key>` with a trailing
    `-previous` removed (`kn-alerting-previous` → `kelta-io/kn-alerting`).
- **`infrastructure`** holds the compose files' literal third-party images, and `gate.playwright`
  the Playwright image every suite of `acceptance/` pins. The suites are the kn-dev commit's own
  `acceptance/`: nothing to pin.
- **History.** The multi-repository form (schema 1, phases 1–4: `services`, `libraries`) is
  history: `reports/p*-gate.json` name distributions of it. `env`, `get` and `stack-files` read
  it; `pin` writes the current form; `check` refuses the old one.

## `scripts/distribution.py`

Python 3.12, PyYAML and jsonschema (CI: `scripts/requirements-distribution.txt`). Run it from the
kn-dev root; every command takes `--file` (default `distribution.yaml`).

- `python3 scripts/distribution.py pin [--commit SHA] [--phase N] [--module NAME=TAG]... [--name
  NAME] [--version V]` writes the file. The commit is `--commit`, else the newest first-parent
  commit of `main` whose `:<commit>` exists for every image (CI pushes a complete set on every main
  push). `--phase N` (spec p3/16 C5) writes `phase: N` and `name: phase-N` (unless `--name`) and
  takes the infrastructure and module images from phase N's compose files (`--phase 6`: the
  Phase 6 overlays' kn-alerting, kn-alerting-previous and kn-support, and MinIO; `--phase 9`: Pebble
  and `pebble-challtestsrv` as `pebble` and `dns-stand-in` from `compose/pebble.yaml`, kn-billing's
  node-plans tag, and every Phase 6 module's tag, which it refuses to leave out unless a Phase 6 pin
  came first, spec p9/14 C6); without it the file keeps its phase. A module's tag is `--module NAME=TAG`, else the current file's. `--version`
  writes `platform.version` (`release.yml` does).
- `python3 scripts/distribution.py check` fails when:
  - the file breaks the schema, or an image is missing from or unknown to `affects.toml`;
  - `<image>:<commit>` does not resolve to the pinned digest, its source label is not kn-dev, or
    its revision label is not `builtFrom`;
  - `builtFrom` is not `platform.commit` or an ancestor of it with none of the image's inputs
    changed in between (`scripts/affected.py`);
  - kn-cli's served files differ from the pin;
  - a module's tag does not peel to its commit, its image to its digest, or it builds against
    kn-sdk-rust other than by a released mirror tag;
  - a compose file's literal image differs from `infrastructure`, or it reads an image variable
    `env` does not export; a service of `SHARED_IMAGES` (`oidf-front`, the TLS front of spec p5/23
    D2; `client-docs`, spec p8/07; `edge-tls-front`, the Phase 9 edge TLS pass-through of spec
    p9/14 C5) has no entry of its own and must run its owner's image (`oidf-nginx`);
  - the Playwright image differs from `@playwright/test` in a suite of `acceptance/`;
  - the conformance probe's copy of kn-notify's manifest differs in version from
    `kn-protocol/modules/kn-notify/`;
  - from phase 5, a file of the probe's copies of kn-mcp's, kn-observability's and kn-notify's version files
    (`acceptance/modules/conformance/inputs/<module>/`) differs from kn-protocol's, byte for byte,
    or a copy lacks `kn-module.json` or `kn-package.json` (spec p5/23 C9);
  - an `infrastructure.oidf-*` pin (the OpenID conformance suite's server, nginx and mongo, which
    `compose/oidf.yaml` runs) differs from `kn-identity/conformance/pins.env`'s
    `SUITE_SERVER_IMAGE`, `SUITE_NGINX_IMAGE` or `MONGO_IMAGE` (spec p5/23 C8; `pin` refuses it too);
  - a module's conformance target, `acceptance/modules/conformance/<key>.json`, records a
    `moduleVersion` other than the module's pinned tag without its `v` (spec p6/11 C6:
    `"moduleVersion": "0.2.0"` for `tag: v0.2.0`). It is the `module.version` of the kit's report
    the outcomes were taken from. A target without the field records no version and is not
    checked (kn-billing.json today).
- `eval "$(python3 scripts/distribution.py env)"` exports `<NAME>_IMAGE=<image@digest>` for every
  image and module (the name, a module's key, upper-cased, `-` to `_`): `KN_IMAGE`,
  `KN_CORE_IMAGE`, `KN_BILLING_IMAGE`, `KN_ALERTING_IMAGE`, `KN_ALERTING_PREVIOUS_IMAGE`,
  `KN_SUPPORT_IMAGE`, `KN_CAMPAIGNS_IMAGE`, …. The split and gate stacks read platform images only from these.
- `python3 scripts/distribution.py get <dotted.key>` prints one value (`get platform.commit`,
  `get gate.playwright`); `stack-files <topology> --phase N` prints the gate's compose files. A
  gate phase above the distribution's phase is refused; an earlier phase's list may run on a
  later pin.
- `python3 scripts/distribution.py platform-hash [--phase N]` (default 5; spec p6/11 Q1) prints
  the SHA-256 (hex) of what phase N's stacks run: the canonical JSON (`sort_keys`, separators
  `,` `:`, `ensure_ascii=False`, UTF-8) of `{commit, images, modules, infrastructure, playwright}`:
  `platform.commit`, every image's digest by name, the digests of the modules whose key a compose
  file through phase N reads, the pinned image of each infrastructure service a compose file
  through phase N runs, and `gate.playwright`. A later phase's modules and infrastructure do not
  count, so a phase 6 pin hashes at phase 5 as the phase 5 pin of the same commit does. A Phase 6
  group's exit needs a committed `reports/p5-gate.json` whose distribution has the same phase-5
  hash (`inventory/gen/parity.py` imports `platform_hash(data, root, phase)`). Compare hashes
  taken with one checkout's compose files.
- **Registry access:** `GHCR_TOKEN` or `GITHUB_TOKEN` (`packages: read`), else `gh auth token`.
  There is no CI-log fallback: a token that cannot read the packages fails the command.
- **Git access:** this checkout for kn-dev's own commits; `git ls-remote` and shallow fetches of
  `https://github.com/<repo>` for the modules and the kn-sdk-rust mirror. In CI, read-only deploy
  keys reach them: `KN_BILLING_DEPLOY_KEY` (kn-billing), `KN_ALERTING_DEPLOY_KEY` (kn-alerting, both
  its keys), `KN_SUPPORT_DEPLOY_KEY` (kn-support), `KN_CAMPAIGNS_DEPLOY_KEY` (kn-campaigns, spec
  p6/11 C9) and `KN_SDK_RUST_DEPLOY_KEY` (the mirror);
  `gate.yml`'s topology jobs and `distribution.yml` pass them. The job token pulls the module
  images (`packages: read`), so each module package grants kn-dev read access.
- `KN_DISTRIBUTION_REPO` (default `kelta-io/kn-dev`) names the repository whose commits and source
  labels are checked, and `KN_IMAGE_TAG_PREFIX` the prefix of its image tags (the rehearsal's
  `rehearsal-`).
- The OCI verifier is `scripts/oci_verify.py`: the content-addressed index, manifest and config
  chain of one image.
- The `distribution` workflow runs the tools' tests, the gate runner's tests
  (`scripts/gate_test.sh`) and `check` on every PR and main push that touches the file,
  `monorepo/affects.toml`, a compose file, an `acceptance/*/` manifest, the schema or the tools.

**To pin a new platform:** wait until `main`'s Images job has pushed the commit you want, then run
`pin` (with `--phase N` for a new phase) in a branch and open the PR. A push to `main` that changes
`distribution.yaml` runs the gate.

## Releases

- **Platform:** `release.yml` (`workflow_dispatch` on `main`, input `commit`). The commit must be on
  `main`, have a current-form `distribution.yaml`, a successful `gate.yml` push run, and no
  platform tag yet. It tags `platform/v<YYYY>.<M>.<n>` (CalVer: the n-th platform of the month),
  adds `:platform-v<version>` to every pinned image by digest, and opens the PR that writes
  `platform.version` (`distribution.py pin --version`). The `phase-N` tags stay as they are.
  From Phase 9's exit on (`reports/p9-gate.json` exists at the commit; spec p9/14 R37), it also
  needs a passing Phase 9 pair on that commit: a `gate.yml` dispatch whose report artifact holds a
  merged result of phase 9 with the commit's `distribution.yaml` sha256. The release PR then
  commits that result and the org-tree isolation report generated from it
  (`inventory/gen/isolation.py`) under `reports/releases/<version>/`.
- **Main builds are not platform releases.** `main-binaries.yml` keeps two rolling GitHub
  prereleases, `kn/main` and `kn-cli/main`: the newest green main build of `kn` and `kelta` for
  macOS and Linux ([`ci.md`](ci.md) → Main binaries). `release.yml` neither reads nor writes them.
- **The release PRs are opened as the GitHub App `kelta-release`** (Craig, 2026-11-23). GitHub
  refuses a PR from `GITHUB_TOKEN` in kn-dev ("not permitted to create or approve pull
  requests"), and a PR it opened would start no CI. The App has contents and pull-requests write
  on kn-dev only. Its id is the variable `KN_RELEASE_APP_ID`, its key the secret
  `KN_RELEASE_APP_KEY`, both in the `release` environment, which only `main` may deploy. Only
  `release.yml` and `sdk-release.yml` use it. It is not `kelta-agents`, whose key stays on
  worker-01 (spec ops/monorepo Q1).
- **Module SDK:** `sdk-release.yml` (`workflow_dispatch` on `main`, inputs `sdk` (`rust` or `web`)
  and `version`). Dispatch it twice with the same inputs:
  1. while main's SDK is at another version, it opens the PR that bumps it
     (`scripts/sdk_version.py bump`) and stops;
  2. once that PR is merged, it releases main. Rust: first it waits (up to 60 minutes) until
     ci.yml's main run has pushed the commit's `kn-conformance` and `kn-module-stub` `:<commit>`,
     before anything is tagged, so a dispatch right after a merge does not stop half released;
     then `cargo semver-checks` against the last
     `sdk-rust/v*` tag, the mirror export with its tests (`scripts/monorepo/export.sh`), kn-dev tag
     `sdk-rust/v<version>`, the mirror commit and tag `v<version>` on `kelta-io/kn-sdk-rust`, and
     `:<version>` on the `kn-conformance` and `kn-module-stub` images. Web: the release check, the
     mirror export with its tests, kn-dev tag `sdk-web/v<version>`, and the mirror commit and tag
     `v<version>` on `kelta-io/kn-sdk-web`, with `workspace:` ranges rewritten to exact versions.
- The mirrors take no issues or PRs; their `protect-main` rulesets have only `deletion` and
  `non_fast_forward`. `KN_SDK_MIRROR_TOKEN` (contents write on the two mirrors only) pushes them.
- **If `main` moves while a release runs, the release fails:** the job's `GITHUB_TOKEN` cannot
  create a tag whose commit differs from `main` in workflow files. Dispatch it again.
- `ci.yml`'s `SDK mirror` job (`sdk-mirror-check.yml`) exports and tests both mirror trees on every
  change that affects the SDK, so a release seldom finds a new failure. The web export needs the
  full history and tags (`fetch-depth: 0`): its tests read the last release.
