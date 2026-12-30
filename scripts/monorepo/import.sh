#!/usr/bin/env bash
# Imports the platform repos into kn-dev with full history (spec ops/monorepo D3).
#
# For each repo, on a fresh bare clone of its origin:
#   git filter-repo --to-subdirectory-filter <repo> --tag-rename '':'<repo>/'
# and a message callback that turns a bare `#123` into `kelta-io/<repo>#123`, so GitHub links
# the old repo's PR, not kn-dev's. The target checkout then fetches the rewritten `main` and tags
# and records one merge per repo:
#   git merge --allow-unrelated-histories --no-ff -m "chore(monorepo): import <repo> at <sha>"
# and writes monorepo/import.json (source main SHA, its tree, its commit count, the rewritten
# head, the tag map). scripts/monorepo/verify-import.sh checks the result (T1, T2).
#
# Usage: scripts/monorepo/import.sh [--target <kn-dev checkout>] [--work <dir>]
#                                   [--source-org <org>] [repo…]
# Defaults: target is this checkout, work is a new temp dir, every repo in REPOS.
# The target must be on a branch with a clean tree. Nothing is pushed.
#
# Needs git-filter-repo (`pip install git-filter-repo`) and read access to each source repo.
set -euo pipefail

REPOS=(kn-sdk-rust kn-core kn-identity kn-edge kn-notify kn-protocol kn-sdk-web kn-shell kn-cli)

die() { echo "import.sh: $*" >&2; exit 1; }

target=$(git rev-parse --show-toplevel)
work=""
org=kelta-io
selected=()
while (($#)); do
  case "$1" in
    --target) target=$(cd "$2" && pwd); shift 2 ;;
    --work) work=$2; shift 2 ;;
    --source-org) org=$2; shift 2 ;;
    -h|--help) sed -n '2,19p' "$0"; exit 0 ;;
    -*) die "unknown option $1" ;;
    *) selected+=("$1"); shift ;;
  esac
done
((${#selected[@]})) || selected=("${REPOS[@]}")
for r in ${selected[@]+"${selected[@]}"}; do
  [[ " ${REPOS[*]} " == *" $r "* ]] || die "not a platform repo: $r"
done

command -v git-filter-repo >/dev/null || die "git-filter-repo is not installed"
command -v jq >/dev/null || die "jq is not installed"
[[ -z $(git -C "$target" status --porcelain) ]] || die "target $target has uncommitted changes"
git -C "$target" symbolic-ref -q HEAD >/dev/null || die "target $target is on a detached HEAD"
if [[ -z $work ]]; then
  work=$(mktemp -d "${TMPDIR:-/tmp}/kn-import.XXXXXX")
else
  mkdir -p "$work"
fi
echo "work dir: $work"

manifest="$target/monorepo/import.json"
mkdir -p "$target/monorepo"
[[ -f $manifest ]] || echo '{"repos":{}}' >"$manifest"

for repo in ${selected[@]+"${selected[@]}"}; do
  [[ ! -e $target/$repo ]] || die "$target/$repo already exists"
  src="$work/$repo.git"
  rm -rf "$src"
  echo "== $repo: clone"
  git clone -q --bare "git@github.com:$org/$repo.git" "$src"
  # Keep only main and the tags: other branches are left in the archived repo.
  git -C "$src" for-each-ref --format='%(refname)' refs/heads |
    { grep -vx refs/heads/main || true; } | xargs -r -n1 git -C "$src" update-ref -d
  source_sha=$(git -C "$src" rev-parse main)
  source_tree=$(git -C "$src" rev-parse 'main^{tree}')
  count=$(git -C "$src" rev-list --count main)
  # Old tag -> peeled commit, before the rewrite.
  git -C "$src" for-each-ref --format='%(refname:strip=2) %(objectname)' refs/tags |
    while read -r tag _; do echo "$tag $(git -C "$src" rev-parse "$tag^{commit}") $(git -C "$src" rev-parse "$tag^{tree}")"; done \
    >"$work/$repo.tags.before"

  echo "== $repo: filter-repo"
  git -C "$src" filter-repo --force --quiet \
    --to-subdirectory-filter "$repo" \
    --tag-rename '':"$repo/" \
    --message-callback "
import re
return re.sub(rb'(?<![\w/.#-])#([0-9]+)\b', rb'$org/$repo#\1', message)
"
  rewritten=$(git -C "$src" rev-parse main)
  [[ $(git -C "$src" rev-list --count main) == "$count" ]] || die "$repo: commit count changed"
  [[ $(git -C "$src" rev-parse "main:$repo") == "$source_tree" ]] || die "$repo: tree changed"

  echo "== $repo: fetch and merge"
  git -C "$target" fetch -q --no-tags "$src" "+refs/heads/main:refs/monorepo/import/$repo" \
    "+refs/tags/$repo/*:refs/tags/$repo/*"
  git -C "$target" merge -q --allow-unrelated-histories --no-ff --no-edit \
    -m "chore(monorepo): import $repo at $source_sha" "refs/monorepo/import/$repo"

  tags_json=$(while read -r tag commit tree; do
      new=$(git -C "$target" rev-parse "refs/tags/$repo/$tag^{commit}")
      jq -n --arg old "$tag" --arg new "$repo/$tag" --arg oc "$commit" --arg nc "$new" --arg t "$tree" \
        '{($old): {tag: $new, sourceCommit: $oc, commit: $nc, tree: $t}}'
    done <"$work/$repo.tags.before" | jq -s 'add // {}')
  jq --arg r "$repo" --arg s "$source_sha" --arg t "$source_tree" --argjson c "$count" \
    --arg h "$rewritten" --arg o "$org/$repo" --argjson tags "$tags_json" \
    '.repos[$r] = {source: $o, sourceMain: $s, sourceTree: $t, commits: $c, rewrittenHead: $h, tags: $tags}' \
    "$manifest" >"$manifest.tmp"
  mv "$manifest.tmp" "$manifest"
  git -C "$target" update-ref -d "refs/monorepo/import/$repo"
done

jq -S . "$manifest" >"$manifest.tmp" && mv "$manifest.tmp" "$manifest"
git -C "$target" add monorepo/import.json
git -C "$target" commit -q -m "chore(monorepo): record the import map" -m "monorepo/import.json: each repo's source main, tree, commit count, rewritten head and tag map."
echo "done: ${selected[*]}"
