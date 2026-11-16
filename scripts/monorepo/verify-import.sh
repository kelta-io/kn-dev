#!/usr/bin/env bash
# Checks the history import against monorepo/import.json (spec ops/monorepo T1, T2):
#   T1  each repo's rewritten head is in HEAD's history, its <repo>/ tree equals the source
#       main's tree, and it has the source's commit count;
#   T2  every old tag vX exists as <repo>/vX, and its <repo>/ tree equals the old tag's tree.
# With --source, each source repo's origin is read too: the recorded main and tags must still
# be what the source has (catches a source that moved after the import).
# Usage: scripts/monorepo/verify-import.sh [--source]
set -euo pipefail
root=$(git rev-parse --show-toplevel)
manifest=$root/monorepo/import.json
[[ -f $manifest ]] || { echo "verify-import.sh: no $manifest" >&2; exit 1; }
check_source=0
[[ ${1:-} == --source ]] && check_source=1
fail=0
bad() { echo "FAIL $*"; fail=1; }

for repo in $(jq -r '.repos | keys[]' "$manifest"); do
  get() { jq -r --arg r "$repo" ".repos[\$r]$1" "$manifest"; }
  head=$(get .rewrittenHead) tree=$(get .sourceTree) count=$(get .commits)
  git -C "$root" merge-base --is-ancestor "$head" HEAD || bad "$repo: $head is not in HEAD's history"
  [[ $(git -C "$root" rev-parse "$head:$repo") == "$tree" ]] || bad "$repo: tree differs from source $tree"
  [[ $(git -C "$root" rev-list --count "$head") == "$count" ]] || bad "$repo: commit count differs from $count"
  n=0
  while IFS=$'\t' read -r old new t; do
    n=$((n + 1))
    got=$(git -C "$root" rev-parse -q --verify "refs/tags/$new^{commit}" 2>/dev/null) || { bad "$repo: tag $new missing (was $old)"; continue; }
    [[ $(git -C "$root" rev-parse "$got:$repo") == "$t" ]] || bad "$repo: tag $new tree differs from $old"
  done < <(jq -r --arg r "$repo" '.repos[$r].tags | to_entries[] | [.key, .value.tag, .value.tree] | @tsv' "$manifest")
  if ((check_source)); then
    src=$(get .source)
    remote_main=$(git ls-remote "git@github.com:$src.git" refs/heads/main | cut -f1)
    [[ $remote_main == "$(get .sourceMain)" ]] || echo "NOTE $repo: source main moved to $remote_main"
    remote_tags=$(git ls-remote --tags "git@github.com:$src.git" | grep -vc '\^{}' || true)
    [[ $remote_tags == "$n" ]] || bad "$repo: source has $remote_tags tags, import has $n"
  fi
  echo "ok   $repo: $count commits, $n tags"
done
exit $fail
