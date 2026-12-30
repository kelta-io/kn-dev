#!/usr/bin/env bash
# The standalone tree of one SDK area for its mirror repository (spec ops/monorepo D13).
#
#   scripts/monorepo/export.sh <area> <out>
#
# <area> is kn-sdk-rust or kn-sdk-web. The tree is `git archive` of <area>/ at KN_EXPORT_REF
# (default HEAD), every symlink listed in monorepo/symlinks.txt dereferenced, plus the root files a
# standalone repository needs, from <area>/mirror/:
#   kn-sdk-rust  Cargo.toml (mirror/Cargo.toml.in + the SDK subset of the root
#                [workspace.dependencies]), rust-toolchain.toml, Cargo.lock (the root lock, trimmed
#                by cargo to the SDK: the same versions the monorepo tested)
#   kn-sdk-web   packages/protocol (kn-protocol/packages/protocol: @kn/sdk imports @kn/protocol),
#                every `workspace:` range rewritten to the exact version (pnpm pack semantics),
#                mirror/pnpm-workspace.yaml, .node-version, a pnpm-lock.yaml generated for the tree
#   both         README.md (mirror/README.md above the area's README), LICENSE (the area's),
#                .github/CODEOWNERS and .gitignore from mirror/
# Then it runs the area's tests in that tree (KN_EXPORT_TEST: full, the default; check, a
# typecheck only; none).
#
# <out> is either a new directory, which receives the tree, or a clone of the mirror repository:
# its tracked files are replaced by the tree and committed as `mirror: kn-dev@<sha>`, so the
# mirror keeps a linear release history of its own (D13). Tagging and pushing is sdk-release.yml's.
set -euo pipefail

usage() { echo "usage: $0 <kn-sdk-rust|kn-sdk-web> <out>" >&2; exit 2; }
[ $# -eq 2 ] || usage
area=$1 out=$2
case "$area" in kn-sdk-rust|kn-sdk-web) ;; *) usage ;; esac
test_mode=${KN_EXPORT_TEST:-full}
case "$test_mode" in full|check|none) ;; *) echo "KN_EXPORT_TEST must be full, check or none" >&2; exit 2 ;; esac

root=$(git rev-parse --show-toplevel)
cd "$root"
commit=$(git rev-parse --verify "${KN_EXPORT_REF:-HEAD}^{commit}")
export_py=(python3 "$root/scripts/monorepo/export.py")

work=$(mktemp -d "${TMPDIR:-/tmp}/kn-export.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
tree="$work/tree"

"${export_py[@]}" tree "$commit" "$area" "$tree"
mirror="$area/mirror"
{ git show "$commit:$mirror/README.md"; echo; cat "$tree/README.md"; } > "$work/README.md"
mv "$work/README.md" "$tree/README.md"
mkdir -p "$tree/.github"
git show "$commit:$mirror/CODEOWNERS" > "$tree/.github/CODEOWNERS"
git show "$commit:$mirror/gitignore" > "$tree/.gitignore"
[ -f "$tree/LICENSE" ] || { echo "export: $area has no LICENSE" >&2; exit 1; }

# A throwaway git repository in <dir>: the latest SDK release's tree (sdk-web/v*, else the imported
# kn-sdk-web/v*) committed and tagged v<version>, then <dir> itself committed on top.
baseline_git() {
  local dir=$1 tag base
  # Without the history and tags, no baseline is found and every component reads as new (K8).
  if [ "$(git rev-parse --is-shallow-repository)" = true ]; then
    echo "export: $area's tests need the full history and tags (fetch-depth: 0)" >&2
    exit 1
  fi
  tag=$(git tag --list 'sdk-web/v*' --sort=-v:refname | head -1)
  [ -n "$tag" ] || tag=$(git tag --list 'kn-sdk-web/v*' --sort=-v:refname | head -1)
  git -C "$dir" init -q
  git -C "$dir" config user.name "kn export"
  git -C "$dir" config user.email ""
  if [ -n "$tag" ]; then
    base="$work/baseline"
    mkdir -p "$base"
    git archive "$tag" kn-sdk-web | tar -x -C "$base" --strip-components=1
    git -C "$dir" --work-tree="$base" add -A
    git -C "$dir" commit -q -m "baseline: $tag"
    git -C "$dir" tag "v${tag##*/v}"
  fi
  git -C "$dir" add -A
  git -C "$dir" commit -q -m "mirror: kn-dev@$commit"
}

case "$area" in
  kn-sdk-rust)
    "${export_py[@]}" cargo-manifest "$commit" "$area" > "$tree/Cargo.toml"
    git show "$commit:rust-toolchain.toml" > "$tree/rust-toolchain.toml"
    git show "$commit:Cargo.lock" > "$tree/Cargo.lock"
    mkdir -p "$tree/.config"
    git show "$commit:$mirror/nextest.toml" > "$tree/.config/nextest.toml"
    # trybuild's expected output names the workspace's paths: the SDK's crates sit at the mirror's root.
    find "$tree" -name '*.stderr' -path '*/tests/*' -exec sed -i.bak 's#\$WORKSPACE/kn-sdk-rust/#$WORKSPACE/#g' {} +
    find "$tree" -name '*.stderr.bak' -path '*/tests/*' -delete
    # A build outside the tree: the target dir is never part of a mirror commit.
    export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$work/target}"
    # Trims the root lock to the SDK's packages without moving a version.
    (cd "$tree" && cargo metadata --format-version 1 > /dev/null)
    (cd "$tree" && cargo metadata --format-version 1 --locked > /dev/null)
    case "$test_mode" in
      # As the monorepo's CI: nextest (a process per test), then the doc tests.
      full) (cd "$tree" && cargo nextest run --workspace --locked --no-fail-fast --no-tests=pass \
              && cargo test --doc --workspace --locked) ;;
      check) (cd "$tree" && cargo check --workspace --all-targets --locked) ;;
      none) ;;
    esac
    ;;
  kn-sdk-web)
    "${export_py[@]}" copy "$commit" kn-protocol/packages/protocol "$tree/packages/protocol"
    "${export_py[@]}" npm-pin "$tree"
    git show "$commit:$mirror/pnpm-workspace.yaml" > "$tree/pnpm-workspace.yaml"
    git show "$commit:.node-version" > "$tree/.node-version"
    (cd "$tree" && pnpm install --lockfile-only --ignore-scripts)
    case "$test_mode" in
      full|check)
        # The mirror is a git repository whose release tags are v<version>: the tests that read
        # history (catalog versions, the packed SDK's commit) run against the same shape, the
        # latest SDK release's tree tagged under it, then this tree.
        baseline_git "$tree"
        (cd "$tree" && pnpm install --frozen-lockfile)
        (cd "$tree" && pnpm run typecheck)
        if [ "$test_mode" = full ]; then (cd "$tree" && pnpm run test); fi
        rm -rf "$tree/.git" "$tree/node_modules" "$tree"/packages/*/node_modules "$tree/coverage"
        ;;
      none) ;;
    esac
    ;;
esac

if [ -d "$out/.git" ]; then
  # A mirror clone: its whole tree becomes the export, one commit on its own history.
  find "$out" -mindepth 1 -maxdepth 1 ! -name .git -exec rm -rf -- {} +
  cp -a "$tree/." "$out/"
  git -C "$out" add -A
  if git -C "$out" diff --cached --quiet; then
    echo "export: $out already holds kn-dev@$commit's $area" >&2
  else
    git -C "$out" commit -q -m "mirror: kn-dev@$commit"
    echo "export: committed mirror: kn-dev@$commit in $out" >&2
  fi
elif [ -e "$out" ]; then
  echo "export: $out exists and is not a git clone" >&2
  exit 1
else
  mkdir -p "$(dirname "$out")"
  mv "$tree" "$out"
  echo "export: $area at $commit written to $out" >&2
fi
