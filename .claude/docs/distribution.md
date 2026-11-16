# `distribution.yaml`

Part of the kn-dev agent guide ([`CLAUDE.md`](../../CLAUDE.md)). If this file and the code disagree,
trust the code and fix this file in the same PR.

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
  `metadata/ui-messages.en.json`, the seed of `ui-messages`; spec p2/41), a module surface skew
  (the pinned kn-shell's `catalog/module-surface.json` must equal, byte for byte, the pinned kn-core's
  `schemas/ui/module-surface.json`: kn-protocol's `ui/module-surface.json`; spec p4/08 C12). The `distribution` workflow runs the tool's tests and `check` on
  every PR that touches the file, `kn/Cargo.*`, a compose file, an `acceptance/*/` manifest or
  the tool.
- **kn-cli's files** (spec p5/19 C23): from Phase 5 the service `kn-cli` also pins `files`, each
  target's binary (`darwin-arm64`, `linux-arm64`, `linux-x64`) by `{sha256, size}`. `pin` reads them
  from the image's `/cli/manifest.json` (the first pin needs `--set kn-cli=v<version>`: no manifest
  or compose build context names its tag); `check` reads the image's linux/amd64 filesystem from
  the registry (`Sources.image_files`, each layer streamed and hashed) and fails when the
  manifest's version or commit is not the pin's, or its targets, `SHA256SUMS` or a binary's own
  digest or size differ from `files`.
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
  Two additive, optional secrets hold one repo's read-only key each, so neither pack is read
  or replaced to add a repo: `KN_NOTIFY_DEPLOY_KEY` (kn-notify) and `KN_BILLING_DEPLOY_KEY`
  (kn-billing, spec p4/12 C29). The `Private repo access` step of `distribution.yml`
  (`distribution`), `gate.yml` (`topology`) and `milestone.yml` (`topology`) appends the repo's
  entry to the in-memory key pack only when its secret is set; an absent secret adds no empty
  key entry (`scripts/gate_test.sh` checks the pattern). `KN_BILLING_DEPLOY_KEY` does not exist
  yet: creating kn-billing's deploy key and the secret awaits Craig's approval, and until then
  `distribution.py check` cannot read kn-billing, so `pin` cannot add it as a service.
- After a release: bump `kn/Cargo.toml` (pin-only PR), let `kn.yml` publish `kn:<commit>` from
  `main`, then `pin` in a new PR.
