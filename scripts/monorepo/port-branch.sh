#!/usr/bin/env bash
# Ports a branch of an imported repo onto a kn-dev branch, keeping its commits
# (spec ops/monorepo D3 → Open PRs, §M → In-flight slices):
#   git format-patch <merge-base>..<branch> | git am -3 --directory=<repo>/
# The new branch is cut from a freshly fetched origin/main and gets the same name, unless
# --as names another. Nothing is pushed. A bare `#123` in a ported message becomes
# `kelta-io/<repo>#123`, as the import does.
#
# Usage: scripts/monorepo/port-branch.sh <repo> <branch> [--as <new-branch>] [--source-org <org>]
# A failed `git am` leaves the session open: resolve, `git am --continue`, or `git am --abort`.
set -euo pipefail
die() { echo "port-branch.sh: $*" >&2; exit 1; }
(($# >= 2)) || die "usage: port-branch.sh <repo> <branch> [--as <new-branch>] [--source-org <org>]"
repo=$1 branch=$2; shift 2
as=$branch org=kelta-io
while (($#)); do
  case "$1" in
    --as) as=$2; shift 2 ;;
    --source-org) org=$2; shift 2 ;;
    *) die "unknown option $1" ;;
  esac
done
root=$(git rev-parse --show-toplevel)
[[ -d $root/$repo ]] || die "$repo/ is not in this checkout"
[[ -z $(git -C "$root" status --porcelain) ]] || die "uncommitted changes in $root"

work=$(mktemp -d "${TMPDIR:-/tmp}/kn-port.XXXXXX")
trap 'rm -rf "$work"' EXIT
git -C "$root" fetch -q origin main
git -C "$root" fetch -q --no-tags "git@github.com:$org/$repo.git" \
  "+refs/heads/main:refs/monorepo/port/main" "+refs/heads/$branch:refs/monorepo/port/branch"
base=$(git -C "$root" merge-base refs/monorepo/port/main refs/monorepo/port/branch)
n=$(git -C "$root" rev-list --count "$base..refs/monorepo/port/branch")
((n > 0)) || die "$branch has no commits beyond $repo's main"
git -C "$root" format-patch -q --no-signature -o "$work" "$base..refs/monorepo/port/branch"
# `#123` in a ported message means the old repo's PR.
for p in "$work"/*.patch; do
  python3 - "$p" "$org/$repo" <<'PY'
import re, sys
path, slug = sys.argv[1], sys.argv[2].encode()
data = open(path, 'rb').read()
head, sep, body = data.partition(b'\n---\n')
head = re.sub(rb'(?<![\w/.#-])#([0-9]+)\b', slug + rb'#\1', head)
open(path, 'wb').write(head + sep + body)
PY
done
git -C "$root" checkout -q -b "$as" origin/main
git -C "$root" am -q -3 --directory="$repo/" "$work"/*.patch
git -C "$root" update-ref -d refs/monorepo/port/main
git -C "$root" update-ref -d refs/monorepo/port/branch
echo "ported $n commit(s) of $org/$repo:$branch onto $as"
