#!/usr/bin/env bash
# Is a PR in a security repo a pin-only bump (CLAUDE.md rule 10, exception)? Exits 0 only when
# every changed file is a Cargo.toml or Cargo.lock, every changed Cargo.toml line is a kelta-io
# kn-* git dependency pinned by tag, a package `version`, or a comment, and every check passed.
#
#   ~/GitHub/kn-dev/scripts/pin-only.sh kelta-io/kn-identity 7 && gh pr merge 7 --repo kelta-io/kn-identity --squash
#
# Needs gh and jq. Prints why it refuses.
set -euo pipefail

repo=${1:?usage: $0 <owner/repo> <pr>}
pr=${2:?usage: $0 <owner/repo> <pr>}

refuse() {
  echo "not pin-only: $*" >&2
  exit 1
}

state=$(gh pr view "$pr" --repo "$repo" --json state --jq .state)
[ "$state" = OPEN ] || refuse "PR is $state"

while IFS= read -r file; do
  case "$file" in
    Cargo.toml | */Cargo.toml | Cargo.lock | */Cargo.lock) ;;
    *) refuse "changes $file" ;;
  esac
done < <(gh pr diff "$pr" --repo "$repo" --name-only)

# Changed lines of every Cargo.toml: `+`/`-` lines inside each Cargo.toml's hunks.
pin='^[+-][[:space:]]*[a-z0-9_-]+[[:space:]]*=[[:space:]]*\{[[:space:]]*git[[:space:]]*=[[:space:]]*"https://github\.com/kelta-io/kn-[a-z0-9-]+",[[:space:]]*tag[[:space:]]*=[[:space:]]*"v[0-9]+\.[0-9]+\.[0-9]+"(,[[:space:]]*features[[:space:]]*=[[:space:]]*\[[^]]*\])?[[:space:]]*\}[[:space:]]*$'
version='^[+-]version[[:space:]]*=[[:space:]]*"[0-9]+\.[0-9]+\.[0-9]+"[[:space:]]*$'
comment='^[+-][[:space:]]*(#.*)?$'
gh pr diff "$pr" --repo "$repo" | awk '
  /^diff --git / { toml = ($0 ~ /Cargo\.toml$/) ; next }
  /^(\+\+\+|---) / { next }
  toml && /^[+-]/ { print }
' | while IFS= read -r line; do
  [[ $line =~ $pin || $line =~ $version || $line =~ $comment ]] || refuse "Cargo.toml line: $line"
done

checks=$(gh pr view "$pr" --repo "$repo" --json statusCheckRollup \
  --jq '[.statusCheckRollup[] | (.conclusion // .state)] | map(select(. != "SUCCESS" and . != "SKIPPED" and . != "NEUTRAL")) | length')
total=$(gh pr view "$pr" --repo "$repo" --json statusCheckRollup --jq '.statusCheckRollup | length')
[ "$total" -gt 0 ] || refuse "no checks ran"
[ "$checks" = 0 ] || refuse "$checks checks are not green"

echo "pin-only: $repo#$pr"
