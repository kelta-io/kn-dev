#!/usr/bin/env bash
# Resolve the comparison base for the exact checked-out PR merge commit. GitHub's
# event base SHA may lag the actual first parent when main advances. Only use the
# first parent when the second parent proves this is the expected synthetic PR
# merge, and the actual base descends from the event base. Otherwise retain the
# existing conservative comparison (an empty or unusable base runs everything).
set -euo pipefail

base=${1:-}
pr_head=${2:-}
if [[ -n "$base" && -n "$pr_head" ]] && git cat-file -e "${base}^{commit}" 2>/dev/null; then
  read -r first second extra <<<"$(git show -s --format=%P HEAD)"
  if [[ -n "$first" && "$second" == "$pr_head" && -z "$extra" ]] &&
      git merge-base --is-ancestor "$base" "$first"; then
    base=$first
  fi
fi
printf '%s\n' "$base"
